#![cfg(feature = "sqlite")]

use rusqlite::Connection;
use std::collections::BTreeSet;
use std::time::Instant;
use turnforge::{
    Channel, Error, Harness, Key, Start,
    memory::{Author, SEARCH, SERVER},
};

fn seed(db: &mut Harness, key: &Key, name: &str, notes: &[&str]) {
    let Start::Ready { ticket, .. } = db.begin(key, "local", "one", "private transcript").unwrap()
    else {
        panic!()
    };
    db.bind(&ticket, name).unwrap();
    db.complete(&ticket, "private output").unwrap();
    for note in notes {
        db.remember(key, "one", note).unwrap();
    }
}

#[test]
fn literal_recall_and_ranking_respect_grants_before_limit() {
    let mut db = Harness::open(":memory:").unwrap();
    let main = Key::new("w", "alice", Channel::Main, "default");
    let topic = Key::new("w", "alice", Channel::Topic, "reading");
    let private = Key::new("w", "alice", Channel::Topic, "private");
    let other = Key::new("w", "bob", Channel::Topic, "reading");
    let notes = [
        "Inference",
        "inference review",
        "Reading: INFERENCE review",
        "日本語 読解 第三課",
        "中文阅读理解",
        "カタカナとひらがな",
        "100%_a",
        "he said \"yes\"",
        "literal \" OR *",
        "🙂📖🧩 puzzle",
        "語",
        "naïve café",
        "あいうえお",
        "책을 읽다",
        "N3 読解",
    ];
    seed(&mut db, &topic, "1", &notes);
    seed(&mut db, &private, "2", &notes);
    seed(&mut db, &other, "3", &notes);
    db.set_tool_access(&main, SERVER, SEARCH, true).unwrap();
    db.set_memory_access(&main, &topic, true).unwrap();
    let queries = [
        "INFER",
        "Inference",
        "語",
        "読解",
        "日本語",
        "阅读理",
        "中文",
        "カタカナ",
        "100%",
        "%_a",
        "_",
        "\"yes\"",
        "\" OR *",
        "*",
        "🙂📖🧩",
        "📖",
        "aïv",
        "café",
        "CAFÉ",
        "いうえ",
        "책을 읽",
        "N3",
        "private",
        "missing",
    ];
    let mut matched = 0;
    for q in queries {
        let expected = notes
            .iter()
            .copied()
            .filter(|s| s.to_ascii_lowercase().contains(&q.to_ascii_lowercase()))
            .collect::<BTreeSet<_>>();
        let got = db.search_memory(&main, q, 20).unwrap();
        assert_eq!(got.len(), expected.len(), "{q}");
        assert!(got.iter().all(|n| n.name == "reading"));
        assert_eq!(
            got.iter().map(|n| n.text.as_str()).collect::<BTreeSet<_>>(),
            expected,
            "{q}"
        );
        matched += got.len();
    }
    eprintln!(
        "{} literal queries, {matched} expected matches, no missing or extra rows",
        queries.len()
    );
    let ranked = db.search_memory(&main, "inference", 3).unwrap();
    assert_eq!(
        ranked.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(),
        notes[..3]
    );
    for (query, first) in [
        // Both rows contain the words out of order. The later note wins the tie.
        ("review inference", notes[2]),
        ("inference review", notes[1]),
        ("読解 日本語", notes[3]),
        ("読解 N3", "N3 読解"),
        ("語 課", notes[3]),
    ] {
        assert_eq!(
            db.search_memory_terms(&main, query, 1).unwrap()[0].text,
            first
        );
    }
    assert!(matches!(
        db.search_memory_terms(&main, "1 2 3 4 5 6 7 8 9", 1),
        Err(Error::Invalid)
    ));
    db.set_memory_access(&main, &topic, false).unwrap();
    assert!(
        db.search_memory_terms(&main, "読解 日本語", 1)
            .unwrap()
            .is_empty()
    );
    for q in queries {
        assert!(db.search_memory(&main, q, 1).unwrap().is_empty());
    }
}

