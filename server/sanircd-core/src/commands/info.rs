//! Questions about the server: VERSION, TIME, ADMIN, INFO and HELP.
//!
//! The version shown leaves out the patch version (`sanircd-0.1`, from
//! `ServerConfig::version`): a patch release fixing a known weakness isn't
//! advertised.

use sanirc_proto::numeric::*;

use crate::reply::{MAX_LINE, pack, utc_date};
use crate::server::{Server, SessionId};

/// `351`, then the `005` lines again.
pub fn version(srv: &mut Server, id: SessionId, _p: &[String]) {
    let s = &mut srv.core;
    let (version, name) = (s.config.version.clone(), s.config.name.clone());
    s.numeric(id, RPL_VERSION, [version.as_str(), name.as_str(), ""]);
    s.isupport(id);
}

pub fn time(srv: &mut Server, id: SessionId, _p: &[String]) {
    let s = &mut srv.core;
    let (name, now) = (s.config.name.clone(), utc_date(s.now.unix()));
    s.numeric(id, RPL_TIME, [name, now]);
}

/// `256`–`259` from `[admin]`; `423` if none is configured.
pub fn admin(srv: &mut Server, id: SessionId, _p: &[String]) {
    let s = &mut srv.core;
    let name = s.config.name.clone();
    let admin = s.config.admin.clone();
    if admin.is_empty() {
        s.numeric(
            id,
            ERR_NOADMININFO,
            [name.as_str(), "No administrative info available"],
        );
        return;
    }
    s.numeric(id, RPL_ADMINME, [name.as_str(), "Administrative info"]);
    // All three, so clients see the end (259) even if some aren't set.
    for (numeric, value) in [
        (RPL_ADMINLOC1, admin.location),
        (RPL_ADMINLOC2, admin.organisation),
        (RPL_ADMINEMAIL, admin.email),
    ] {
        s.numeric(id, numeric, [value.unwrap_or_else(|| "-".into())]);
    }
}

/// A few lines about the software; no build date or exact version.
pub fn info(srv: &mut Server, id: SessionId, _p: &[String]) {
    let s = &mut srv.core;
    let lines = [
        "sanircd, an IRC server written in Rust".to_string(),
        format!("Version: {}", s.config.version),
        format!("Running since {}", utc_date(s.config.created_unix)),
    ];
    for line in lines {
        s.numeric(id, RPL_INFO, [line]);
    }
    s.numeric(id, RPL_ENDOFINFO, ["End of INFO list"]);
}

/// (command, syntax, what it does, operators only)
const HELP: &[(&str, &str, &str, bool)] = &[
    ("ADMIN", "ADMIN", "Who runs this server.", false),
    (
        "AWAY",
        "AWAY [:message]",
        "Mark yourself away, or back without a message.",
        false,
    ),
    (
        "CAP",
        "CAP LS|REQ|LIST|END",
        "Negotiate IRCv3 capabilities.",
        false,
    ),
    ("DIE", "DIE [:reason]", "Shut the server down.", true),
    ("HELP", "HELP [command]", "This help.", false),
    ("INFO", "INFO", "About the server software.", false),
    (
        "INVITE",
        "INVITE <nick> <#channel>",
        "Invite someone into a channel.",
        false,
    ),
    (
        "ISON",
        "ISON <nick> [nick…]",
        "Which of these nicks are online.",
        false,
    ),
    (
        "JOIN",
        "JOIN <#channel>[,…] [key,…]",
        "Join channels.",
        false,
    ),
    (
        "KICK",
        "KICK <#channel> <nick>[,…] [:reason]",
        "Remove someone from a channel.",
        false,
    ),
    ("KILL", "KILL <nick> [:reason]", "Disconnect a user.", true),
    (
        "KLINE",
        "KLINE [duration] <user@host> [:reason]",
        "Ban a user@host mask from the server (durations: 30m, 2h, 1d, 1w).",
        true,
    ),
    (
        "KNOCK",
        "KNOCK <#channel> [:message]",
        "Ask an invite-only channel to let you in.",
        false,
    ),
    ("LIST", "LIST [#channel,…]", "List channels.", false),
    (
        "LUSERS",
        "LUSERS",
        "How many users and channels there are.",
        false,
    ),
    (
        "MODE",
        "MODE <#channel|nick> [modes [arguments]]",
        "Show or change channel or user modes.",
        false,
    ),
    (
        "MONITOR",
        "MONITOR +|- <nick>[,…] | C | L | S",
        "Be told when nicks come online or go offline.",
        false,
    ),
    ("MOTD", "MOTD", "The message of the day.", false),
    ("NAMES", "NAMES <#channel>", "Who is in a channel.", false),
    ("NICK", "NICK <nick>", "Change your nick.", false),
    (
        "NOTICE",
        "NOTICE <target>[,…] :<text>",
        "Send a notice (never answered automatically).",
        false,
    ),
    (
        "OPER",
        "OPER <name> <password>",
        "Become an operator.",
        false,
    ),
    (
        "PASS",
        "PASS <password>",
        "The server password, when registering (none is needed here).",
        false,
    ),
    (
        "PING",
        "PING <token>",
        "Ask the server to answer with PONG.",
        false,
    ),
    (
        "PART",
        "PART <#channel>[,…] [:reason]",
        "Leave channels.",
        false,
    ),
    (
        "PRIVMSG",
        "PRIVMSG <target>[,…] :<text>",
        "Send a message to channels or users.",
        false,
    ),
    ("QUIT", "QUIT [:reason]", "Disconnect.", false),
    ("REHASH", "REHASH", "Reload the configuration file.", true),
    (
        "SETNAME",
        "SETNAME :<real name>",
        "Change your real name (with the setname capability).",
        false,
    ),
    ("STATS", "STATS k", "List the K-lines.", true),
    (
        "TAGMSG",
        "TAGMSG <target>",
        "Send only tags (with the message-tags capability).",
        false,
    ),
    ("TIME", "TIME", "The server's time.", false),
    (
        "TOPIC",
        "TOPIC <#channel> [:topic]",
        "Show or change a channel's topic.",
        false,
    ),
    ("UNKLINE", "UNKLINE <user@host>", "Remove a K-line.", true),
    (
        "USER",
        "USER <user> 0 * :<real name>",
        "Your user name and real name, when registering.",
        false,
    ),
    (
        "USERHOST",
        "USERHOST <nick> [nick…]",
        "Some nicks' user@host.",
        false,
    ),
    (
        "VERSION",
        "VERSION",
        "The server's version and what it supports.",
        false,
    ),
    (
        "WALLOPS",
        "WALLOPS :<text>",
        "Message everyone with user mode +w.",
        true,
    ),
    ("WHO", "WHO <#channel|mask>", "List users.", false),
    ("WHOIS", "WHOIS <nick>", "About a user.", false),
    (
        "WHOWAS",
        "WHOWAS <nick>[,…] [count]",
        "Who used a nick recently.",
        false,
    ),
];

