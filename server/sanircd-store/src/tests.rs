use std::sync::{Arc, Barrier};

use super::*;

fn record(name: &str, password: &str) -> AccountRecord {
    AccountRecord {
        name: name.into(),
        password: password.into(),
        registered: 1000,
        last_seen: 1000,
        cloak: true,
        certs: Vec::new(),
    }
}

#[test]
fn certificate_fingerprints() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("services.db");
    let (store, _) = Store::open(&path).unwrap();
    store.create_account(record("Alice", "p")).unwrap();
    store.create_account(record("Bob", "p")).unwrap();
    store.create_account(record("Carol", "p")).unwrap();

    store.add_cert("ALICE", "aa", 10).unwrap();
    store.add_cert("alice", "bb", 11).unwrap();
    // One account per fingerprint, the same one included.
    assert!(matches!(
        store.add_cert("alice", "aa", 12),
        Err(StoreError::Exists)
    ));
    assert!(matches!(
        store.add_cert("bob", "aa", 12),
        Err(StoreError::Exists)
    ));
    assert!(matches!(
        store.add_cert("nobody", "cc", 12),
        Err(StoreError::NotFound)
    ));
    store.add_cert("bob", "cc", 13).unwrap();
    store.add_cert("carol", "dd", 14).unwrap();
    // Only from the account it is on.
    assert!(matches!(
        store.remove_cert("bob", "bb"),
        Err(StoreError::NotFound)
    ));
    store.remove_cert("alice", "bb").unwrap();
    store.add_cert("alice", "ee", 15).unwrap();
    // Dropping an account frees its fingerprints.
    store.drop_account("carol").unwrap();
    store.create_account(record("Dave", "p")).unwrap();
    store.add_cert("dave", "dd", 16).unwrap();
    drop(store);

    let (_store, snapshot) = Store::open(&path).unwrap();
    let certs: Vec<(&str, Vec<&str>)> = snapshot
        .accounts
        .iter()
        .map(|a| {
            (
                a.name.as_str(),
                a.certs.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        certs,
        vec![
            ("Alice", vec!["aa", "ee"]),
            ("Bob", vec!["cc"]),
            ("Dave", vec!["dd"]),
        ]
    );
}

#[test]
fn store_is_send_sync_clone() {
    fn check<T: Send + Sync + Clone>() {}
    check::<Store>();
}

#[test]
fn in_memory_operations() {
    let (store, snapshot) = Store::open_in_memory().unwrap();
    assert!(snapshot.accounts.is_empty());

    store.create_account(record("Alice", "p1")).unwrap();
    assert!(matches!(
        store.create_account(record("ALICE", "p2")),
        Err(StoreError::Exists)
    ));

    store.set_password("alice", "p3").unwrap();
    assert!(matches!(
        store.set_password("bob", "x"),
        Err(StoreError::NotFound)
    ));

    store.touch("aLiCe", 2000);
    store.touch("nobody", 2000);
    store.flush().unwrap();

    store.drop_account("ALICE").unwrap();
    assert!(matches!(
        store.drop_account("alice"),
        Err(StoreError::NotFound)
    ));
    // The key is free again.
    store.create_account(record("alice", "p4")).unwrap();
}

#[test]
fn reopen_shows_committed_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("services.db");

    let (store, _) = Store::open(&path).unwrap();
    store.create_account(record("Alice", "p1")).unwrap();
    store.create_account(record("Bob", "b1")).unwrap();
    store.set_password("ALICE", "p2").unwrap();
    store.set_cloak("alice", false).unwrap();
    assert!(matches!(
        store.set_cloak("nobody", false),
        Err(StoreError::NotFound)
    ));
    store.touch("alice", 5000);
    store.drop_account("bob").unwrap();
    store.flush().unwrap();
    drop(store);

    let (_store, snapshot) = Store::open(&path).unwrap();
    assert_eq!(
        snapshot.accounts,
        vec![AccountRecord {
            name: "Alice".into(),
            password: "p2".into(),
            registered: 1000,
            last_seen: 5000,
            cloak: false,
            certs: Vec::new(),
        }]
    );
}

#[test]
fn concurrent_creates_are_group_committed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("services.db");
    let (store, _) = Store::open(&path).unwrap();

    let mut names: Vec<String> = (0..50).map(|i| format!("User{i:02}")).collect();
    names.push("Dup".into());
    names.push("DUP".into());
    let barrier = Arc::new(Barrier::new(names.len()));

    let handles: Vec<_> = names
        .into_iter()
        .map(|name| {
            let store = store.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                let result = store.create_account(record(&name, "pw"));
                (name, result)
            })
        })
        .collect();

    let mut dup_ok = 0;
    let mut dup_exists = 0;
    for handle in handles {
        let (name, result) = handle.join().unwrap();
        if name.eq_ignore_ascii_case("dup") {
            match result {
                Ok(()) => dup_ok += 1,
                Err(StoreError::Exists) => dup_exists += 1,
                Err(e) => panic!("{name}: {e}"),
            }
        } else {
            result.unwrap();
        }
    }
    assert_eq!((dup_ok, dup_exists), (1, 1));
    drop(store);

    let (_store, snapshot) = Store::open(&path).unwrap();
    assert_eq!(snapshot.accounts.len(), 51);
    let keys: Vec<String> = snapshot.accounts.iter().map(|a| key(&a.name)).collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
}

