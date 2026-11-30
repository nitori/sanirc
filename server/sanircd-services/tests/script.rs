//! Services fixture scripts (syntax in `sanircd_core::testing`):
//! `config module=services` gives a server with services over a fresh
//! in-memory store, cheap password hashing and guest nicks from 10000.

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
