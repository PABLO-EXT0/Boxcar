//! A peer that does not follow the rules, written frame by frame.

mod common;

use std::sync::Arc;

use boxcar_engine::*;
use common::*;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

const ID: &str = "0123456789abcdef0123456789abcdef";

async fn frame(s: &mut DuplexStream, kind: u8, body: &[u8]) {
    let mut f = (body.len() as u32).to_be_bytes().to_vec();
    f.push(kind);
    f.extend_from_slice(body);
    // The engine may already have hung up.
    let _ = s.write_all(&f).await;
}

async fn msg(s: &mut DuplexStream, m: Value) {
    frame(s, 0, &serde_json::to_vec(&m).unwrap()).await;
}

async fn connect(store: &Arc<StdStore>) -> (DuplexStream, Peer) {
    let (mut evil, ours) = tokio::io::duplex(1 << 20);
    let (handle, events) = Session::start(ours, store.clone(), store.clone(), config());
    msg(&mut evil, json!({"Hello": {"version": 1, "nonce": 1}})).await;
    (evil, Peer { handle, events })
}

async fn offer(s: &mut DuplexStream, transfer: &str, files: Value) {
    let n = files.as_array().unwrap().len();
    msg(
        s,
        json!({"Offer": {"transfer": transfer, "lots": ["x"], "files": n}}),
    )
    .await;
    msg(s, json!({ "Files": files })).await;
    msg(s, json!("OfferEnd")).await;
}

fn file(path: &[&str], size: u64) -> Value {
    json!({"lot": 0, "path": path, "size": size, "mtime": null})
}

async fn refused(peer: &mut Peer) -> Refusal {
    match peer.until(is_end).await.pop() {
        Some(Event::Refused { why, .. }) => why,
        other => panic!("{other:?}"),
    }
}

async fn broke(peer: &mut Peer) {
    let last = peer.until(is_end).await.pop();
    assert!(
        matches!(last, Some(Event::Disconnected(Disconnect::Protocol(_)))),
        "{last:?}"
    );
}

fn store() -> (tempfile::TempDir, Arc<StdStore>) {
    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(StdStore::new(tmp.path().join("in")));
    (tmp, store)
}

fn everything_in(tmp: &tempfile::TempDir) -> usize {
    tree(tmp.path()).len()
}

#[tokio::test]
async fn hostile_names_and_sizes_are_refused() {
    let (tmp, store) = store();
    let (mut s, mut peer) = connect(&store).await;
    let long = "n".repeat(300);
    for bad in [
        file(&["..", "escape"], 1),
        file(&["a", "..", "..", "escape"], 1),
        file(&["/etc/passwd"], 1),
        file(&["..\\escape"], 1),
        file(&[""], 1),
        file(&[], 1),
        file(&[&long], 1),
        file(&["a\u{0}b"], 1),
        file(&["huge"], u64::MAX),
        file(&["huge"], MAX_FILE_BYTES + 1),
        json!({"lot": 7, "path": ["a"], "size": 1, "mtime": null}),
    ] {
        offer(&mut s, ID, json!([file(&["ok"], 1), bad])).await;
        assert!(matches!(refused(&mut peer).await, Refusal::Invalid(_)));
    }
    // Far more than any disk holds, but each file within the limit.
    offer(&mut s, ID, json!([file(&["big"], MAX_FILE_BYTES)])).await;
    assert!(matches!(refused(&mut peer).await, Refusal::NoSpace { .. }));
    assert_eq!(everything_in(&tmp), 0);
}

#[tokio::test]
async fn hostile_frames_end_the_session() {
    let (tmp, store) = store();
    for transfer in ["../../../../escape", "short", ""] {
        let (mut s, mut peer) = connect(&store).await;
        offer(&mut s, transfer, json!([file(&["a"], 1)])).await;
        broke(&mut peer).await;
    }
    let (mut s, mut peer) = connect(&store).await;
    let _ = s.write_all(&[0xff, 0xff, 0xff, 0xff, 0]).await;
    broke(&mut peer).await;

    let (mut s, mut peer) = connect(&store).await;
    frame(&mut s, 0, b"not json").await;
    broke(&mut peer).await;

    let (mut s, mut peer) = connect(&store).await;
    msg(
        &mut s,
        json!({"Offer": {"transfer": ID, "lots": [], "files": 4_000_000_000u32}}),
    )
    .await;
    broke(&mut peer).await;

    let (mut s, mut peer) = connect(&store).await;
    msg(
        &mut s,
        json!({"Offer": {"transfer": ID, "lots": ["x"], "files": 1}}),
    )
    .await;
    msg(&mut s, json!({"Files": [file(&["a"], 1), file(&["b"], 1)]})).await;
    broke(&mut peer).await;
    assert_eq!(everything_in(&tmp), 0);
}

#[tokio::test]
async fn more_bytes_than_promised_are_refused() {
    let (tmp, store) = store();
    let (mut s, mut peer) = connect(&store).await;
    offer(&mut s, ID, json!([file(&["small"], 4)])).await;
    peer.until(|e| matches!(e, Event::Started { .. })).await;
    msg(&mut s, json!({"Begin": {"id": 0, "offset": 0}})).await;
    frame(&mut s, 1, &[7; 1000]).await;
    broke(&mut peer).await;
    assert_eq!(everything_in(&tmp), 0);
    // Drain so the pipe closes cleanly.
    let _ = s.read_to_end(&mut Vec::new()).await;
}

#[tokio::test]
async fn a_wrong_hash_never_becomes_a_file() {
    let (tmp, store) = store();
    let (mut s, mut peer) = connect(&store).await;
    offer(&mut s, ID, json!([file(&["a"], 4)])).await;
    msg(&mut s, json!({"Begin": {"id": 0, "offset": 0}})).await;
    frame(&mut s, 1, b"abcd").await;
    msg(&mut s, json!({"End": {"id": 0, "hash": vec![0u8; 32]}})).await;
    msg(&mut s, json!({"Finish": {"stopped": false}})).await;
    let summary = peer.finished().await;
    assert_eq!(summary.files_done, 0);
    assert_eq!(everything_in(&tmp), 0);
}