#[test]
fn newer_schema_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("services.db");
    drop(Store::open(&path).unwrap());

    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", 99).unwrap();
    drop(conn);

    match Store::open(&path) {
        Err(StoreError::Db(msg)) => assert!(msg.contains("newer"), "{msg}"),
        Err(e) => panic!("unexpected error: {e}"),
        Ok(_) => panic!("opened a newer schema"),
    }
}

#[test]
fn calls_after_writer_is_gone_are_closed() {
    let (tx, rx) = mpsc::channel();
    drop(rx);
    let store = Store { tx };
    assert!(matches!(store.flush(), Err(StoreError::Closed)));
    store.touch("alice", 1);
}

fn ban(mask: &str, set_at: i64) -> BanRecord {
    BanRecord {
        mask: mask.into(),
        setter: "Alice".into(),
        set_at,
    }
}

fn access(account: &str, role: &str) -> AccessRecord {
    AccessRecord {
        account: account.into(),
        role: role.into(),
        added_by: "Alice".into(),
        added_at: 1500,
    }
}

fn channel(name: &str, founder: &str) -> ChannelRecord {
    ChannelRecord {
        name: name.into(),
        founder: founder.into(),
        registered: 1200,
        state: ChannelState::default(),
        access: Vec::new(),
    }
}

/// A store with the accounts Alice, Bob and Carol.
fn store_with_accounts(path: &std::path::Path) -> Store {
    let (store, _) = Store::open(path).unwrap();
    for name in ["Alice", "Bob", "Carol"] {
        store.create_account(record(name, "pw")).unwrap();
    }
    store
}

fn reopen(store: Store, path: &std::path::Path) -> (Store, Snapshot) {
    drop(store);
    Store::open(path).unwrap()
}

#[test]
fn channel_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("services.db");
    let store = store_with_accounts(&path);

    let created = ChannelRecord {
        name: "#Chat".into(),
        founder: "alice".into(),
        registered: 1200,
        state: ChannelState {
            topic: Some(TopicRecord {
                text: "Welcome".into(),
                setter: "Alice".into(),
                set_at: 1300,
            }),
            modes: "nt".into(),
            key: Some("secret".into()),
            limit: Some(25),
            bans: vec![ban("z!*@*", 1400), ban("a!*@*", 1401)],
            excepts: vec![ban("friend!*@*", 1402)],
            invex: vec![ban("*!*@trusted.example", 1403)],
        },
        access: vec![access("CAROL", "op"), access("Bob", "voice")],
    };
    store.create_channel(created.clone()).unwrap();
    store.create_channel(channel("#Empty", "Bob")).unwrap();

    let (_store, snapshot) = reopen(store, &path);
    let expected = ChannelRecord {
        // Display names come from the accounts table.
        founder: "Alice".into(),
        // Sorted by account key.
        access: vec![access("Bob", "voice"), access("Carol", "op")],
        ..created
    };
    assert_eq!(snapshot.channels, vec![expected, channel("#Empty", "Bob")]);
}

#[test]
fn create_channel_errors() {
    let (store, _) = Store::open_in_memory().unwrap();
    store.create_account(record("Alice", "pw")).unwrap();
    store.create_channel(channel("#Chat", "Alice")).unwrap();
    assert!(matches!(
        store.create_channel(channel("#CHAT", "Alice")),
        Err(StoreError::Exists)
    ));
    assert!(matches!(
        store.create_channel(channel("#Other", "Nobody")),
        Err(StoreError::NotFound)
    ));
    // An unknown account in the access list rolls back the whole channel.
    let mut bad = channel("#Other", "Alice");
    bad.access = vec![access("Nobody", "op")];
    assert!(matches!(
        store.create_channel(bad),
        Err(StoreError::NotFound)
    ));
    store.create_channel(channel("#other", "Alice")).unwrap();
}

