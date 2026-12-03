use notify_parser::{open_regular, LineCursor, BATCH_BYTES};
use std::{fs, io::Write};

#[test]
fn append_through_open_writer_preserves_partial_utf8_crlf_and_seed_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    fs::write(&path, b"\xef\xbb\xbf{\"old\":true}\n{\"reply\":\"").unwrap();
    let mut input = open_regular(&path).unwrap();
    let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
    let mut cursor = LineCursor::attach(&mut input, Some(4096)).unwrap();
    let seed = cursor.jsonl(&mut input).unwrap();
    assert_eq!(seed.records.len(), 1);
    assert!(seed.records[0].historical);
    let symbol = "好".as_bytes();
    writer.write_all(&symbol[..1]).unwrap();
    assert!(cursor.jsonl(&mut input).unwrap().records.is_empty());
    writer.write_all(&symbol[1..]).unwrap();
    writer.write_all(b"\"}\r").unwrap();
    assert!(cursor.jsonl(&mut input).unwrap().records.is_empty());
    writer.write_all(b"\nnot json\n{\"next\":2}\n").unwrap();
    let batch = cursor.jsonl(&mut input).unwrap();
    assert!(!batch.reset);
    assert!(batch.records.iter().all(|r| !r.historical));
    assert_eq!(batch.invalid, 1);
    assert_eq!(batch.records[0].value["reply"], "好");
    assert_eq!(batch.records[1].value["next"], 2);
    assert_eq!(cursor.offset(), path.metadata().unwrap().len());
}

#[test]
fn truncation_regrowth_same_size_replacement_and_rename_are_distinct() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    fs::write(&path, b"{\"n\":1}\n{\"partial\":").unwrap();
    let mut input = open_regular(&path).unwrap();
    let mut cursor = LineCursor::attach(&mut input, None).unwrap();
    assert_eq!(cursor.jsonl(&mut input).unwrap().records.len(), 1);
    fs::write(&path, b"{\"n\":2}\n{\"n\":3}\n{\"n\":4}\n").unwrap();
    let rewritten = cursor.jsonl(&mut input).unwrap();
    assert!(
        rewritten.reset,
        "truncated and regrew before the reader ran"
    );
    assert_eq!(rewritten.records[0].value["n"], 2);
    let rename = dir.path().join("old.jsonl");
    fs::rename(&path, &rename).unwrap();
    let mut old = open_regular(&rename).unwrap();
    assert!(!cursor.jsonl(&mut old).unwrap().reset);
    fs::write(&path, b"{\"n\":2}\n{\"n\":3}\n{\"n\":4}\n").unwrap();
    let mut replacement = open_regular(&path).unwrap();
    assert!(
        cursor.jsonl(&mut replacement).unwrap().reset,
        "same size and bytes have a new identity"
    );
    fs::write(&path, b"{\"n\":9}\n").unwrap();
    let shortened = cursor.jsonl(&mut replacement).unwrap();
    assert!(shortened.reset);
    assert_eq!(shortened.records[0].value["n"], 9);
}

#[test]
fn large_seed_and_oversized_lines_are_bounded_and_recover() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.jsonl");
    let mut writer = fs::File::create(&path).unwrap();
    writer.write_all(&vec![b'x'; BATCH_BYTES * 2 + 1]).unwrap();
    writer.write_all(b"\n{\"end\":true}\n").unwrap();
    let mut input = open_regular(&path).unwrap();
    let mut cursor = LineCursor::attach(&mut input, None).unwrap();
    assert!(cursor.jsonl(&mut input).unwrap().more);
    assert!(cursor.jsonl(&mut input).unwrap().more);
    let recovered = cursor.jsonl(&mut input).unwrap();
    assert_eq!(recovered.invalid, 1);
    assert_eq!(recovered.records[0].value["end"], true);
    let mut tail = LineCursor::attach(&mut input, Some(100)).unwrap();
    writer.write_all(b"{\"late\":true}\n").unwrap();
    let batch = tail.jsonl(&mut input).unwrap();
    assert_eq!(batch.records.len(), 2);
    assert!(batch.records[0].historical);
    assert!(!batch.records[1].historical);
    assert_eq!(tail.offset(), writer.metadata().unwrap().len());
}
