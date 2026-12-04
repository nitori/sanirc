//! Headless test client: connects to one server, prints events, reads commands from stdin.

use std::io::BufRead;
use std::sync::{Arc, Mutex};

use clap::Parser;
use jiff::ZonedDateTime;
use jiff::tz::TimeZone;
use sanirc_client::proto::Message;
use sanirc_client::{
    ClientCommand, ConnectionConfig, Decoder, Event, MessageEvent, MessageKind, SaslConfig,
    SaslMechanism,
};
use sanirc_net::{ClientCert, NetConfig, NetEvent, TlsMode};

#[derive(Parser)]
#[command(about = "Headless sanirc test client")]
struct Args {
    /// Server hostname.
    host: String,
    /// Port (default 6697 with TLS, 6667 with --plain).
    port: Option<u16>,
    #[arg(long)]
    nick: String,
    #[arg(long)]
    user: Option<String>,
    #[arg(long)]
    realname: Option<String>,
    /// Server password (PASS).
    #[arg(long)]
    pass: Option<String>,
    /// SASL PLAIN account; the password is read from $SANIRC_SASL_PASSWORD.
    #[arg(long)]
    sasl: Option<String>,
    /// TLS client certificate: a PEM file with the certificate and its key.
    #[arg(long, value_name = "PEM", conflicts_with = "plain")]
    cert: Option<std::path::PathBuf>,
    /// Log in with SASL EXTERNAL (the --cert certificate).
    #[arg(long, requires = "cert", conflicts_with = "sasl")]
    external: bool,
    /// Plain TCP instead of TLS.
    #[arg(long)]
    plain: bool,
    /// TLS without certificate validation (testing only).
    #[arg(long, conflicts_with = "plain")]
    insecure: bool,
    /// Channel to join after registration (repeatable).
    #[arg(long)]
    join: Vec<String>,
    /// Nick to watch (notify list; repeatable).
    #[arg(long)]
    notify: Vec<String>,
    /// Also print raw protocol lines.
    #[arg(long)]
    raw: bool,
}

fn main() {
    let args = Args::parse();
    let tls = match (args.plain, args.insecure) {
        (true, _) => TlsMode::Off,
        (false, true) => TlsMode::Insecure,
        (false, false) => TlsMode::Verified,
    };
    let mut net = NetConfig::new(args.host.clone(), args.port, tls);
    if let Some(path) = &args.cert {
        let cert = std::fs::read(path).and_then(|pem| ClientCert::from_pem(&pem));
        match cert {
            Ok(cert) => net.client_cert = Some(cert),
            Err(e) => {
                eprintln!("{}: {e}", path.display());
                std::process::exit(2);
            }
        }
    }
    let mut cfg = ConnectionConfig::new(args.nick.clone());
    if let Some(u) = &args.user {
        cfg.username = u.clone();
    }
    if let Some(r) = &args.realname {
        cfg.realname = r.clone();
    }
    cfg.password = args.pass.clone();
    if let Some(account) = &args.sasl {
        let Ok(password) = std::env::var("SANIRC_SASL_PASSWORD") else {
            eprintln!("--sasl needs the password in $SANIRC_SASL_PASSWORD");
            std::process::exit(2);
        };
        cfg.sasl = Some(SaslConfig {
            mechanism: SaslMechanism::Plain {
                username: account.clone(),
                password,
            },
            required: false,
        });
    }
    if args.external {
        cfg.sasl = Some(SaslConfig {
            mechanism: SaslMechanism::External,
            required: false,
        });
    }
    cfg.notify = args.notify.clone();
    cfg.ctcp.version = Some(
        concat!(
            "sanirc-cli ",
            env!("CARGO_PKG_VERSION_MAJOR"),
            ".",
            env!("CARGO_PKG_VERSION_MINOR")
        )
        .into(),
    );
    cfg.autojoin = args
        .join
        .iter()
        .map(|c| (c.clone().into_bytes(), None))
        .collect();

    // The buffer plain text goes to: the last joined channel or /query target.
    let current: Arc<Mutex<Option<Vec<u8>>>> = Arc::default();

    let (cmd_tx, cmd_rx) = async_channel::unbounded();
    let (ev_tx, ev_rx) = async_channel::unbounded();

    let stdin_current = current.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            match parse_input(&line, &stdin_current) {
                Ok(Some(cmd)) => {
                    if cmd_tx.send_blocking(cmd).is_err() {
                        return;
                    }
                }
                Ok(None) => {}
                Err(msg) => eprintln!("{} ! {msg}", now()),
            }
        }
        // EOF: dropping the sender makes the driver quit.
    });

    let raw = args.raw;
    let result = smol::block_on(async {
        let driver = smol::spawn(sanirc_net::run(net, cfg, cmd_rx, ev_tx));
        let decoder = Decoder::new(encoding_rs::WINDOWS_1252);
        while let Ok(ev) = ev_rx.recv().await {
            print_event(&ev, &decoder, raw, &current);
        }
        driver.await
    });
    if let Err(e) = result {
        eprintln!("{} ! connection error: {e}", now());
        std::process::exit(1);
    }
}

