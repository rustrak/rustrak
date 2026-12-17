//! The file a session replay's recording is kept in: segments appended as
//! they arrive, then compacted into one frame once the replay is over.

use futures_util::StreamExt;
use rustrak::services::replay::ReplayStore;
use uuid::Uuid;

/// A page's DOM snapshot: incompressible on its own (random), but repeated
/// across segments the way a full snapshot is on every page load.
fn snapshot(seed: u64) -> Vec<u8> {
    let mut x = seed;
    let body: String = (0..300_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            char::from(b"0123456789abcdef"[(x % 16) as usize])
        })
        .collect();
    format!(r#"[{{"type":2,"data":"{body}"}}]"#).into_bytes()
}

#[tokio::test]
async fn compacting_keeps_every_segment_in_less_space() {
    let dir = tempfile::tempdir().unwrap();
    let store = ReplayStore::new(dir.path());
    let replay = Uuid::new_v4();
    let page = snapshot(7);
    let segments = vec![page.clone(), b"[{\"type\":3}]".to_vec(), page.clone()];
    for (id, json) in segments.iter().enumerate() {
        assert!(
            store
                .append(1, replay, id as u16, json.clone(), None)
                .await
                .unwrap()
        );
    }
    let before = store.size(1, replay).await.unwrap();

    store.compact(1, replay).await.unwrap();

    assert_eq!(store.segments(1, replay).await.unwrap(), segments);
    let after = store.size(1, replay).await.unwrap();
    assert!(
        after * 10 < before * 6,
        "{after} bytes after, {before} before"
    );
}

#[tokio::test]
async fn a_segment_after_compaction_is_kept_and_a_resent_one_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let store = ReplayStore::new(dir.path());
    let replay = Uuid::new_v4();
    store
        .append(1, replay, 0, b"[0]".to_vec(), None)
        .await
        .unwrap();
    store.compact(1, replay).await.unwrap();

    assert!(
        !store
            .append(1, replay, 0, b"[0]".to_vec(), None)
            .await
            .unwrap()
    );
    assert!(
        store
            .append(1, replay, 1, b"[1]".to_vec(), None)
            .await
            .unwrap()
    );
    store.compact(1, replay).await.unwrap();

    assert_eq!(
        store.segments(1, replay).await.unwrap(),
        vec![b"[0]".to_vec(), b"[1]".to_vec()]
    );
}

/// A crash in the middle of an append leaves part of a record at the end of
/// the file: readers ignore it and the next append writes over it.
#[tokio::test]
async fn a_torn_append_is_ignored_and_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let store = ReplayStore::new(dir.path());
    let replay = Uuid::new_v4();
    store
        .append(1, replay, 0, b"[0]".to_vec(), None)
        .await
        .unwrap();
    let file = dir.path().join("1").join(replay.simple().to_string());
    let mut torn = std::fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap();
    std::io::Write::write_all(&mut torn, &[0, 1, 0, 200]).unwrap();

    assert_eq!(
        store.segments(1, replay).await.unwrap(),
        vec![b"[0]".to_vec()]
    );
    store
        .append(1, replay, 1, b"[1]".to_vec(), None)
        .await
        .unwrap();
    assert_eq!(
        store.segments(1, replay).await.unwrap(),
        vec![b"[0]".to_vec(), b"[1]".to_vec()]
    );
}

async fn played(store: &ReplayStore, replay: Uuid) -> String {
    let mut chunks = std::pin::pin!(store.recording(1, replay).await.unwrap());
    let mut json = Vec::new();
    while let Some(chunk) = chunks.next().await {
        json.extend(chunk.unwrap());
    }
    String::from_utf8(json).unwrap()
}

/// A segment the SDK had to retry arrives after the ones that followed it:
/// the recording plays in order all the same, compacted or not, and with
/// more of them after the compaction.
#[tokio::test]
async fn segments_that_arrive_out_of_order_play_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let store = ReplayStore::new(dir.path());
    let replay = Uuid::new_v4();
    let add = async |id: u16| {
        let json = format!("[{id}]").into_bytes();
        assert!(store.append(1, replay, id, json, None).await.unwrap());
    };
    for id in [0, 4, 2, 5] {
        add(id).await;
    }
    assert_eq!(played(&store, replay).await, "[[0],[2],[4],[5]]");

    store.compact(1, replay).await.unwrap();
    assert_eq!(played(&store, replay).await, "[[0],[2],[4],[5]]");

    for id in [6, 1, 3] {
        add(id).await;
    }
    let whole = "[[0],[1],[2],[3],[4],[5],[6]]";
    assert_eq!(played(&store, replay).await, whole);
    store.compact(1, replay).await.unwrap();
    assert_eq!(played(&store, replay).await, whole);
}

/// A browser that stops reading holds its connection, not one of the few
/// threads the events arriving are written with.
#[test]
fn a_stalled_player_holds_no_thread() {
    let one_thread = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    one_thread.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let store = ReplayStore::new(dir.path());
        let replay = Uuid::new_v4();
        for id in 0..10 {
            let json = format!("[{id}]").into_bytes();
            store.append(1, replay, id, json, None).await.unwrap();
        }

        let mut stalled = std::pin::pin!(store.recording(1, replay).await.unwrap());
        assert!(stalled.next().await.unwrap().is_ok());
        let wait = std::time::Duration::from_secs(5);
        tokio::time::timeout(wait, store.append(1, replay, 10, b"[10]".to_vec(), None))
            .await
            .expect("no thread left to write with")
            .unwrap();

        // It ends as it was when it began.
        assert_eq!(stalled.count().await, 10);
    });
}
