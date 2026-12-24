//! The link is cut under a running transfer. The phone must get it back and
//! finish the file without anyone touching anything.

use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use boxcar_engine::StdStore;
use boxcar_pairing::Store;
use boxcar_screen::{Chosen, Link, Platform, Power, Redial, Run, Screen, Side, View};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const SIZE: usize = 8 << 20;
const CUT_AFTER: usize = 3 << 20;

/// Stands between the two. The first connection is cut after `CUT_AFTER` bytes.
struct Cable {
    address: SocketAddr,
    /// No new connection gets through.
    down: AtomicBool,
    /// Bytes carried, per connection.
    carried: Mutex<Vec<Arc<AtomicUsize>>>,
}

impl Cable {
    async fn new(to: SocketAddr) -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cable = Arc::new(Self {
            address: listener.local_addr().unwrap(),
            down: AtomicBool::new(false),
            carried: Mutex::default(),
        });
        let inside = cable.clone();
        tokio::spawn(async move {
            while let Ok((near, _)) = listener.accept().await {
                if inside.down.load(Ordering::SeqCst) {
                    continue;
                }
                let far = TcpStream::connect(to).await.unwrap();
                let count = Arc::new(AtomicUsize::new(0));
                let limit = {
                    let mut all = inside.carried.lock().unwrap();
                    all.push(count.clone());
                    if all.len() == 1 {
                        CUT_AFTER
                    } else {
                        usize::MAX
                    }
                };
                tokio::spawn(carry(near, far, count, limit));
            }
        });
        cable
    }

    fn connections(&self) -> usize {
        self.carried.lock().unwrap().len()
    }
}

/// Copies both ways until one side ends or `limit` bytes have gone over.
async fn carry(near: TcpStream, far: TcpStream, count: Arc<AtomicUsize>, limit: usize) {
    let (mut near_read, mut near_write) = near.into_split();
    let (mut far_read, mut far_write) = far.into_split();
    let one = async {
        let mut buf = vec![0; 64 * 1024];
        while let Ok(n @ 1..) = near_read.read(&mut buf).await {
            if count.fetch_add(n, Ordering::SeqCst) + n > limit
                || far_write.write_all(&buf[..n]).await.is_err()
            {
                break;
            }
        }
    };
    let other = async {
        let mut buf = vec![0; 64 * 1024];
        while let Ok(n @ 1..) = far_read.read(&mut buf).await {
            if count.fetch_add(n, Ordering::SeqCst) + n > limit
                || near_write.write_all(&buf[..n]).await.is_err()
            {
                break;
            }
        }
    };
    tokio::select! { () = one => {}, () = other => {} }
}

type Powers = Arc<Mutex<Vec<Power>>>;

fn device(dir: &Path, name: &str, redial: Option<Redial>) -> (Arc<Screen>, Powers) {
    let store = Arc::new(StdStore::new(dir.join("received")));
    let powers: Powers = Arc::default();
    let log = powers.clone();
    let platform = Platform {
        me: if redial.is_some() {
            Side::Phone
        } else {
            Side::Pc
        },
        kind: if redial.is_some() {
            boxcar_screen::DeviceKind::Phone
        } else {
            boxcar_screen::DeviceKind::Computer
        },
        settings: None,
        history: Some(dir.join("history.json")),
        keep: Arc::new(|key, up| key.ancestors().nth(up)?.to_str().map(str::to_owned)),
        identity: Store::open(dir.join("identity.json"), name).unwrap(),
        source: store.clone(),
        sink: store,
        folder: "received".into(),
        awake: Box::new(move |p| log.lock().unwrap().push(p)),
        redial,
        note: Arc::new(|| Some("The screen was off".into())),
    };
    let screen = Screen::with_retries(platform, vec![Duration::from_millis(100); 4]);
    (screen, powers)
}

/// A computer and a paired phone, with the cable between them.
struct Pair {
    tmp: tempfile::TempDir,
    laptop: Arc<Screen>,
    phone: Arc<Screen>,
    powers: Powers,
    cable: Arc<Cable>,
}