fn parse_input(
    line: &str,
    current: &Mutex<Option<Vec<u8>>>,
) -> Result<Option<ClientCommand>, String> {
    let line = line.trim_end();
    if line.is_empty() {
        return Ok(None);
    }
    let target = || {
        current
            .lock()
            .unwrap()
            .clone()
            .ok_or("no current target; /join or /query first")
    };
    let Some(cmdline) = line.strip_prefix('/').filter(|l| !l.starts_with('/')) else {
        let text = line.strip_prefix('/').unwrap_or(line).to_string();
        return Ok(Some(ClientCommand::Privmsg {
            target: target()?,
            text,
        }));
    };
    let (verb, rest) = cmdline.split_once(' ').unwrap_or((cmdline, ""));
    let (arg, tail) = rest.split_once(' ').unwrap_or((rest, ""));
    let opt = |s: &str| (!s.is_empty()).then(|| s.to_string());
    let need = |s: &str, what: &str| {
        if s.is_empty() {
            Err(format!("usage: /{verb} {what}"))
        } else {
            Ok(())
        }
    };
    let cmd = match verb.to_ascii_lowercase().as_str() {
        "join" | "j" => {
            need(arg, "<channel> [key]")?;
            ClientCommand::Join {
                channel: arg.into(),
                key: opt(tail).map(String::into_bytes),
            }
        }
        "part" | "leave" => {
            let (channel, reason) = if arg.is_empty() {
                (target()?, None)
            } else {
                (arg.into(), opt(tail))
            };
            ClientCommand::Part { channel, reason }
        }
        "msg" => {
            need(tail, "<target> <text>")?;
            ClientCommand::Privmsg {
                target: arg.into(),
                text: tail.into(),
            }
        }
        "notice" => {
            need(tail, "<target> <text>")?;
            ClientCommand::Notice {
                target: arg.into(),
                text: tail.into(),
            }
        }
        "me" => ClientCommand::Action {
            target: target()?,
            text: rest.into(),
        },
        "query" => {
            need(arg, "<nick>")?;
            *current.lock().unwrap() = Some(arg.as_bytes().to_vec());
            return Ok(None);
        }
        "topic" => ClientCommand::Topic {
            channel: target()?,
            topic: opt(rest),
        },
        "nick" => {
            need(arg, "<nick>")?;
            ClientCommand::Nick(arg.into())
        }
        "quote" | "raw" => {
            need(rest, "<raw line>")?;
            ClientCommand::Raw(rest.into())
        }
        "quit" => ClientCommand::Quit(opt(rest)),
        _ => ClientCommand::Raw(cmdline.into()),
    };
    Ok(Some(cmd))
}

fn now() -> String {
    ZonedDateTime::now().strftime("%H:%M:%S").to_string()
}

