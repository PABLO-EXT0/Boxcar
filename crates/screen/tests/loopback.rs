//! A computer and a phone on 127.0.0.1, driven exactly as the app drives them.

use std::fs;
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use boxcar_engine::StdStore;
use boxcar_pairing::Store;
use boxcar_screen::{Chosen, DeviceKind, Link, Platform, Run, Screen, Side, View};
use tokio::net::TcpStream;

fn device(dir: &Path, me: Side) -> Arc<Screen> {
    let store = Arc::new(StdStore::new(dir.join("received")));
    let name = if me == Side::Pc { "Computer" } else { "Phone" };
    fs::create_dir_all(dir).unwrap();
    Screen::new(Platform {
        me,
        kind: if me == Side::Pc {
            boxcar_screen::DeviceKind::Computer
        } else {
            boxcar_screen::DeviceKind::Phone
        },
        identity: Store::open(dir.join("identity.json"), name).unwrap(),
        source: store.clone(),
        sink: store,
        folder: "received".into(),
        settings: Some(dir.join("settings.json")),
        history: Some(dir.join("history.json")),
        keep: Arc::new(|key, up| key.ancestors().nth(up)?.to_str().map(str::to_owned)),
        awake: Box::new(|_| {}),
        redial: None,
        note: Arc::new(|| None),
    })
}

