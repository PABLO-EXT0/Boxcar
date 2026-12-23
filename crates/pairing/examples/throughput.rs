//! How fast a file moves over the real encrypted connection and engine, on this
//! computer alone (no radio). It shows what the processor allows.
//!
//! `cargo run -p boxcar-pairing --example throughput [--release] -- [MiB]`

use std::sync::Arc;
use std::time::Instant;

use boxcar_engine::{Config, Event, Job, NewFile, Session, StdStore};
use boxcar_pairing::{accept, pair, PairingWindow, Store};
use tokio::net::{TcpListener, TcpStream};

type Error = Box<dyn std::error::Error>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mib: u64 = std::env::args().nth(1).map_or(Ok(256), |a| a.parse())?;
    let dir = std::env::temp_dir().join(format!("boxcar-throughput-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let file = dir.join("file");
    let block: Vec<u8> = (0..1 << 20).map(|i: u32| (i % 251) as u8).collect();
    let mut out = std::fs::File::create(&file)?;
    for _ in 0..mib {
        std::io::Write::write_all(&mut out, &block)?;
    }
    drop(out);

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let (near, far) = tokio::join!(
        TcpStream::connect(listener.local_addr()?),
        listener.accept()
    );
    let (near, far) = (near?, far?.0);
    near.set_nodelay(true)?;
    far.set_nodelay(true)?;
    let phone = Store::open(dir.join("phone.json"), "phone")?;
    let laptop = Store::open(dir.join("laptop.json"), "laptop")?;
    let window = PairingWindow::new();
    let (near, far) = tokio::join!(
        pair(near, &phone, window.code()),
        accept(far, &laptop, Some(&window))
    );

    let sender = Arc::new(StdStore::new(dir.join("sent")));
    let receiver = Arc::new(StdStore::new(dir.join("received")));
    let (send, mut send_events) = Session::start(near?, sender.clone(), sender, Config::default());
    let (_receive, mut events) =
        Session::start(far?.stream, receiver.clone(), receiver, Config::default());
    tokio::spawn(async move { while send_events.recv().await.is_some() {} });

    let job = Job::new(
        vec!["Files".into()],
        vec![NewFile {
            lot: 0,
            path: vec!["file".into()],
            size: mib << 20,
            mtime: None,
            key: file,
        }],
    )?;
    let start = Instant::now();
    send.send(job);
    loop {
        match events.recv().await {
            Some(Event::Finished { summary, .. }) if summary.files_done == 1 => break,
            Some(Event::Finished { .. } | Event::Disconnected(_)) | None => {
                return Err("the file did not arrive".into());
            }
            Some(_) => {}
        }
    }
    let seconds = start.elapsed().as_secs_f64();
    println!(
        "{mib} MiB in {seconds:.2} s: {:.0} MB/s",
        (mib << 20) as f64 / seconds / 1e6
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
