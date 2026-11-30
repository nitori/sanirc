use std::sync::{Arc, Barrier};

use super::*;

fn record(name: &str, password: &str) -> AccountRecord {
    AccountRecord {
        name: name.into(),
        password: password.into(),
        registered: 1000,
        last_seen: 1000,
    }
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
