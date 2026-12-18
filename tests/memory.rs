#![cfg(feature = "sqlite")]
use agent_harness::{
    Channel, Error, Harness, Key, Start,
    memory::{GET, SEARCH, SERVER},
};
use tempfile::tempdir;

fn done(db: &mut Harness, source: &Key, native: &str) {
    let Start::Ready { ticket, .. } = db.begin(source, "local", "turn", "private input").unwrap()
    else {
        panic!()
    };
    db.bind(&ticket, native).unwrap();
    db.complete(&ticket, "private response").unwrap();
}

#[test]
fn memory_sharing_is_direct_revocable_and_scoped() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("db");
    let mut db = Harness::open(&file).unwrap();
    let reader = Key::new("work", "alice", Channel::Main, "default");
    let topic = Key::new("work", "alice", Channel::Topic, "en-reading");
    let other = Key::new("work", "alice", Channel::Topic, "ja-reading");
    let foreign = Key::new("work", "bob", Channel::Topic, "en-reading");
    let distant = Key::new("home", "alice", Channel::Topic, "en-reading");
    for (i, source) in [&topic, &other, &foreign, &distant].into_iter().enumerate() {
        done(&mut db, source, &i.to_string());
        db.remember(source, "turn", "阅读").unwrap();
    }
    let id = db.remember(&topic, "turn", "阅读").unwrap();
    assert!(matches!(
        db.search_memory(&reader, "阅读", 10),
        Err(Error::Denied)
    ));
    db.set_tool_access(&reader, "other", SEARCH, true).unwrap();
    assert!(!db.tool_allowed(&reader, SERVER, SEARCH).unwrap());
    db.set_tool_access(&reader, SERVER, SEARCH, true).unwrap();
    assert!(db.search_memory(&reader, "阅读", 10).unwrap().is_empty());
    assert!(db.set_memory_access(&reader, &foreign, true).is_err());
    assert!(db.set_memory_access(&reader, &distant, true).is_err());
    db.set_memory_access(&reader, &topic, true).unwrap();
    db.set_memory_access(&topic, &other, true).unwrap();
    assert!(matches!(db.get_memory(&reader, &id), Err(Error::Denied)));
    db.set_tool_access(&reader, SERVER, GET, true).unwrap();
    drop(db);
    let mut db = Harness::open(&file).unwrap();
    let found = db.search_memory(&reader, "阅读", 10).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, id);
    assert_eq!(found[0].channel, Channel::Topic);
    assert_eq!(found[0].name, "en-reading");
    assert_eq!(found[0].request, "turn");
    assert_eq!(db.get_memory(&reader, &id).unwrap().unwrap().text, "阅读");
    assert!(db.search_memory(&reader, "private", 10).unwrap().is_empty());
    assert!(db.search_memory(&reader, "%", 10).unwrap().is_empty());
    assert!(db.search_memory(&reader, "阅读", 21).is_err());
    assert!(db.search_memory(&reader, " ", 10).is_err());
    assert!(db.history(&reader).unwrap().is_empty());
    db.set_memory_access(&reader, &topic, false).unwrap();
    assert!(db.get_memory(&reader, &id).unwrap().is_none());
    assert!(db.search_memory(&reader, "阅读", 5).unwrap().is_empty());
    db.set_tool_access(&reader, SERVER, SEARCH, false).unwrap();
    assert!(matches!(
        db.search_memory(&reader, "阅读", 5),
        Err(Error::Denied)
    ));
}

#[test]
fn only_finished_turns_can_be_curated_and_only_the_owner_can_forget() {
    let mut db = Harness::open(":memory:").unwrap();
    let origin = Key::new("w", "a", Channel::Topic, "name");
    let other = Key::new("w", "a", Channel::Main, "name");
    db.set_tool_access(&origin, SERVER, SEARCH, true).unwrap();
    assert!(db.remember(&origin, "turn", "note").is_err());
    let Start::Ready { ticket, .. } = db.begin(&origin, "local", "turn", "input").unwrap() else {
        panic!()
    };
    db.bind(&ticket, "native").unwrap();
    assert!(db.remember(&origin, "turn", "note").is_err());
    db.complete(&ticket, "result").unwrap();
    assert!(db.remember(&origin, "turn", " ").is_err());
    assert!(db.remember(&origin, "turn", &"x".repeat(4097)).is_err());
    let id = db.remember(&origin, "turn", "note").unwrap();
    assert_eq!(id, db.remember(&origin, "turn", "note").unwrap());
    assert!(!db.forget(&other, &id).unwrap());
    assert_eq!(db.search_memory(&origin, "Note", 10).unwrap().len(), 1);
    assert!(db.forget(&origin, &id).unwrap());
    assert!(db.search_memory(&origin, "note", 10).unwrap().is_empty());
    assert_eq!(db.history(&origin).unwrap().len(), 1);
}