/// A core command's syntax and whether it's for operators only.
pub fn help_entry(name: &str) -> Option<(&'static str, bool)> {
    HELP.iter()
        .find(|(n, ..)| *n == name)
        .map(|(_, usage, _, oper)| (*usage, *oper))
}

/// `HELP [command]` (also `HELPOP`): the index or one command's syntax.
pub fn help(srv: &mut Server, id: SessionId, p: &[String]) {
    let modules = srv.module_commands(id);
    let s = &mut srv.core;
    let oper = s.user_of(id).oper.is_some();
    let Some(subject) = p.first().filter(|t| !t.is_empty()) else {
        let mut names: Vec<String> = HELP
            .iter()
            .filter(|(_, _, _, op)| oper || !op)
            .map(|(name, ..)| name.to_string())
            .chain(modules.iter().map(|(name, _)| name.clone()))
            .collect();
        names.sort();
        names.dedup();
        s.numeric(id, RPL_HELPSTART, ["*", "Commands you can use:"]);
        let overhead = s.config.name.len() + s.user_of(id).nick().len() + 14;
        for line in pack(&names, MAX_LINE - overhead) {
            s.numeric(id, RPL_HELPTXT, ["*", line.as_str()]);
        }
        let mut services: Vec<String> = s
            .users
            .values()
            .filter(|u| u.pseudo.is_some())
            .map(|u| u.nick().to_string())
            .collect();
        services.sort();
        if !services.is_empty() {
            let text = format!("Services: {} (/msg <name> HELP)", services.join(", "));
            s.numeric(id, RPL_HELPTXT, ["*", text.as_str()]);
        }
        s.numeric(id, RPL_HELPTXT, ["*", "HELP <command> tells more."]);
        s.numeric(id, RPL_ENDOFHELP, ["*", "End of /HELP"]);
        return;
    };
    let subject = subject.to_ascii_uppercase();
    match HELP.iter().find(|(name, ..)| *name == subject) {
        Some((_, syntax, what, op)) if oper || !op => {
            s.numeric(id, RPL_HELPSTART, [subject.as_str(), syntax]);
            s.numeric(id, RPL_HELPTXT, [subject.as_str(), what]);
            s.numeric(id, RPL_ENDOFHELP, [subject.as_str(), "End of /HELP"]);
        }
        _ if let Some((_, usage)) = modules.iter().find(|(name, _)| *name == subject) => {
            let usage = usage.clone().unwrap_or_else(|| subject.clone());
            s.numeric(id, RPL_HELPSTART, [subject.as_str(), usage.as_str()]);
            s.numeric(
                id,
                RPL_HELPTXT,
                [
                    subject.as_str(),
                    "Provided by the services; see /msg NickServ HELP.",
                ],
            );
            s.numeric(id, RPL_ENDOFHELP, [subject.as_str(), "End of /HELP"]);
        }
        _ => {
            s.numeric(
                id,
                ERR_HELPNOTFOUND,
                [subject.as_str(), "No help available on this topic"],
            );
        }
    }
}
