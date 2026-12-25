mod common;

use std::sync::Arc;
use std::time::Duration;

use boxcar_engine::*;
use common::*;

struct Dirs {
    _tmp: tempfile::TempDir,
    src: std::path::PathBuf,
    dst: std::path::PathBuf,
    a: Arc<StdStore>,
    b: Arc<StdStore>,
}

fn dirs() -> Dirs {
    let tmp = tempfile::tempdir().unwrap();
    let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&dst).unwrap();
    let a = Arc::new(StdStore::new(tmp.path().join("a-received")));
    let b = Arc::new(StdStore::new(&dst));
    Dirs {
        _tmp: tmp,
        src,
        dst,
        a,
        b,
    }
}

/// Folder "Trip" with `n` files of `size` bytes in a few subfolders.
fn folder(d: &Dirs, name: &str, n: usize, size: impl Fn(usize) -> usize) -> std::path::PathBuf {
    for i in 0..n {
        write(
            &d.src,
            &format!("{name}/d{}/f{i:05}.dat", i % 7),
            &content(i as u64, size(i)),
        );
    }
    d.src.join(name)
}

#[tokio::test(flavor = "multi_thread")]
async fn five_thousand_small_files_and_folders() {
    let d = dirs();
    let path = folder(&d, "Trip", 5000, |i| i % 900);
    let job = Job::from_paths(&[path]).unwrap();
    let run = send_through(&d.a, &d.b, &job, |_| Fault::None, config()).await;
    assert_eq!(run.connections, 1);
    assert_eq!(run.summary.files_done, 5000);
    assert_eq!(tree(&d.dst), tree(&d.src));
    assert_eq!(parts(&d.dst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn five_thousand_small_files_through_drops() {
    let d = dirs();
    let path = folder(&d, "Trip", 5000, |i| 200 + i % 700);
    let job = Job::from_paths(&[path]).unwrap();
    // The file list alone is most of a megabyte, so allow more than that.
    let run = send_through(&d.a, &d.b, &job, |_| Fault::Cut(1_600_000), config()).await;
    assert!(run.connections > 2, "{}", run.connections);
    assert_eq!(run.summary.files_done, 5000);
    // No file lost, none written twice.
    assert_eq!(tree(&d.dst), tree(&d.src));
    assert_eq!(parts(&d.dst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn drops_resume_from_the_same_place() {
    let d = dirs();
    let path = folder(&d, "Clips", 5, |i| 900_000 + i);
    let job = Job::from_paths(&[path]).unwrap();
    let run = send_through(&d.a, &d.b, &job, |_| Fault::Cut(400_000), config()).await;
    assert!(run.connections > 8);
    assert!(run.resumed_part_way > 4, "{}", run.resumed_part_way);
    assert_eq!(tree(&d.dst), tree(&d.src));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_drop_from_the_receiving_end_is_survived_too() {
    let d = dirs();
    let path = folder(&d, "Clips", 40, |_| 30_000);
    let job = Job::from_paths(&[path]).unwrap();
    let mut tries = 0;
    while !job.is_finished() {
        tries += 1;
        assert!(tries < 100);
        // The receiver only sends short answers, so cut after a few of them.
        let (x, y) = links(Fault::None, Fault::Cut(1_500));
        let mut send = start(x, d.a.clone(), config());
        let recv = start(y, d.b.clone(), config());
        send.handle.send(job.clone());
        send.until(is_end).await;
        recv.handle.close().await;
        send.handle.close().await;
    }
    assert!(tries > 1);
    assert_eq!(tree(&d.dst), tree(&d.src));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_link_is_declared_lost() {
    let d = dirs();
    let path = folder(&d, "Clips", 3, |_| 500_000);
    let job = Job::from_paths(&[path]).unwrap();
    let mut cfg = config();
    cfg.idle = Duration::from_secs(1);
    let fault = |n| {
        if n == 1 {
            Fault::Stall(700_000)
        } else {
            Fault::None
        }
    };
    let run = send_through(&d.a, &d.b, &job, fault, cfg).await;
    assert_eq!(run.connections, 2);
    assert_eq!(tree(&d.dst), tree(&d.src));
}

#[tokio::test(flavor = "multi_thread")]
async fn damage_on_the_way_or_on_disk_is_caught_and_sent_again() {
    let d = dirs();
    let path = folder(&d, "Clips", 1, |_| 800_000);
    let job = Job::from_paths(std::slice::from_ref(&path)).unwrap();
    let run = send_through(&d.a, &d.b, &job, |_| Fault::Flip(300_000), config()).await;
    assert_eq!((run.summary.files_done, run.summary.files_failed), (1, 0));
    assert_eq!(tree(&d.dst), tree(&d.src));

    // A half-received file that rotted between two connections.
    let job = Job::from_paths(&[path]).unwrap();
    let dst = d.dst.clone();
    let fault = move |n| {
        if n == 2 {
            let part = std::fs::read_dir(dst.join(".boxcar"))
                .unwrap()
                .map(|e| e.unwrap().path())
                .find(|p| p.extension().is_some_and(|x| x == "part"))
                .unwrap();
            let mut bytes = std::fs::read(&part).unwrap();
            bytes[10] ^= 0xff;
            std::fs::write(part, bytes).unwrap();
        }
        if n == 1 {
            Fault::Cut(500_000)
        } else {
            Fault::None
        }
    };
    let run = send_through(&d.a, &d.b, &job, fault, config()).await;
    assert_eq!(run.summary.files_done, 1);
    let got = tree(&d.dst);
    assert_eq!(got["Clips/d0/f00000 (1).dat"], content(0, 800_000));
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_ever_overwritten() {
    let d = dirs();
    write(&d.src, "Trip/a.jpg", b"new a");
    write(&d.src, "Trip/sub/b.txt", b"new b");
    write(&d.src, "loose.txt", b"new loose");
    write(&d.dst, "Trip/a.jpg", b"old a");
    write(&d.dst, "Trip/sub", b"a file where a folder is wanted");
    write(&d.dst, "loose.txt", b"old loose");
    let paths = [d.src.join("Trip"), d.src.join("loose.txt")];
    let job = Job::from_paths(&paths).unwrap();
    send_through(&d.a, &d.b, &job, |_| Fault::None, config()).await;
    // And again, as a new transfer.
    let job = Job::from_paths(&paths).unwrap();
    send_through(&d.a, &d.b, &job, |_| Fault::None, config()).await;
    let got = tree(&d.dst);
    for (name, data) in [
        ("Trip/a.jpg", &b"old a"[..]),
        ("Trip/a (1).jpg", b"new a"),
        ("Trip/a (2).jpg", b"new a"),
        ("Trip/sub", b"a file where a folder is wanted"),
        ("Trip/sub (1)/b.txt", b"new b"),
        ("Trip/sub (1)/b (1).txt", b"new b"),
        ("loose.txt", b"old loose"),
        ("loose (1).txt", b"new loose"),
        ("loose (2).txt", b"new loose"),
    ] {
        assert_eq!(got.get(name).map(Vec::as_slice), Some(data), "{name}");
    }
    assert_eq!(got.len(), 9);
}

#[tokio::test(flavor = "multi_thread")]
async fn either_side_can_send_on_one_connection() {
    let d = dirs();
    let back = tempfile::tempdir().unwrap();
    write(back.path(), "Camera/p.jpg", b"from the phone");
    write(&d.src, "Notes/n.pdf", b"from the laptop");
    let (mut laptop, mut phone) = pair(&d.a, &d.b, Fault::None, config());
    laptop
        .handle
        .send(Job::from_paths(&[d.src.join("Notes")]).unwrap());
    assert_eq!(laptop.finished().await.files_done, 1);
    phone.finished().await;
    phone
        .handle
        .send(Job::from_paths(&[back.path().join("Camera")]).unwrap());
    assert_eq!(phone.finished().await.files_done, 1);
    laptop.finished().await;
    assert_eq!(tree(&d.dst)["Notes/n.pdf"], b"from the laptop");
    let received = d.src.parent().unwrap().join("a-received");
    assert_eq!(tree(&received)["Camera/p.jpg"], b"from the phone");
}

#[tokio::test(flavor = "multi_thread")]
async fn both_offering_at_once_lets_one_through() {
    let d = dirs();
    write(&d.src, "one.txt", b"1");
    write(&d.src, "two.txt", b"2");
    let (mut x, mut y) = pair(&d.a, &d.b, Fault::None, config());
    let first = Job::from_paths(&[d.src.join("one.txt")]).unwrap();
    let second = Job::from_paths(&[d.src.join("two.txt")]).unwrap();
    x.handle.send(first.clone());
    y.handle.send(second.clone());
    let (a, b) = tokio::join!(x.until(is_end), y.until(is_end));
    let busy = |seen: &[Event]| {
        matches!(
            seen.last(),
            Some(Event::Refused {
                why: Refusal::Busy,
                ..
            })
        )
    };
    assert!(busy(&a) != busy(&b), "{a:?}\n{b:?}");
    if busy(&a) {
        x.finished().await;
        assert!(second.is_finished() && !first.is_finished());
    } else {
        y.finished().await;
        assert!(first.is_finished() && !second.is_finished());
    }
}

const MB: u64 = 1_000_000;

fn virtual_pair(size: u64) -> (Arc<Virtual>, Arc<Virtual>) {
    let v = || {
        Arc::new(Virtual {
            size,
            ..Virtual::default()
        })
    };
    (v(), v())
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_holds_and_resume_carries_on() {
    // Large enough that the pause arrives long before the end.
    let (a, b) = virtual_pair(30 * MB);
    let job = virtual_job(&["One"], &[(0, 30 * MB), (0, 30 * MB)]);
    let (mut send, mut recv) = pair(&a, &b, Fault::None, config());
    send.handle.send(job.clone());
    send.until(|e| matches!(e, Event::FileStarted { .. })).await;
    // Paused by the receiving side; the sender holds the state.
    recv.until(|e| matches!(e, Event::FileStarted { .. })).await;
    recv.handle.pause();
    send.until(|e| matches!(e, Event::Paused(true))).await;
    recv.until(|e| matches!(e, Event::Paused(true))).await;
    assert!(job.is_paused());
    tokio::time::sleep(Duration::from_millis(300)).await;
    let held: u64 = b.parts.lock().unwrap().values().sum();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(held, b.parts.lock().unwrap().values().sum::<u64>());
    while let Ok(e) = recv.events.try_recv() {
        assert!(!matches!(e, Event::Finished { .. }));
    }
    let still = recv.until(|e| matches!(e, Event::Progress(_))).await;
    assert!(matches!(still.last(), Some(Event::Progress(p)) if p.bytes_per_sec == 0));
    send.handle.resume();
    assert_eq!(send.finished().await.files_done, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_reports_a_measured_speed() {
    let (a, b) = virtual_pair(40 * MB);
    let job = virtual_job(&["One"], &[(0, 40 * MB)]);
    let (mut send, mut recv) = pair(&a, &b, Fault::None, config());
    send.handle.send(job);
    let seen = send.until(is_end).await;
    let got = recv.until(is_end).await;
    for events in [seen, got] {
        let progress: Vec<&Progress> = events
            .iter()
            .filter_map(|e| {
                if let Event::Progress(p) = e {
                    Some(p)
                } else {
                    None
                }
            })
            .collect();
        assert!(progress.iter().any(|p| p.bytes_per_sec > 0));
        assert!(progress
            .iter()
            .all(|p| p.bytes_total == 40 * MB && p.bytes_done <= 40 * MB));
        assert!(progress
            .windows(2)
            .all(|w| w[0].bytes_done <= w[1].bytes_done));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_keeps_what_arrived_and_deletes_the_rest() {
    let d = dirs();
    write(&d.src, "T/1.bin", &content(1, 100));
    write(&d.src, "T/2.bin", &content(2, 20_000_000));
    write(&d.src, "T/3.bin", &content(3, 100));
    for by_receiver in [false, true] {
        let dst = d.dst.join(by_receiver.to_string());
        let gate = Gate::default();
        let sink = Arc::new(Gated {
            inner: StdStore::new(&dst),
            file: 1,
            gate: gate.clone(),
        });
        let job = Job::from_paths(&[d.src.join("T")]).unwrap();
        let (mut send, mut recv) = pair(&d.a, &sink, Fault::None, config());
        send.handle.send(job.clone());
        recv.until(|e| matches!(e, Event::FileStarted { id: 1, .. }))
            .await;
        if by_receiver {
            recv.handle.stop();
        } else {
            job.stop();
        }
        // The big file cannot have finished: nothing of it was written yet.
        gate.open();
        let summary = send.finished().await;
        assert!(summary.stopped);
        assert_eq!(summary.files_done, 1);
        assert!(recv.finished().await.stopped);
        assert_eq!(tree(&dst).keys().collect::<Vec<_>>(), ["T/1.bin"]);
        assert_eq!(parts(&dst), 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_while_disconnected_cleans_up_on_reconnect() {
    let d = dirs();
    write(&d.src, "T/big.bin", &content(1, 2_000_000));
    let job = Job::from_paths(&[d.src.join("T")]).unwrap();
    let (mut send, mut recv) = pair(&d.a, &d.b, Fault::Cut(800_000), config());
    send.handle.send(job.clone());
    send.until(is_end).await;
    recv.until(is_end).await;
    recv.handle.close().await;
    assert_eq!(parts(&d.dst), 1);
    job.stop();
    let run = send_through(&d.a, &d.b, &job, |_| Fault::None, config()).await;
    assert!(run.summary.stopped);
    assert_eq!(parts(&d.dst), 0);
    assert!(tree(&d.dst).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn remove_a_folder_and_send_another_first() {
    let (a, b) = virtual_pair(MB);
    let job = virtual_job(
        &["A", "B", "C"],
        &[(0, MB), (0, MB), (1, MB), (1, MB), (2, MB)],
    );
    let (mut send, mut recv) = pair(&a, &b, Fault::None, config());
    // Held, so the changes cannot race the transfer.
    job.pause();
    send.handle.send(job.clone());
    send.until(|e| matches!(e, Event::Paused(true))).await;
    job.send_first(2);
    job.remove_lot(1);
    job.resume();
    let summary = send.finished().await;
    assert_eq!((summary.files_done, summary.files_removed), (3, 2));
    assert_eq!(recv.finished().await, summary);
    let order: Vec<String> = b
        .stored
        .lock()
        .unwrap()
        .iter()
        .map(|(_, p)| p.join("/"))
        .collect();
    assert_eq!(order, ["C/4.bin", "A/0.bin", "A/1.bin"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_the_file_in_flight_moves_on() {
    let (a, b) = virtual_pair(30 * MB);
    let job = virtual_job(&["A"], &[(0, 30 * MB), (0, 30 * MB)]);
    let (mut send, _recv) = pair(&a, &b, Fault::None, config());
    send.handle.send(job.clone());
    send.until(|e| matches!(e, Event::FileStarted { id: 0, .. }))
        .await;
    job.remove(&[0]);
    let summary = send.finished().await;
    assert_eq!((summary.files_done, summary.files_removed), (1, 1));
    assert!(b.parts.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn free_space_is_checked_before_anything_moves() {
    let a = Arc::new(Virtual {
        size: MB,
        ..Virtual::default()
    });
    let b = Arc::new(Virtual {
        size: MB,
        free: Some(2 * MB),
        ..Virtual::default()
    });
    let job = virtual_job(&["A", "B"], &[(0, MB), (0, MB), (1, MB)]);
    let (mut send, mut recv) = pair(&a, &b, Fault::None, config());
    send.handle.send(job.clone());
    let why = Refusal::NoSpace {
        needed: 3 * MB,
        free: 2 * MB,
    };
    for peer in [&mut send, &mut recv] {
        let seen = peer.until(is_end).await;
        assert!(matches!(seen.last(), Some(Event::Refused { why: w, .. }) if *w == why));
        assert!(!seen.iter().any(|e| matches!(e, Event::Started { .. })));
    }
    assert!(b.parts.lock().unwrap().is_empty());
    // Take a folder off and it fits, on the same connection.
    job.remove_lot(1);
    send.handle.send(job);
    assert_eq!(send.finished().await.files_done, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_first_can_decline_or_accept() {
    let (a, b) = virtual_pair(MB);
    let mut ask = config();
    ask.ask = true;
    let (mut send, mut recv) = pair(&a, &b, Fault::None, ask);
    send.handle.send(virtual_job(&["A"], &[(0, MB)]));
    recv.until(|e| matches!(e, Event::Offer { .. })).await;
    recv.handle.decline();
    let seen = send.until(is_end).await;
    assert!(matches!(
        seen.last(),
        Some(Event::Refused {
            why: Refusal::Declined,
            ..
        })
    ));
    send.handle.send(virtual_job(&["A"], &[(0, MB)]));
    recv.until(|e| matches!(e, Event::Offer { .. })).await;
    recv.handle.accept();
    assert_eq!(send.finished().await.files_done, 1);
    // Stopping while the other side is still deciding does not hang.
    recv.finished().await;
    let job = virtual_job(&["A"], &[(0, MB)]);
    send.handle.send(job.clone());
    recv.until(|e| matches!(e, Event::Offer { .. })).await;
    job.stop();
    assert!(send.finished().await.stopped);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_changed_or_vanished_fails_alone() {
    let d = dirs();
    for name in ["a", "b", "c"] {
        write(&d.src, &format!("T/{name}"), name.as_bytes());
    }
    let job = Job::from_paths(&[d.src.join("T")]).unwrap();
    write(&d.src, "T/a", b"longer than before");
    std::fs::remove_file(d.src.join("T/b")).unwrap();
    let run = send_through(&d.a, &d.b, &job, |_| Fault::None, config()).await;
    assert_eq!((run.summary.files_done, run.summary.files_failed), (1, 2));
    assert_eq!(tree(&d.dst).keys().collect::<Vec<_>>(), ["T/c"]);
    assert_eq!(job.status(0), Some(FileStatus::Failed));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_job_carries_on_after_a_restart() {
    let d = dirs();
    let path = folder(&d, "Clips", 6, |_| 300_000);
    let job = Job::from_paths(&[path]).unwrap();
    let (mut send, recv) = pair(&d.a, &d.b, Fault::Cut(1_000_000), config());
    send.handle.send(job.clone());
    send.until(is_end).await;
    recv.handle.close().await;
    let saved = serde_json::to_vec(&job.snapshot()).unwrap();
    let job = Job::restore(serde_json::from_slice(&saved).unwrap()).unwrap();
    let run = send_through(&d.a, &d.b, &job, |_| Fault::None, config()).await;
    assert_eq!(run.summary.files_done, 6);
    assert_eq!(tree(&d.dst), tree(&d.src));
}

/// 20 GB without 20 GB of disk: the bytes follow a rule, and the far side
/// checks each one against it. Run with `--release -- --ignored`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "slow: moves 20 GB in memory"]
async fn twenty_gigabytes_through_forced_drops() {
    const SIZE: u64 = 20 << 30;
    let (a, b) = virtual_pair(SIZE);
    let job = virtual_job(&["Huge"], &[(0, SIZE)]);
    let started = std::time::Instant::now();
    let run = send_through(&a, &b, &job, |_| Fault::Cut(3 << 30), config()).await;
    println!(
        "20 GB: {} connections, {} resumes, {:.0} s",
        run.connections,
        run.resumed_part_way,
        started.elapsed().as_secs_f64()
    );
    assert_eq!(run.connections, 7);
    assert_eq!(run.resumed_part_way, 6);
    assert_eq!(run.summary.bytes_done, SIZE);
    assert_eq!(
        b.stored.lock().unwrap().as_slice(),
        [(SIZE, job.manifest().files[0].path.clone())]
    );
}

/// A store that is slow, or fails, at putting file 0 in its place.
struct Commits {
    inner: StdStore,
    gate: Gate,
    fail: Option<std::io::ErrorKind>,
}

impl Source for Commits {
    fn open(&self, key: &std::path::Path) -> std::io::Result<Box<dyn SourceFile>> {
        self.inner.open(key)
    }
}

impl Sink for Commits {
    fn free_space(&self) -> std::io::Result<Option<u64>> {
        self.inner.free_space()
    }
    fn part_len(&self, id: &PartId) -> std::io::Result<u64> {
        self.inner.part_len(id)
    }
    fn open_part(&self, id: &PartId) -> std::io::Result<Box<dyn PartFile>> {
        self.inner.open_part(id)
    }
    fn commit(&self, id: &PartId, path: &[String], mtime: Option<u64>) -> std::io::Result<String> {
        if id.file == 0 {
            self.gate.wait();
            if let Some(kind) = self.fail {
                return Err(kind.into());
            }
        }
        self.inner.commit(id, path, mtime)
    }
    fn discard(&self, id: &PartId) -> std::io::Result<()> {
        self.inner.discard(id)
    }
    fn journal_read(&self, t: &str) -> std::io::Result<Vec<u8>> {
        self.inner.journal_read(t)
    }
    fn journal_append(&self, t: &str, bytes: &[u8]) -> std::io::Result<()> {
        self.inner.journal_append(t, bytes)
    }
}

fn three(d: &Dirs) -> Job {
    for i in 0..3 {
        write(&d.src, &format!("T/{i}.bin"), &content(i, 300_000));
    }
    Job::from_paths(&[d.src.join("T")]).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_file_arrives_while_one_is_still_being_stored() {
    let d = dirs();
    let job = three(&d);
    let gate = Gate::default();
    let sink = Arc::new(Commits {
        inner: StdStore::new(&d.dst),
        gate: gate.clone(),
        fail: None,
    });
    let (mut send, mut recv) = pair(&d.a, &sink, Fault::None, config());
    send.handle.send(job);
    // File 0 cannot be stored yet, so this only happens if nothing waits for it.
    recv.until(|e| matches!(e, Event::FileStarted { id: 1, .. }))
        .await;
    gate.open();
    assert_eq!(send.finished().await.files_done, 3);
    assert_eq!(recv.finished().await.files_done, 3);
    assert_eq!(tree(&d.dst), tree(&d.src));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_cannot_be_stored_fails_alone_or_stops_a_full_disk() {
    use std::io::ErrorKind;
    for kind in [ErrorKind::PermissionDenied, ErrorKind::StorageFull] {
        let d = dirs();
        let job = three(&d);
        let gate = Gate::default();
        let sink = Arc::new(Commits {
            inner: StdStore::new(&d.dst),
            gate: gate.clone(),
            fail: Some(kind),
        });
        let (mut send, mut recv) = pair(&d.a, &sink, Fault::None, config());
        send.handle.send(job);
        recv.until(|e| matches!(e, Event::FileStarted { id: 1, .. }))
            .await;
        gate.open();
        if kind == ErrorKind::StorageFull {
            let seen = send.until(is_end).await;
            assert!(matches!(
                seen.last(),
                Some(Event::Refused {
                    why: Refusal::NoSpace { .. },
                    ..
                })
            ));
        } else {
            let summary = send.finished().await;
            assert_eq!((summary.files_done, summary.files_failed), (2, 1));
            assert_eq!(recv.finished().await.files_failed, 1);
            assert_eq!(parts(&d.dst), 0);
        }
    }
}