#[test]
fn v6_upgrade_rebuilds_index_and_preserves_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let old = Connection::open(&path).unwrap();
    for sql in [
        include_str!("../src/migrations/001.sql"),
        include_str!("../src/migrations/002.sql"),
        include_str!("../src/migrations/003.sql"),
        include_str!("../src/migrations/004.sql"),
        include_str!("../src/migrations/005.sql"),
        include_str!("../src/migrations/006.sql"),
    ] {
        old.execute_batch(sql).unwrap();
    }
    old.execute_batch("INSERT INTO sessions VALUES(1,'w','a','main','home','r','thread');
        INSERT INTO turns(seq,session,request,input,phase,output) VALUES(1,1,'q','input','done','output');
        INSERT INTO memories(id,turn,body) VALUES('original',1,'日本語旧版');
        INSERT INTO tool_access VALUES
            ('w','a','main','home','agent-harness-memory','memory_search'),
            ('w','a','main','home','agent-harness-memory','custom_tool'),
            ('w','b','main','home','agent-harness-memory','memory_get'),
            ('w','b','main','home','turnforge-memory','memory_get');").unwrap();
    drop(old);
    let mut db = Harness::open(&path).unwrap();
    let key = Key::new("w", "a", Channel::Main, "home");
    let previous = "agent-harness-memory";
    let other = Key::new("w", "b", Channel::Main, "home");
    assert!(db.tool_allowed(&other, SERVER, "memory_get").unwrap());
    assert!(!db.tool_allowed(&other, previous, "memory_get").unwrap());
    assert!(!db.tool_allowed(&key, SERVER, "memory_get").unwrap());
    assert!(!db.tool_allowed(&key, previous, SEARCH).unwrap());
    assert!(db.tool_allowed(&key, previous, "custom_tool").unwrap());
    assert!(!db.tool_allowed(&key, SERVER, "custom_tool").unwrap());
    let note = db.search_memory(&key, "日本語", 1).unwrap().pop().unwrap();
    assert_eq!(note.id, "original");
    assert_eq!(note.author, Author::Host);
    assert_eq!(note.request, "q");
    assert_eq!(note.updated_request, "q");
    assert_eq!((note.created_at_ms, note.updated_at_ms), (None, None));
    assert_eq!(
        db.revise_memory(&key, "q", &note.id, 1, "訂正版").unwrap(),
        Some(2)
    );
    assert!(db.search_memory(&key, "日本語", 1).unwrap().is_empty());
    assert_eq!(db.search_memory(&key, "訂正版", 1).unwrap().len(), 1);
    assert!(db.forget_revision(&key, &note.id, 2).unwrap());
    Connection::open(&path)
        .unwrap()
        .execute_batch("INSERT INTO memory_fts(memory_fts,rank) VALUES('integrity-check',1)")
        .unwrap();
}

// Compare the candidate predicates only. Wall clock timing is diagnostic, never a pass criterion.
#[test]
fn selective_trigrams_match_scan() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Harness::open(&path).unwrap();
    let key = Key::new("w", "a", Channel::Main, "home");
    seed(&mut db, &key, "thread", &["one distinct needle"]);
    db.set_tool_access(&key, SERVER, SEARCH, true).unwrap();
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("WITH RECURSIVE rows(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM rows WHERE i<5000)
        INSERT INTO memories(turn,updated_turn,body,author) SELECT 1,1,'多言語 reading sample '||i,'host' FROM rows;").unwrap();
    let measure = |sql: &str| {
        let mut stmt = conn.prepare(sql).unwrap();
        let start = Instant::now();
        for _ in 0..20 {
            let ids = stmt
                .query_map(["needle"], |r| r.get::<_, i64>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(ids, [1]);
        }
        start.elapsed()
    };
    let scan = measure("SELECT seq FROM memories WHERE instr(lower(body),lower(?1))>0");
    let indexed = measure(
        "SELECT seq FROM memories WHERE seq IN (SELECT rowid FROM memory_fts WHERE memory_fts MATCH ?1) AND instr(lower(body),lower(?1))>0",
    );
    eprintln!("5001 notes, 20 selective probes: scan {scan:?}, trigram + literal {indexed:?}");
    assert_eq!(
        db.search_memory(&key, "needle", 1).unwrap()[0].text,
        "one distinct needle"
    );
}