async fn until(screen: &Screen, what: impl Fn(&View) -> bool) -> View {
    for _ in 0..12_000 {
        let view = screen.view();
        if what(&view) {
            return view;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let view = screen.view();
    panic!(
        "timed out: {:?} {:?} {:?}",
        view.run, view.link, view.problem
    );
}

fn make_file(path: &Path, size: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = fs::File::create(path).unwrap();
    let mut block = vec![0u8; 1 << 20];
    let (mut left, mut x) = (size, 0x9E37_79B9_7F4A_7C15u64 ^ size);
    while left > 0 {
        for word in block.chunks_exact_mut(8) {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            word.copy_from_slice(&x.to_le_bytes());
        }
        let n = left.min(block.len() as u64) as usize;
        file.write_all(&block[..n]).unwrap();
        left -= n as u64;
    }
}

fn hash(path: &Path) -> blake3::Hash {
    let mut file = fs::File::open(path).unwrap();
    let (mut hasher, mut block) = (blake3::Hasher::new(), vec![0u8; 1 << 20]);
    loop {
        match file.read(&mut block).unwrap() {
            0 => return hasher.finalize(),
            n => hasher.update(&block[..n]),
        };
    }
}

fn chosen(root: &Path, relative: &str) -> Chosen {
    let key = root.join(relative);
    let mut dirs: Vec<String> = relative.split('/').map(str::to_owned).collect();
    let name = dirs.pop().unwrap();
    Chosen {
        size: Some(fs::metadata(&key).unwrap().len()),
        key,
        name,
        dirs,
        mtime: None,
    }
}

async fn join(phone: &Arc<Screen>, address: SocketAddr, code: &str) -> Result<(), String> {
    phone
        .connect(TcpStream::connect(address).await.unwrap(), code)
        .await
}

struct Pair {
    tmp: tempfile::TempDir,
    laptop: Arc<Screen>,
    phone: Arc<Screen>,
    address: SocketAddr,
}

async fn pair() -> Pair {
    let tmp = tempfile::tempdir().unwrap();
    let laptop = device(&tmp.path().join("laptop"), Side::Pc);
    let phone = device(&tmp.path().join("phone"), Side::Phone);
    let address = laptop.listen("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let code = laptop.view().pairing.expect("a code is shown").code;
    let wrong = if code == "000000" { "111111" } else { "000000" };
    assert!(join(&phone, address, wrong)
        .await
        .unwrap_err()
        .contains("code"));
    assert!(join(&phone, address, "").await.is_err(), "not paired yet");
    join(&phone, address, &code).await.unwrap();
    until(&laptop, |v| v.link == Link::On).await;
    Pair {
        tmp,
        laptop,
        phone,
        address,
    }
}

/// Sends `files` (below `root`) and checks they arrived whole.
async fn send(from: &Arc<Screen>, to: &Arc<Screen>, root: &Path, files: &[&str], into: &Path) {
    from.add(files.iter().map(|f| chosen(root, f)).collect())
        .unwrap();
    from.start().unwrap();
    for screen in [from, to] {
        let view = until(screen, |v| v.run == Run::Done).await;
        let outcome = view.outcome.unwrap();
        assert_eq!(
            outcome.title,
            format!("All {} arrived", files.len()),
            "{:?}",
            view.problem
        );
        assert!(view
            .lots
            .iter()
            .flat_map(|l| &l.pieces)
            .all(|p| p.state == "here"));
    }
    for file in files {
        assert_eq!(hash(&root.join(file)), hash(&into.join(file)), "{file}");
    }
}

const TRIP: [&str; 4] = [
    "photos/a.jpg",
    "photos/day 2/b.jpg",
    "music/c.mp3",
    "loose.txt",
];

#[tokio::test(flavor = "multi_thread")]
async fn folders_go_both_ways() {
    let p = pair().await;
    let root = p.tmp.path().join("source");
    for (n, file) in TRIP.iter().enumerate() {
        make_file(&root.join(file), (n as u64 + 1) << 20);
    }
    let into = p.tmp.path().join("phone/received");
    send(&p.laptop, &p.phone, &root, &TRIP, &into).await;
    let view = p.phone.view();
    assert_eq!((view.from, view.me), (Side::Pc, Side::Phone));
    let names: Vec<_> = view.lots.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["photos", "music", "loose.txt"]);
    assert_eq!(view.arrived[0].from, Side::Pc);
    assert_eq!(view.arrived[0].lots.len(), 3);

    let back = p.tmp.path().join("laptop/received");
    send(&p.phone, &p.laptop, &root, &TRIP, &back).await;
    assert_eq!(p.laptop.view().arrived.len(), 2);
    p.laptop.clear();
    assert_eq!(p.laptop.view().run, Run::Idle);

    // Paired devices connect again without a code.
    join(&p.phone, p.address, "").await.unwrap();
    until(&p.laptop, |v| v.link == Link::On).await;
    p.phone.disconnect().await;
    until(&p.laptop, |v| v.link == Link::Off).await;
    p.laptop.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_big_folder_is_bundled_and_arrives() {
    let p = pair().await;
    let root = p.tmp.path().join("source");
    let files: Vec<String> = (0..400).map(|n| format!("many/{n:03}.pdf")).collect();
    for file in &files {
        make_file(&root.join(file), 100);
    }
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    let into = p.tmp.path().join("phone/received");
    send(&p.laptop, &p.phone, &root, &files, &into).await;
    let lot = &p.phone.view().lots[0];
    assert_eq!(lot.pieces.len(), 80);
    assert_eq!(lot.pieces.iter().map(|p| p.files).sum::<usize>(), 400);
}

/// Waits to be asked, so that controls can be used before anything moves.
#[tokio::test(flavor = "multi_thread")]
async fn asking_pausing_reordering_and_taking_off() {
    let p = pair().await;
    p.phone.set_ask(true);
    let root = p.tmp.path().join("source");
    for file in ["one/a", "two/b", "three/c"] {
        make_file(&root.join(file), 4 << 20);
    }
    p.laptop
        .add(vec![
            chosen(&root, "one/a"),
            chosen(&root, "two/b"),
            chosen(&root, "three/c"),
        ])
        .unwrap();
    p.laptop.start().unwrap();
    let view = until(&p.phone, |v| v.offer.is_some()).await;
    assert_eq!(view.offer.unwrap().files, 3);
    assert!(p.laptop.add(vec![chosen(&root, "one/a")]).is_err());

    p.laptop.pause().unwrap();
    let lots = p.laptop.view().lots;
    p.laptop.first(&lots[2].id);
    p.laptop.remove(&[lots[1].pieces[0].id.clone()]);
    let names: Vec<String> = p
        .laptop
        .view()
        .lots
        .iter()
        .map(|l| l.name.clone())
        .collect();
    assert_eq!(names, ["three", "one"]);
    p.phone.answer(true);
    until(&p.phone, |v| v.run != Run::Idle).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(p.laptop.view().run, Run::Pause, "stays paused");
    assert!(!p.tmp.path().join("phone/received/one/a").exists());

    p.laptop.start().unwrap();
    for screen in [&p.laptop, &p.phone] {
        let view = until(screen, |v| v.run == Run::Done).await;
        assert_eq!(view.outcome.unwrap().title, "All 2 arrived");
    }
    let into = p.tmp.path().join("phone/received");
    assert!(into.join("one/a").exists() && into.join("three/c").exists());
    assert!(!into.join("two/b").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn saying_no_puts_the_load_back_and_stop_ends_a_trip() {
    let p = pair().await;
    p.phone.set_ask(true);
    let root = p.tmp.path().join("source");
    make_file(&root.join("one/a"), 1 << 20);
    p.laptop.add(vec![chosen(&root, "one/a")]).unwrap();
    p.laptop.start().unwrap();
    until(&p.phone, |v| v.offer.is_some()).await;
    p.phone.answer(false);
    let view = until(&p.laptop, |v| v.run == Run::Idle).await;
    assert_eq!(view.lots.len(), 1);
    assert!(view.problem.unwrap().contains("said no"));

    // The receiving side stops before anything moved.
    p.laptop.start().unwrap();
    until(&p.phone, |v| v.offer.is_some()).await;
    p.laptop.stop();
    let view = until(&p.laptop, |v| v.run == Run::Idle).await;
    assert!(view.problem.unwrap().contains("Stopped"));
    until(&p.phone, |v| v.offer.is_none()).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "writes 4 GB; run with --release"]
async fn a_2_gb_file_arrives_and_matches() {
    let p = pair().await;
    let root = p.tmp.path().join("source");
    make_file(&root.join("big.bin"), 2 << 30);
    let into = p.tmp.path().join("phone/received");
    send(&p.laptop, &p.phone, &root, &["big.bin"], &into).await;
    println!("{}", p.laptop.view().outcome.unwrap().detail);
}

/// Roles are chosen at run time: the same two screens swap host and joiner, and
/// each knows what the other is.
#[tokio::test(flavor = "multi_thread")]
async fn roles_swap_and_two_phones_are_told_apart() {
    let tmp = tempfile::tempdir().unwrap();
    // Two phones; the first hosts, then the second does.
    let a = device(&tmp.path().join("a"), Side::Phone);
    let b = device(&tmp.path().join("b"), Side::Phone);
    let before = a.view();
    assert_eq!((before.names.phone, before.names.pc), ("Phone", "Laptop"));
    for (host, joiner) in [(&a, &b), (&b, &a)] {
        let address = host.listen("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let code = host.view().pairing.expect("a code is shown").code;
        join(joiner, address, &code).await.unwrap();
        until(host, |v| v.link == Link::On).await;
        let (h, j) = (host.view(), joiner.view());
        assert_eq!((h.me, j.me), (Side::Pc, Side::Phone));
        assert_eq!((h.names.pc, h.names.phone), ("This phone", "Other phone"));
        assert_eq!((j.names.phone, j.names.pc), ("This phone", "Other phone"));
        assert_eq!(
            (h.devices.pc, h.devices.phone),
            (DeviceKind::Phone, DeviceKind::Phone)
        );
        host.disconnect().await;
        joiner.disconnect().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn both_shelves_list_what_arrived_and_keep_it() {
    let p = pair().await;
    let root = p.tmp.path().join("outbox");
    make_file(&root.join("Trip/a.jpg"), 3000);
    make_file(&root.join("Trip/deep/b.jpg"), 5000);
    make_file(&root.join("note.txt"), 10);
    let into = p.tmp.path().join("phone/received");
    let files = ["Trip/a.jpg", "Trip/deep/b.jpg", "note.txt"];
    send(&p.laptop, &p.phone, &root, &files, &into).await;

    let got = p.phone.shelf();
    let mut rows: Vec<_> = got
        .iter()
        .map(|e| (e.name.as_str(), e.folder, e.files, e.bytes, e.sent))
        .collect();
    rows.sort();
    assert_eq!(
        rows,
        [
            ("Trip", true, 2, 8000, false),
            ("note.txt", false, 1, 10, false)
        ]
    );
    for entry in &got {
        assert!(into.join(entry.at.as_deref().unwrap()).exists());
    }
    // The sender finds where its own are a moment later.
    for _ in 0..500 {
        if p.laptop.shelf().iter().all(|e| e.at.is_some()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let sent = p.laptop.shelf();
    assert_eq!(sent.len(), 2);
    for entry in &sent {
        assert!(entry.sent);
        assert_eq!(
            Path::new(entry.at.as_deref().unwrap()),
            root.join(&entry.name)
        );
    }

    // Removing leaves the file, and a new start reads the list back.
    let note = got.iter().find(|e| !e.folder).unwrap();
    p.phone.shelf_remove(note.id);
    assert!(into.join("note.txt").exists());
    let again = device(&p.tmp.path().join("phone"), Side::Phone);
    assert_eq!(again.shelf().len(), 1);
    assert_eq!(again.shelf()[0].name, "Trip");
}