#[test]
fn access_founder_and_state_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("services.db");
    let store = store_with_accounts(&path);
    let mut created = channel("#Chat", "Alice");
    created.state.bans = vec![ban("old1!*@*", 1), ban("old2!*@*", 2)];
    store.create_channel(created).unwrap();

    // Add, replace, remove.
    store
        .set_access("#chat", "bob", Some("op"), "Alice", 10)
        .unwrap();
    store
        .set_access("#CHAT", "Bob", Some("voice"), "Carol", 20)
        .unwrap();
    store
        .set_access("#Chat", "carol", Some("op"), "Alice", 30)
        .unwrap();
    store
        .set_access("#chat", "CAROL", None, "Alice", 40)
        .unwrap();

    for result in [
        store.set_access("#nope", "bob", Some("op"), "Alice", 1),
        store.set_access("#chat", "nobody", Some("op"), "Alice", 1),
        store.set_access("#chat", "carol", None, "Alice", 1),
        store.set_access("#nope", "bob", None, "Alice", 1),
        store.set_founder("#nope", "bob"),
        store.set_founder("#chat", "nobody"),
    ] {
        assert!(matches!(result, Err(StoreError::NotFound)), "{result:?}");
    }

    store.set_founder("#CHAT", "carol").unwrap();

    let state = ChannelState {
        topic: Some(TopicRecord {
            text: "New".into(),
            setter: "Carol".into(),
            set_at: 50,
        }),
        modes: "imnt".into(),
        key: None,
        limit: Some(5),
        bans: vec![ban("new!*@*", 60)],
        excepts: Vec::new(),
        invex: vec![ban("*!*@other.example", 61)],
    };
    store.save_channel_state("#chat", state.clone());
    store.save_channel_state("#nope", state.clone());
    store.flush().unwrap();

    let (_store, snapshot) = reopen(store, &path);
    assert_eq!(
        snapshot.channels,
        vec![ChannelRecord {
            name: "#Chat".into(),
            founder: "Carol".into(),
            registered: 1200,
            state,
            access: vec![AccessRecord {
                account: "Bob".into(),
                role: "voice".into(),
                added_by: "Carol".into(),
                added_at: 20,
            }],
        }]
    );
}

#[test]
fn drops_cascade() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("services.db");
    let store = store_with_accounts(&path);

    let mut gone = channel("#Gone", "Alice");
    gone.state.bans = vec![ban("x!*@*", 1)];
    gone.access = vec![access("Bob", "op")];
    store.create_channel(gone).unwrap();

    let mut alices = channel("#Alices", "Alice");
    alices.state.bans = vec![ban("y!*@*", 1)];
    alices.access = vec![access("Bob", "op"), access("Carol", "op")];
    store.create_channel(alices).unwrap();

    let mut bobs = channel("#Bobs", "Bob");
    bobs.state.bans = vec![ban("z!*@*", 1)];
    bobs.access = vec![access("Alice", "op"), access("Carol", "voice")];
    store.create_channel(bobs).unwrap();

    store.drop_channel("#GONE").unwrap();
    assert!(matches!(
        store.drop_channel("#gone"),
        Err(StoreError::NotFound)
    ));
    store.drop_account("alice").unwrap();

    let (_store, snapshot) = reopen(store, &path);
    let mut bobs = channel("#Bobs", "Bob");
    bobs.state.bans = vec![ban("z!*@*", 1)];
    bobs.access = vec![access("Carol", "voice")];
    assert_eq!(snapshot.channels, vec![bobs]);

    // No orphaned rows are left behind.
    let conn = rusqlite::Connection::open(&path).unwrap();
    let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT COUNT(*) FROM channel_bans"), 1);
    assert_eq!(count("SELECT COUNT(*) FROM channel_access"), 1);
}

#[test]
fn v1_database_is_migrated() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("services.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE accounts (
             key        TEXT PRIMARY KEY,
             name       TEXT NOT NULL,
             password   TEXT NOT NULL,
             registered INTEGER NOT NULL,
             last_seen  INTEGER NOT NULL
         );
         INSERT INTO accounts VALUES ('alice', 'Alice', 'pw', 1000, 1000);
         PRAGMA user_version = 1;",
    )
    .unwrap();
    drop(conn);

    let (store, snapshot) = Store::open(&path).unwrap();
    assert_eq!(snapshot.accounts, vec![record("Alice", "pw")]);
    assert!(snapshot.channels.is_empty());
    store.create_channel(channel("#Chat", "Alice")).unwrap();

    let (_store, snapshot) = reopen(store, &path);
    assert_eq!(snapshot.channels, vec![channel("#Chat", "Alice")]);
    let conn = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 6);
}

#[test]
fn klines_survive_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("k.db");
    let (store, snapshot) = Store::open(&path).unwrap();
    assert!(snapshot.klines.is_empty());
    let kline = |mask: &str, reason: &str, expires| KlineRecord {
        mask: mask.into(),
        reason: reason.into(),
        set_by: "alice".into(),
        set_at: 1_800_000_000,
        expires,
    };
    store
        .add_kline(kline("*@198.51.100.0/24", "spam", None))
        .unwrap();
    store
        .add_kline(kline("*@2001:db8::/32", "flood", Some(1_800_003_600)))
        .unwrap();
    // The same mask again replaces it.
    store
        .add_kline(kline("*@198.51.100.0/24", "more spam", None))
        .unwrap();
    store.remove_kline("*@2001:db8::/32").unwrap();
    assert!(matches!(
        store.remove_kline("*@nothing"),
        Err(StoreError::NotFound)
    ));
    let (_store, snapshot) = reopen(store, &path);
    assert_eq!(
        snapshot.klines,
        vec![kline("*@198.51.100.0/24", "more spam", None)]
    );
}