fn print_event(ev: &NetEvent, dec: &Decoder, raw: bool, current: &Mutex<Option<Vec<u8>>>) {
    let d = |b: &[u8]| dec.decode(b).into_owned();
    let ts = now();
    match ev {
        NetEvent::Connecting { host, port } => println!("{ts} * connecting to {host}:{port}"),
        NetEvent::Connected { tls } => println!("{ts} * connected ({tls:?})"),
        NetEvent::Irc(ev) => match ev {
            Event::RawIn(b) if raw => println!("{ts} >> {}", d(b)),
            Event::RawOut(b) if raw => println!("{ts} << {}", d(b)),
            Event::RawIn(_) | Event::RawOut(_) => {}
            Event::Registered { nick } => println!("{ts} * registered as {}", d(nick)),
            Event::Caps { enabled } => println!("{ts} * capabilities: {}", enabled.join(" ")),
            Event::SaslSucceeded => println!("{ts} * SASL authentication succeeded"),
            Event::SaslFailed { reason } => println!("{ts} ! SASL failed: {reason}"),
            Event::Message(m) => print_message(m, dec),
            // Our messages are printed when sent; only trouble is worth a line.
            Event::Echo { .. } | Event::RequestDone { .. } => {}
            Event::CtcpFlood { pause } => println!(
                "{ts} ! CTCP flood: not answering CTCP requests for {} s",
                pause.as_secs()
            ),
            Event::Typing {
                source,
                target,
                state,
            } => println!(
                "{ts} {} * {} typing: {}",
                d(target),
                d(source.nick()),
                state.value()
            ),
            Event::RealnameChanged { source, realname } => {
                println!(
                    "{ts} * {} is now known as '{}'",
                    d(source.nick()),
                    d(realname)
                )
            }
            Event::Invited {
                source,
                target,
                channel,
            } => println!(
                "{ts} * {} invites {} to {}",
                d(source.nick()),
                d(target),
                d(channel)
            ),
            Event::Notify {
                nick,
                userhost,
                online,
                initial,
            } => match (online, userhost) {
                (true, Some(uh)) => println!("{ts} * notify: {} ({}) is online", d(nick), d(uh)),
                (true, None) => println!("{ts} * notify: {} is online", d(nick)),
                (false, _) if *initial => println!("{ts} * notify: {} is offline", d(nick)),
                (false, _) => println!("{ts} * notify: {} went offline", d(nick)),
            },
            Event::EchoLate { id } => println!("{ts} * message #{id}: no echo yet"),
            Event::EchoFailed { id, reason } => {
                println!("{ts} ! message #{id} not delivered: {reason}")
            }
            Event::EchoAbandoned { id } => println!("{ts} * message #{id}: never confirmed"),
            Event::Joined {
                channel,
                source,
                is_self,
                ..
            } => {
                if *is_self {
                    *current.lock().unwrap() = Some(channel.clone());
                }
                println!("{ts} {} --> {} joined", d(channel), d(source.raw()));
            }
            Event::Parted {
                channel,
                source,
                reason,
                ..
            } => {
                let reason = reason
                    .as_deref()
                    .map(|r| format!(" ({})", d(r)))
                    .unwrap_or_default();
                println!("{ts} {} <-- {} left{reason}", d(channel), d(source.nick()));
            }
            Event::Kicked {
                channel,
                by,
                target,
                reason,
                ..
            } => {
                let by = by.as_ref().map_or("?".into(), |s| d(s.nick()));
                let reason = reason.as_deref().map(d).unwrap_or_default();
                println!(
                    "{ts} {} <-- {} was kicked by {by} ({reason})",
                    d(channel),
                    d(target)
                );
            }
            Event::Quit { source, reason, .. } => {
                let reason = reason.as_deref().map(d).unwrap_or_default();
                println!("{ts} <-- {} quit ({reason})", d(source.nick()));
            }
            Event::NickChanged { old, new, .. } => println!("{ts} * {} is now {}", d(old), d(new)),
            Event::Topic {
                channel,
                topic,
                by,
                changed,
            } => match (changed, by) {
                (true, Some(by)) => println!(
                    "{ts} {} * {} set the topic: {}",
                    d(channel),
                    d(by),
                    d(topic)
                ),
                _ => println!("{ts} {} * topic: {}", d(channel), d(topic)),
            },
            Event::TopicWhoTime {
                channel, setter, ..
            } => {
                println!("{ts} {} * topic set by {}", d(channel), d(setter))
            }
            Event::Mode {
                target,
                source,
                changes,
            } => {
                let who = source.as_ref().map_or("server".into(), |s| d(s.nick()));
                let parts: Vec<String> = changes
                    .iter()
                    .map(|c| {
                        let sign = if c.set { '+' } else { '-' };
                        let arg = c
                            .arg
                            .as_deref()
                            .map(|a| format!(" {}", d(a)))
                            .unwrap_or_default();
                        format!("{sign}{}{arg}", c.mode as char)
                    })
                    .collect();
                println!("{ts} {} * {who} sets mode {}", d(target), parts.join(" "));
            }
            Event::Names { channel } => println!("{ts} {} * names received", d(channel)),
            Event::Away { source, message } => match message {
                Some(m) => println!("{ts} * {} is away: {}", d(source.nick()), d(m)),
                None => println!("{ts} * {} is back", d(source.nick())),
            },
            Event::Account { source, account } => {
                let acc = account.as_deref().map_or("(logged out)".into(), d);
                println!("{ts} * {} account: {acc}", d(source.nick()));
            }
            Event::HostChanged { source, user, host } => {
                println!("{ts} * {} is now {}@{}", d(source.nick()), d(user), d(host))
            }
            Event::Lag(rtt) => {
                if raw {
                    println!("{ts} * lag {} ms", rtt.as_millis());
                }
            }
            // The test client doesn't reconnect; reconnect with --port by hand.
            Event::StsUpgrade { port } => {
                println!(
                    "{ts} ! the server requires TLS (STS): reconnect without --plain on port {port}"
                )
            }
            Event::StsPolicy { duration } => println!(
                "{ts} * STS policy: TLS required for {} s (not stored by the test client)",
                duration.as_secs()
            ),
            Event::ServerText(m) => print_server_text(m, dec),
            Event::Error(e) => println!("{ts} ! {e}"),
            Event::Disconnected { reason, .. } => println!("{ts} * disconnected: {reason}"),
        },
    }
}

