use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use boxcar_pairing::*;
use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::net::{TcpListener, TcpStream};

/// A folder that is removed when the test ends.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("bx-pairing-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        Self(path)
    }

    fn store(&self, name: &str) -> Store {
        Store::open(self.0.join(name), name).unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type Ends<A, B> = (Result<SecureStream<A>, Error>, Result<Accepted<B>, Error>);

async fn pair_over<A, B>(
    (a, b): (A, B),
    phone: &Store,
    laptop: &Store,
    code: &str,
    window: Option<&PairingWindow>,
) -> Ends<A, B>
where
    A: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
    B: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
{
    tokio::join!(pair(a, phone, code), accept(b, laptop, window))
}

async fn connect_over(phone: &Store, laptop: &Store) -> Ends<DuplexStream, DuplexStream> {
    let (a, b) = duplex(4096);
    tokio::join!(connect(a, phone), accept(b, laptop, None))
}

async fn paired(dir: &Dir) -> (Store, Store) {
    let (phone, laptop) = (dir.store("phone"), dir.store("laptop"));
    let window = PairingWindow::new();
    let (a, b) = pair_over(duplex(4096), &phone, &laptop, window.code(), Some(&window)).await;
    a.unwrap();
    b.unwrap();
    (phone, laptop)
}

async fn tcp() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (a, b) = tokio::join!(
        TcpStream::connect(listener.local_addr().unwrap()),
        listener.accept()
    );
    (a.unwrap(), b.unwrap().0)
}

fn wrong(code: &str) -> String {
    let n: u32 = code.parse().unwrap();
    format!("{:06}", (n + 1) % 1_000_000)
}

#[tokio::test]
async fn pairs_over_tcp_then_reconnects_and_moves_data_both_ways() {
    let dir = Dir::new();
    let (phone, laptop) = (dir.store("phone"), dir.store("laptop"));
    let window = PairingWindow::new();
    let typed = format!("{} {}", &window.code()[..3], &window.code()[3..]);
    let (a, b) = pair_over(tcp().await, &phone, &laptop, &typed, Some(&window)).await;
    let (a, b) = (a.unwrap(), b.unwrap());
    assert!(b.newly_paired);
    assert_eq!(a.peer().id, laptop.id());
    assert_eq!(a.peer().name, "laptop");
    assert_eq!(b.stream.peer().id, phone.id());
    assert_eq!(b.stream.peer().name, "phone");
    assert!(!window.is_open());
    drop((a, b));

    // Both sides reload from disk, as after a restart.
    let (phone, laptop) = (dir.store("phone"), dir.store("laptop"));
    let (x, y) = tcp().await;
    let (a, b) = tokio::join!(connect(x, &phone), accept(y, &laptop, None));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert!(!b.newly_paired);

    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    async fn echo_side<S>(stream: S, data: &[u8])
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (mut read, mut write) = tokio::io::split(stream);
        let send = async {
            write.write_all(data).await.unwrap();
            write.shutdown().await.unwrap();
        };
        let mut got = Vec::new();
        let receive = async { read.read_to_end(&mut got).await.unwrap() };
        tokio::join!(send, receive);
        assert_eq!(got, data);
    }
    tokio::join!(echo_side(a, &data), echo_side(b.stream, &data));
}

#[tokio::test]
async fn wrong_code_pairs_nothing_and_attempts_run_out() {
    let dir = Dir::new();
    let (phone, laptop) = (dir.store("phone"), dir.store("laptop"));
    let window = PairingWindow::new();
    let guess = wrong(window.code());
    for left in (0..MAX_ATTEMPTS).rev() {
        let (a, b) = pair_over(duplex(4096), &phone, &laptop, &guess, Some(&window)).await;
        assert!(matches!(a, Err(Error::WrongCode)));
        assert!(matches!(b, Err(Error::WrongCode)));
        assert_eq!(window.attempts_left(), left);
    }
    // Even the right code is too late now.
    let (a, b) = pair_over(duplex(4096), &phone, &laptop, window.code(), Some(&window)).await;
    assert!(matches!(a, Err(Error::PairingUnavailable)));
    assert!(matches!(b, Err(Error::PairingUnavailable)));
    assert!(phone.peers().is_empty() && laptop.peers().is_empty());
}

