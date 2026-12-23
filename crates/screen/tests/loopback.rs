//! A computer and a phone on 127.0.0.1, driven exactly as the app drives them.

use std::fs;
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use boxcar_engine::StdStore;
use boxcar_pairing::Store;
use boxcar_screen::{Chosen, Link, Platform, Screen, State, View};
use tokio::net::TcpStream;

fn device(dir: &Path, name: &str) -> Arc<Screen> {
    let store = Arc::new(StdStore::new(dir.join("received")));
    Screen::new(Platform {
        identity: Store::open(dir.join("identity.json"), name).unwrap(),
        source: store.clone(),
        sink: store,
        folder: "received".into(),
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
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out: {:?}", screen.view().problem);
}

fn make_file(path: &Path, size: u64) {
    let mut file = fs::File::create(path).unwrap();
    let mut block = vec![0u8; 1 << 20];
    let (mut left, mut x) = (size, 0x9E37_79B9_7F4A_7C15u64);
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

async fn join(phone: &Arc<Screen>, address: SocketAddr, code: &str) -> Result<(), String> {
    phone
        .connect(TcpStream::connect(address).await.unwrap(), code)
        .await
}

async fn send(from: &Arc<Screen>, to: &Arc<Screen>, src: &Path, received: &Path) {
    let name = src.file_name().unwrap().to_str().unwrap().to_owned();
    let size = fs::metadata(src).unwrap().len();
    from.send(vec![Chosen {
        key: src.to_owned(),
        name: name.clone(),
        size: Some(size),
    }])
    .unwrap();
    for screen in [from, to] {
        let view = until(screen, |v| {
            v.transfer
                .as_ref()
                .is_some_and(|t| t.name == name && t.state != State::Moving)
        })
        .await;
        let t = view.transfer.unwrap();
        assert_eq!(t.state, State::Done, "{:?} {:?}", t.message, view.problem);
        assert_eq!((t.done, t.checked), (size, 1));
        println!(
            "{name}: {} at {:.0} MB/s",
            if t.sending { "sent" } else { "received" },
            t.average.unwrap_or(0) as f64 / 1e6
        );
    }
    assert_eq!(hash(src), hash(&received.join(&name)));
}

async fn both_ways(size: u64) {
    let tmp = tempfile::tempdir().unwrap();
    let (laptop_dir, phone_dir) = (tmp.path().join("laptop"), tmp.path().join("phone"));
    let laptop = device(&laptop_dir, "Computer");
    let phone = device(&phone_dir, "Phone");
    let address = laptop.listen("127.0.0.1:0".parse().unwrap()).await.unwrap();

    let code = laptop.view().code.expect("a code is shown");
    let wrong = if code == "000000" { "111111" } else { "000000" };
    assert!(join(&phone, address, wrong)
        .await
        .unwrap_err()
        .contains("code"));
    assert!(join(&phone, address, "").await.is_err(), "not paired yet");
    join(&phone, address, &code).await.unwrap();
    until(&laptop, |v| v.link == Link::Connected).await;

    let big = tmp.path().join("big.bin");
    make_file(&big, size);
    send(&laptop, &phone, &big, &phone_dir.join("received")).await;
    fs::remove_file(phone_dir.join("received/big.bin")).unwrap();

    let back = tmp.path().join("back.bin");
    make_file(&back, 3 << 20);
    send(&phone, &laptop, &back, &laptop_dir.join("received")).await;

    // Paired devices connect again without a code.
    join(&phone, address, "").await.unwrap();
    until(&laptop, |v| v.link == Link::Connected).await;
    send(&laptop, &phone, &back, &phone_dir.join("received")).await;

    phone.disconnect().await;
    until(&laptop, |v| v.link == Link::Waiting).await;
    laptop.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_each_way_arrives_and_matches() {
    both_ways(5 << 20).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "writes 4 GB; run with --release"]
async fn a_2_gb_file_arrives_and_matches() {
    both_ways(2 << 30).await;
}
