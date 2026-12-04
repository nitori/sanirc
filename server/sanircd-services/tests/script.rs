//! Services fixture scripts (syntax in `sanircd_core::testing`):
//! `config module=services` gives a server with services over a fresh
//! in-memory store, cheap password hashing and guest nicks from 10000.

use std::cell::RefCell;
use std::path::Path;

use sanircd_core::Module;
use sanircd_core::testing::{Harness, run_fixtures, run_script};
use sanircd_services::{HashCost, Services, ServicesConfig};
use sanircd_store::Store;

fn test_config() -> ServicesConfig {
    ServicesConfig {
        hash_cost: HashCost::Test,
        ..ServicesConfig::default()
    }
}

fn make_module(name: &str) -> Option<Box<dyn Module>> {
    if name != "services" {
        return None;
    }
    let (store, snapshot) = Store::open_in_memory().expect("in-memory store");
    Some(Box::new(Services::new(test_config(), store, snapshot)))
}

#[test]
fn fixtures() {
    run_fixtures(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"),
        &make_module,
    );
}

/// `max_certs = 0` turns client certificates off: SASL offers only PLAIN,
/// EXTERNAL is refused like an unknown mechanism, CERT is refused and isn't
/// in HELP or INFO.
#[test]
fn certificates_turned_off() {
    let no_certs = |name: &str| -> Option<Box<dyn Module>> {
        (name == "nocerts").then(|| {
            let (store, snapshot) = Store::open_in_memory().expect("in-memory store");
            let config = ServicesConfig {
                max_certs: 0,
                ..test_config()
            };
            Box::new(Services::new(config, store, snapshot)) as Box<dyn Module>
        })
    };
    let fp = "a".repeat(64);
    let script = format!(
        "\
config module=nocerts
connect a 192.0.2.1 tls certfp={fp}
a: CAP LS 302
a< :irc.test CAP * LS :account-notify account-tag away-notify batch cap-notify chghost draft/account-registration=before-connect echo-message extended-join invite-notify labeled-response message-tags multi-prefix sasl=PLAIN server-time setname userhost-in-names
a: CAP REQ sasl
a< :irc.test CAP * ACK :sasl
a: NICK alice
a: USER alice 0 * :Alice
a: AUTHENTICATE EXTERNAL
a< :irc.test 908 alice PLAIN :are available SASL mechanisms
a< :irc.test 904 alice :SASL authentication failed
a: CAP END
a*
a: PRIVMSG NickServ :REGISTER hunter22
J: run
a*
a: PRIVMSG NickServ :CERT ADD
a< :NickServ!NickServ@services.irc.test NOTICE alice :Client certificates are turned off on this server.
a: PRIVMSG NickServ :HELP CERT
a< :NickServ!NickServ@services.irc.test NOTICE alice :No help for CERT.
"
    );
    run_script(&script, &no_certs).unwrap();
}

/// Accounts registered before a restart are there after it.
#[test]
fn accounts_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sanircd.db");
    let with_db = |name: &str| -> Option<Box<dyn Module>> {
        (name == "db").then(|| {
            let (store, snapshot) = Store::open(&path).expect("store");
            Box::new(Services::new(test_config(), store, snapshot)) as Box<dyn Module>
        })
    };
    let before = "\
config module=db
connect a 192.0.2.1
register a alice
a: PRIVMSG NickServ :REGISTER hunter22
J: run
a< :irc.test 900 alice alice!~alice@192.0.2.1 alice :You are now logged in as alice
";
    run_script(before, &with_db).unwrap();
    let after = "\
config module=db
connect b 192.0.2.2
register b alice
b: PRIVMSG NickServ :IDENTIFY hunter22
J: run
b< :irc.test 900 alice alice!~alice@192.0.2.2 alice :You are now logged in as alice
b< :NickServ!NickServ@services.irc.test NOTICE alice :You are now logged in as alice.
";
    run_script(after, &with_db).unwrap();
    // The harness API works from here too.
    let _ = Harness::new("", &make_module).unwrap();
}

/// After a restart, a registered channel is back as it was (topic, modes,
/// bans), and the founder gets ~ on the first join, before anyone else
/// could take @.
#[test]
fn channels_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sanircd.db");
    // A handle kept back, to wait for the channel state (saved without
    // waiting) before the restart, as the server does when it exits.
    let opened = RefCell::new(None);
    let with_db = |name: &str| -> Option<Box<dyn Module>> {
        (name == "db").then(|| {
            let (store, snapshot) = Store::open(&path).expect("store");
            *opened.borrow_mut() = Some(store.clone());
            Box::new(Services::new(test_config(), store, snapshot)) as Box<dyn Module>
        })
    };
    let before = "\
config module=db
connect a 192.0.2.1
register a alice
a: PRIVMSG NickServ :REGISTER hunter22
J: run
a: JOIN #kept
a: TOPIC #kept :Kept across restarts
a: PRIVMSG ChanServ :REGISTER #kept
J: run
a: MODE #kept +sk sesame
a*
a: PRIVMSG ChanServ :INFO #kept
a< :ChanServ!ChanServ@services.irc.test NOTICE alice :Channel: #kept
";
    run_script(before, &with_db).unwrap();
    opened.take().expect("store opened").flush().unwrap();
    // A stranger comes first and needs the key, but gets no @; then alice.
    let after = "\
config module=db
connect b 192.0.2.2
register b bob
b: JOIN #kept
b< :irc.test 475 bob #kept :Cannot join channel (+k)
b: JOIN #kept sesame
b< :bob!~bob@192.0.2.2 JOIN #kept
b< :irc.test 332 bob #kept :Kept across restarts
b< :irc.test 333 bob #kept alice!~alice@192.0.2.1 1800000000
b< :irc.test 353 bob @ #kept :bob
b< :irc.test 366 bob #kept :End of /NAMES list
connect a 192.0.2.1
a: CAP REQ sasl
a: NICK alice
a: USER alice 0 * :alice
a: AUTHENTICATE PLAIN
a: AUTHENTICATE AGFsaWNlAGh1bnRlcjIy
J: run
a: CAP END
a*
a: JOIN #kept sesame
a< :alice!~alice@192.0.2.1 JOIN #kept
a< :irc.test 332 alice #kept :Kept across restarts
a< :irc.test 333 alice #kept alice!~alice@192.0.2.1 1800000000
a< :irc.test 353 alice @ #kept :bob alice
a< :irc.test 366 alice #kept :End of /NAMES list
a< :ChanServ!ChanServ@services.irc.test MODE #kept +q alice
b< :alice!~alice@192.0.2.1 JOIN #kept
b< :ChanServ!ChanServ@services.irc.test MODE #kept +q alice
";
    run_script(after, &with_db).unwrap();
}