#[tokio::test(start_paused = true)]
async fn hanging_up_after_the_first_reply_still_costs_an_attempt() {
    let dir = Dir::new();
    let laptop = dir.store("laptop");
    let window = PairingWindow::new();
    let (mut attacker, b) = duplex(4096);
    let attack = async {
        attacker.write_all(b"BXC1P").await.unwrap();
        attacker.write_u16(33).await.unwrap();
        // A well-formed but meaningless SPAKE2 message.
        let mut hello = [0u8; 33];
        hello[0] = b'A';
        hello[1] = 1;
        attacker.write_all(&hello).await.unwrap();
        drop(attacker);
    };
    let (_, result) = tokio::join!(attack, accept(b, &laptop, Some(&window)));
    assert!(result.is_err());
    assert_eq!(window.attempts_left(), MAX_ATTEMPTS - 1);
}

#[tokio::test(start_paused = true)]
async fn code_expires_and_can_be_cancelled_and_works_once() {
    let dir = Dir::new();
    let (phone, laptop) = (dir.store("phone"), dir.store("laptop"));

    let expired = PairingWindow::new();
    tokio::time::advance(CODE_LIFETIME + Duration::from_secs(1)).await;
    let cancelled = PairingWindow::new();
    cancelled.cancel();
    for window in [Some(&expired), Some(&cancelled), None] {
        let code = window.map_or("000000", |w| w.code());
        let (a, b) = pair_over(duplex(4096), &phone, &laptop, code, window).await;
        assert!(matches!(a, Err(Error::PairingUnavailable)));
        assert!(matches!(b, Err(Error::PairingUnavailable)));
    }
    assert!(laptop.peers().is_empty());

    let window = PairingWindow::new();
    let (a, _b) = pair_over(duplex(4096), &phone, &laptop, window.code(), Some(&window)).await;
    a.unwrap();
    let other = dir.store("other");
    let (a, _) = pair_over(duplex(4096), &other, &laptop, window.code(), Some(&window)).await;
    assert!(matches!(a, Err(Error::PairingUnavailable)));
    assert_eq!(laptop.peers().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn unpaired_and_unpaired_again_devices_are_refused() {
    let dir = Dir::new();
    let (phone, laptop) = paired(&dir).await;

    // A stranger who does not know the laptop.
    let stranger = dir.store("stranger");
    let (a, b) = connect_over(&stranger, &laptop).await;
    assert!(matches!(a, Err(Error::UnknownDevice)));
    assert!(b.is_err());

    // A stranger who does know it (paired elsewhere in the past) is refused by
    // the laptop itself.
    let window = PairingWindow::new();
    let (a, _b) = pair_over(
        duplex(4096),
        &stranger,
        &laptop,
        window.code(),
        Some(&window),
    )
    .await;
    a.unwrap();
    assert!(laptop.unpair(stranger.id()).unwrap());
    assert!(!laptop.unpair(stranger.id()).unwrap());
    let (a, b) = connect_over(&stranger, &laptop).await;
    assert!(matches!(a, Err(Error::Refused)));
    assert!(matches!(b, Err(Error::UnknownDevice)));

    // Unpairing is remembered, and does not touch other devices.
    let laptop = dir.store("laptop");
    let (a, _b) = connect_over(&phone, &laptop).await;
    a.unwrap();

    // Unpaired on the phone: it will not talk to the laptop either.
    phone.unpair(laptop.id()).unwrap();
    let (a, b) = connect_over(&phone, &laptop).await;
    assert!(matches!(a, Err(Error::UnknownDevice)));
    assert!(b.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_fake_laptop_with_another_code_gets_nothing() {
    let dir = Dir::new();
    let (phone, fake) = (dir.store("phone"), dir.store("fake"));
    let fake_window = PairingWindow::new();
    let typed = wrong(fake_window.code());
    let (a, _) = pair_over(duplex(4096), &phone, &fake, &typed, Some(&fake_window)).await;
    assert!(matches!(a, Err(Error::WrongCode)));
    assert!(phone.peers().is_empty() && fake.peers().is_empty());
}

#[derive(Clone, Copy)]
struct Flip {
    from_phone: bool,
    offset: usize,
}

/// Two ends joined through a middleman that records what passes and can change
/// one byte.
fn middleman(flip: Option<Flip>) -> (DuplexStream, DuplexStream, Arc<Mutex<[Vec<u8>; 2]>>) {
    let (phone, near_phone) = duplex(1 << 20);
    let (near_laptop, laptop) = duplex(1 << 20);
    let seen = Arc::new(Mutex::new([Vec::new(), Vec::new()]));
    let (phone_read, phone_write) = tokio::io::split(near_phone);
    let (laptop_read, laptop_write) = tokio::io::split(near_laptop);
    for (from_phone, mut read, mut write) in [
        (true, phone_read, laptop_write),
        (false, laptop_read, phone_write),
    ] {
        let seen = seen.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            let mut passed = 0;
            while let Ok(n @ 1..) = read.read(&mut buf).await {
                if let Some(flip) = flip.filter(|f| f.from_phone == from_phone) {
                    if (passed..passed + n).contains(&flip.offset) {
                        buf[flip.offset - passed] ^= 1;
                    }
                }
                passed += n;
                seen.lock().unwrap()[usize::from(!from_phone)].extend_from_slice(&buf[..n]);
                if write.write_all(&buf[..n]).await.is_err() {
                    break;
                }
            }
            let _ = write.shutdown().await;
        });
    }
    (phone, laptop, seen)
}

/// How many bytes each side sends during a handshake.
fn lengths(seen: &Mutex<[Vec<u8>; 2]>) -> [usize; 2] {
    let seen = seen.lock().unwrap();
    [seen[0].len(), seen[1].len()]
}

#[tokio::test(start_paused = true)]
async fn changing_any_byte_of_pairing_is_caught() {
    let dir = Dir::new();
    let (phone, laptop) = (dir.store("phone"), dir.store("laptop"));
    let window = PairingWindow::new();
    let (a, b, seen) = middleman(None);
    let (x, y) = pair_over((a, b), &phone, &laptop, window.code(), Some(&window)).await;
    x.unwrap();
    y.unwrap();
    let [from_phone, from_laptop] = lengths(&seen);
    phone.unpair(laptop.id()).unwrap();
    laptop.unpair(phone.id()).unwrap();

    for (side, len) in [(true, from_phone), (false, from_laptop)] {
        for offset in 0..len {
            let window = PairingWindow::new();
            let flip = Flip {
                from_phone: side,
                offset,
            };
            let (a, b, _) = middleman(Some(flip));
            let (x, _) = pair_over((a, b), &phone, &laptop, window.code(), Some(&window)).await;
            assert!(x.is_err(), "from_phone={side} offset={offset}");
            assert!(phone.peers().is_empty());
            // The laptop may have finished before the last reply was spoiled,
            // but only ever with the real phone's key.
            assert!(laptop.peers().iter().all(|p| p.id == phone.id()));
            laptop.unpair(phone.id()).unwrap();
        }
    }
}

#[tokio::test(start_paused = true)]
async fn changing_any_byte_of_reconnecting_is_caught() {
    let dir = Dir::new();
    let (phone, laptop) = paired(&dir).await;
    let (a, b, seen) = middleman(None);
    let (x, y) = tokio::join!(connect(a, &phone), accept(b, &laptop, None));
    x.unwrap();
    y.unwrap();
    let [from_phone, from_laptop] = lengths(&seen);
    for (side, len) in [(true, from_phone), (false, from_laptop)] {
        for offset in 0..len {
            let flip = Flip {
                from_phone: side,
                offset,
            };
            let (a, b, _) = middleman(Some(flip));
            let (x, _) = tokio::join!(connect(a, &phone), accept(b, &laptop, None));
            assert!(x.is_err(), "from_phone={side} offset={offset}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn altered_data_is_rejected_and_nothing_readable_is_on_the_wire() {
    let dir = Dir::new();
    let (phone, laptop) = paired(&dir).await;
    let secret = b"the holiday photographs".repeat(10);

    let (a, b, seen) = middleman(None);
    let (x, y) = tokio::join!(connect(a, &phone), accept(b, &laptop, None));
    let (mut x, mut y) = (x.unwrap(), y.unwrap().stream);
    let handshake = lengths(&seen)[0];
    x.write_all(&secret).await.unwrap();
    x.flush().await.unwrap();
    let mut got = vec![0; secret.len()];
    y.read_exact(&mut got).await.unwrap();
    assert_eq!(got, secret);
    let wire = seen.lock().unwrap()[0].clone();
    assert!(!wire.windows(8).any(|w| w == b"holiday "));

    // Alter one byte of the file data itself.
    let flip = Flip {
        from_phone: true,
        offset: handshake + 10,
    };
    let (a, b, _) = middleman(Some(flip));
    let (x, y) = tokio::join!(connect(a, &phone), accept(b, &laptop, None));
    let (mut x, mut y) = (x.unwrap(), y.unwrap().stream);
    x.write_all(&secret).await.unwrap();
    x.flush().await.unwrap();
    let error = y.read(&mut got).await.unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert!(y.read(&mut got).await.is_err(), "stays broken");
}

#[tokio::test(start_paused = true)]
async fn a_cut_connection_is_not_a_clean_end_and_a_replay_is_useless() {
    let dir = Dir::new();
    let (phone, laptop) = paired(&dir).await;

    let (a, b, seen) = middleman(None);
    let (x, y) = tokio::join!(connect(a, &phone), accept(b, &laptop, None));
    let (mut x, mut y) = (x.unwrap(), y.unwrap().stream);
    x.write_all(b"half a file").await.unwrap();
    x.flush().await.unwrap();
    drop(x);
    let mut got = Vec::new();
    let error = y.read_to_end(&mut got).await.unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
    assert_eq!(got, b"half a file");

    // Someone plays the phone's recorded bytes back to the laptop.
    let recorded = seen.lock().unwrap()[0].clone();
    let (mut attacker, b) = duplex(1 << 20);
    let replay = async {
        attacker.write_all(&recorded).await.unwrap();
        attacker
    };
    let (_attacker, result) = tokio::join!(replay, accept(b, &laptop, None));
    assert!(result.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_silent_caller_times_out() {
    let dir = Dir::new();
    let laptop = dir.store("laptop");
    let (_quiet, b) = duplex(64);
    assert!(matches!(
        accept(b, &laptop, None).await,
        Err(Error::Timeout)
    ));
}

#[test]
fn identity_persists_and_is_private() {
    let dir = Dir::new();
    let id = dir.store("phone").id();
    assert_eq!(dir.store("phone").id(), id);
    assert_eq!(id.to_string().parse::<DeviceId>().unwrap(), id);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(dir.0.join("phone")).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }
    std::fs::write(dir.0.join("phone"), b"garbage").unwrap();
    assert!(matches!(
        Store::open(dir.0.join("phone"), "phone"),
        Err(Error::Store(_))
    ));
}

#[test]
fn stream_suits_the_transfer_engine() {
    fn check<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static>() {}
    check::<SecureStream<TcpStream>>();
}