fn print_message(m: &MessageEvent, dec: &Decoder) {
    let d = |b: &[u8]| dec.decode(b).into_owned();
    let ts = match m.time {
        Some(t) => t
            .to_zoned_datetime(TimeZone::system())
            .strftime("%H:%M:%S")
            .to_string(),
        None => now(),
    };
    let nick = m.source.as_ref().map_or("*".into(), |s| d(s.nick()));
    let target = d(&m.target);
    // Ours, waiting for the echo: numbered, for the notes about it.
    let text = match m.pending {
        Some(id) => format!("{} [#{id}]", d(&m.text)),
        None => d(&m.text),
    };
    match &m.kind {
        MessageKind::Privmsg => println!("{ts} {target} <{nick}> {text}"),
        MessageKind::Action => println!("{ts} {target} * {nick} {text}"),
        MessageKind::Notice => println!("{ts} {target} -{nick}- {text}"),
        MessageKind::Ctcp { command } => println!("{ts} * CTCP {} from {nick}: {text}", d(command)),
        MessageKind::CtcpReply { command } => {
            println!("{ts} * CTCP {} reply from {nick}: {text}", d(command))
        }
    }
}

fn print_server_text(m: &Message, dec: &Decoder) {
    let d = |b: &[u8]| dec.decode(b).into_owned();
    // Numerics start with our own nick; skip it.
    let skip = usize::from(m.command.numeric().is_some());
    let params: Vec<String> = m.params.iter().skip(skip).map(|p| d(p)).collect();
    println!("{} [{}] {}", now(), m.command, params.join(" "));
}
