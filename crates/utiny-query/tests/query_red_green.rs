//! P4.1 red-green contract: content-addressed inputs, memoized cells.

use utiny_query::{
    InputStamp, QueryDb, QueryKey, Tracker, Verify, fingerprint_bytes, fingerprint_str,
};

fn key(id: &str) -> QueryKey {
    QueryKey::new("sig", id)
}

fn stamp(id: &str, text: &str) -> InputStamp {
    InputStamp::new(id, fingerprint_str(text))
}

#[test]
fn test_p41_01_green_reuses_unchanged_cell() {
    let mut db: QueryDb<String> = QueryDb::new();
    let body = "fn a() -> i32 { 1 }";
    db.set_input("fn:a", fingerprint_str(body));
    db.insert(key("a"), "sig-a-v1".to_string(), vec![stamp("fn:a", body)]);
    match db.verify(&key("a")) {
        Verify::Green(value) => assert_eq!(value, "sig-a-v1"),
        Verify::Red => panic!("cell must stay green when its input is unchanged"),
    }
}

#[test]
fn test_p41_02_red_when_read_input_changed_then_green_after_recompute() {
    let mut db: QueryDb<String> = QueryDb::new();
    let v1 = "fn a() -> i32 { 1 }";
    let v2 = "fn a() -> i32 { 2 }";
    db.set_input("fn:a", fingerprint_str(v1));
    db.insert(key("a"), "sig-a-v1".to_string(), vec![stamp("fn:a", v1)]);
    db.set_input("fn:a", fingerprint_str(v2));
    assert!(
        matches!(db.verify(&key("a")), Verify::Red),
        "changed input must turn the cell red"
    );
    db.insert(key("a"), "sig-a-v2".to_string(), vec![stamp("fn:a", v2)]);
    match db.verify(&key("a")) {
        Verify::Green(value) => assert_eq!(value, "sig-a-v2"),
        Verify::Red => panic!("recomputed cell must be green"),
    }
}

#[test]
fn test_p41_03_red_when_cell_missing_or_evicted() {
    let mut db: QueryDb<u64> = QueryDb::new();
    assert!(matches!(db.verify(&key("ghost")), Verify::Red));
    db.set_input("fn:x", fingerprint_str("x"));
    db.insert(key("x"), 7, vec![stamp("fn:x", "x")]);
    assert!(matches!(db.verify(&key("x")), Verify::Green(_)));
    assert_eq!(db.evict(&key("x")), Some(7));
    assert!(
        matches!(db.verify(&key("x")), Verify::Red),
        "evicted cell must be red"
    );
}

#[test]
fn test_p41_04_same_fingerprint_no_revision_bump() {
    let mut db: QueryDb<u64> = QueryDb::new();
    let text = "fn a() -> i32 { 1 }";
    db.set_input("fn:a", fingerprint_str(text));
    assert_eq!(db.revision(), 1);
    let before = db.revision();
    db.set_input("fn:a", fingerprint_str(text));
    assert_eq!(
        db.revision(),
        before,
        "identical content must not bump the revision"
    );
    db.set_input("fn:a", fingerprint_str("fn a() -> i32 { 2 }"));
    assert_eq!(db.revision(), before + 1);
}

#[test]
fn test_p41_05_fnv1a_known_vectors() {
    assert_eq!(fingerprint_bytes(b""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(fingerprint_bytes(b"a"), 0xaf63_dc4c_8601_ec8c);
    assert_eq!(fingerprint_str("abc"), fingerprint_str("abc"));
    assert_ne!(fingerprint_str("abc"), fingerprint_str("abd"));
}

#[test]
fn test_p41_06_dirty_keys_report_only_affected_cells() {
    let mut db: QueryDb<u64> = QueryDb::new();
    db.set_input("fn:a", fingerprint_str("a"));
    db.set_input("fn:b", fingerprint_str("b"));
    db.insert(key("a"), 1, vec![stamp("fn:a", "a")]);
    db.insert(key("b"), 2, vec![stamp("fn:b", "b")]);
    db.set_input("fn:a", fingerprint_str("a2"));
    assert_eq!(db.dirty_keys(), vec![key("a")]);
    assert!(matches!(db.verify(&key("b")), Verify::Green(_)));
}

#[test]
fn test_p41_07_tracker_dedupes_and_keeps_first_read_order() {
    let mut tracker = Tracker::new();
    tracker.read("fn:a", 1);
    tracker.read("fn:b", 2);
    tracker.read("fn:a", 1);
    assert_eq!(
        tracker.stamps(),
        &[InputStamp::new("fn:a", 1), InputStamp::new("fn:b", 2)]
    );
}

#[test]
fn test_p41_08_computed_revision_tracks_recompute_epoch() {
    let mut db: QueryDb<u64> = QueryDb::new();
    db.set_input("fn:a", fingerprint_str("v1"));
    db.insert(key("a"), 1, vec![stamp("fn:a", "v1")]);
    assert_eq!(db.computed_revision(&key("a")), Some(1));
    db.set_input("fn:a", fingerprint_str("v2"));
    db.insert(key("a"), 2, vec![stamp("fn:a", "v2")]);
    assert_eq!(db.computed_revision(&key("a")), Some(2));
    assert_eq!(db.computed_revision(&key("ghost")), None);
}
