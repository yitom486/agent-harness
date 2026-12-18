#![cfg(feature = "sqlite")]
use agent_harness::{
    Channel, Error, Harness, Image, Key, MAX_IMAGE_BYTES, MAX_IMAGES, Start, State,
};
use rusqlite::Connection;

fn page() -> Image {
    Image::new(
        "image/gif",
        b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;"
            .to_vec(),
    )
    .unwrap()
}
fn key() -> Key {
    Key::new("test", "user", Channel::Topic, "image")
}

#[test]
fn corrupt_attachment_cannot_be_claimed_or_downgraded_to_text() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("db");
    let key = key();
    let mut db = Harness::open(&file).unwrap();
    db.enqueue_with_images(&key, "worker", "one", "question", &[page()])
        .unwrap();
    drop(db);
    let raw = Connection::open(&file).unwrap();
    let mut corrupted = page().bytes().to_vec();
    corrupted[7] = 1;
    raw.execute("UPDATE turn_images SET data=?", [corrupted])
        .unwrap();
    let mut db = Harness::open(&file).unwrap();
    assert!(matches!(
        db.claim_next(&key, "worker"),
        Err(Error::DatabaseFormat)
    ));
    raw.execute("DELETE FROM turn_images", []).unwrap();
    assert!(matches!(
        db.claim_next(&key, "worker"),
        Err(Error::DatabaseFormat)
    ));
    assert!(matches!(
        db.enqueue(&key, "worker", "one", "question"),
        Err(Error::Conflict)
    ));
    assert_eq!(db.status(&key, "one").unwrap(), Some(State::Queued));
    assert!(db.pending(&key).unwrap().is_none());
}

#[test]
fn snapshots_are_atomic_bounded_and_cleaned_up_on_failed_open() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("db");
    let mut db = Harness::open(&file).unwrap();
    let key = key();
    assert!(Image::new("image/png", page().bytes().into()).is_err());
    assert!(Image::new("image/gif", vec![0; MAX_IMAGE_BYTES + 1]).is_err());
    assert!(
        db.enqueue_with_images(&key, "worker", "x", "", &vec![page(); MAX_IMAGES + 1])
            .is_err()
    );
    let raw = Connection::open(&file).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER fail_page BEFORE INSERT ON turn_images WHEN new.position=1
      BEGIN SELECT RAISE(ABORT,'disk error'); END;",
    )
    .unwrap();
    assert!(
        db.enqueue_with_images(&key, "worker", "x", "", &[page(), page()])
            .is_err()
    );
    assert!(db.status(&key, "x").unwrap().is_none());
    let count = || {
        raw.query_row("SELECT count(*) FROM turn_images", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    assert_eq!(count(), 0);
    let Start::Ready { ticket, .. } = db
        .begin_with_images(&key, "worker", "x", "", &[page()])
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(count(), 1);
    db.cancel_open(&ticket).unwrap();
    assert_eq!(count(), 0);
}