async fn pair() -> Pair {
    let tmp = tempfile::tempdir().unwrap();
    let (laptop, _) = device(&tmp.path().join("laptop"), "Computer", None);
    let address = laptop.listen("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let cable = Cable::new(address).await;
    let to = cable.address;
    let redial: Redial = Box::new(move || {
        Box::pin(async move { TcpStream::connect(to).await.map_err(|e| e.to_string()) })
    });
    let (phone, powers) = device(&tmp.path().join("phone"), "Phone", Some(redial));
    let code = laptop.view().pairing.unwrap().code;
    phone
        .connect(TcpStream::connect(to).await.unwrap(), &code)
        .await
        .unwrap();
    until(&laptop, |v| v.link == Link::On).await;
    Pair {
        tmp,
        laptop,
        phone,
        powers,
        cable,
    }
}

async fn until(screen: &Screen, what: impl Fn(&View) -> bool) -> View {
    for _ in 0..3_000 {
        let view = screen.view();
        if what(&view) {
            return view;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out: {:?}", screen.view().problem);
}

/// Sends a file from one side to the other over a cable that gets cut.
async fn survives_a_cut(from_phone: bool) {
    let p = pair().await;
    let data: Vec<u8> = (0..SIZE).map(|i| (i * 7 + i / 4096) as u8).collect();
    let src = p.tmp.path().join("big.bin");
    fs::write(&src, &data).unwrap();
    let (from, to, into) = if from_phone {
        (&p.phone, &p.laptop, "laptop/received")
    } else {
        (&p.laptop, &p.phone, "phone/received")
    };
    from.add(vec![Chosen {
        key: src,
        name: "big.bin".into(),
        dirs: Vec::new(),
        size: Some(SIZE as u64),
        mtime: None,
    }])
    .unwrap();
    from.start().unwrap();
    for screen in [from, to] {
        until(screen, |v| v.run == Run::Done).await;
    }
    assert_eq!(
        fs::read(p.tmp.path().join(into).join("big.bin")).unwrap(),
        data
    );

    assert_eq!(p.cable.connections(), 2, "cut once, then reconnected");
    let again = p.cable.carried.lock().unwrap()[1].load(Ordering::SeqCst);
    assert!(again < SIZE, "started over: {again} bytes the second time");
    // The train on screen is the same one after the drop, on both sides.
    assert_eq!(p.phone.view().lots[0].id, p.laptop.view().lots[0].id);
    let view = p.phone.view();
    assert_eq!(view.link, Link::On);
    let why = view.last_drop.unwrap();
    assert!(why.ends_with(". The screen was off"), "{why}");
    let powers = p.powers.lock().unwrap().clone();
    assert!(!powers.contains(&Power::Off), "{powers:?}");
    assert_eq!(powers.last(), Some(&Power::Linked), "{powers:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_from_the_computer_carries_on_by_itself() {
    survives_a_cut(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_from_the_phone_carries_on_by_itself() {
    survives_a_cut(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn it_gives_up_after_a_few_tries() {
    let p = pair().await;
    p.cable.down.store(true, Ordering::SeqCst);
    p.laptop.disconnect().await;
    let view = until(&p.phone, |v| v.link == Link::Lost && !v.reconnecting).await;
    assert!(view.problem.unwrap().contains("Could not reconnect"));
    assert_eq!(p.powers.lock().unwrap().last(), Some(&Power::Off));
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_stops_the_tries() {
    let p = pair().await;
    p.cable.down.store(true, Ordering::SeqCst);
    p.laptop.disconnect().await;
    until(&p.phone, |v| v.reconnecting).await;
    p.phone.disconnect().await;
    // Longer than all the tries: nothing may come back to life.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let view = p.phone.view();
    assert_eq!((view.link, view.problem), (Link::Off, None));
    assert_eq!(p.powers.lock().unwrap().last(), Some(&Power::Off));
}

/// Stopping while the link is down ends the trip here, and on the other device
/// once the link is back.
#[tokio::test(flavor = "multi_thread")]
async fn stopping_with_no_link_reaches_the_other_side() {
    let p = pair().await;
    let src = p.tmp.path().join("big.bin");
    fs::write(&src, vec![7u8; SIZE]).unwrap();
    p.cable.down.store(true, Ordering::SeqCst);
    p.laptop
        .add(vec![Chosen {
            key: src,
            name: "big.bin".into(),
            dirs: Vec::new(),
            size: Some(SIZE as u64),
            mtime: None,
        }])
        .unwrap();
    p.laptop.start().unwrap();
    // The cable cuts the first connection part way.
    let view = until(&p.laptop, |v| v.link == Link::Lost).await;
    assert_eq!(view.run, Run::Go);
    until(&p.phone, |v| v.link == Link::Lost).await;
    p.laptop.stop();
    assert_eq!(p.laptop.view().run, Run::Idle);
    p.cable.down.store(false, Ordering::SeqCst);
    let view = until(&p.phone, |v| v.link == Link::On && v.run == Run::Idle).await;
    assert!(view.lots.is_empty());
    assert!(!p.tmp.path().join("phone/received/big.bin").exists());
}
