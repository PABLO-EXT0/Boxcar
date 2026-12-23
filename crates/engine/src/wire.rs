//! Frames: a 4-byte big-endian length, a kind byte, then the body. Control
//! messages are JSON; file data is raw.

use std::io;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, OwnedSemaphorePermit};
use tokio::time::timeout;

use crate::job::FileInfo;
use crate::session::Refusal;

pub(crate) const VERSION: u32 = 1;
pub(crate) const CHUNK: usize = 128 * 1024;
const MAX_FRAME: usize = 4 << 20;
const KIND_MSG: u8 = 0;
const KIND_DATA: u8 = 1;

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Msg {
    Hello {
        version: u32,
        nonce: u64,
    },
    Ping,
    // Sender to receiver.
    Offer {
        transfer: String,
        lots: Vec<String>,
        files: u32,
    },
    Files(Vec<FileInfo>),
    /// Files of the offer that will not be sent.
    Skip(Vec<u32>),
    OfferEnd,
    Begin {
        id: u32,
        offset: u64,
    },
    End {
        id: u32,
        hash: [u8; 32],
    },
    Abort {
        id: u32,
        reason: String,
    },
    Remove(Vec<u32>),
    Paused(bool),
    Finish {
        stopped: bool,
    },
    // Receiver to sender. Each names its transfer so late ones can be ignored.
    Have {
        transfer: String,
        done: Vec<u32>,
        partial: Vec<(u32, u64)>,
    },
    Accept {
        transfer: String,
    },
    Refuse {
        transfer: String,
        why: Refusal,
    },
    Stored {
        transfer: String,
        id: u32,
    },
    Bad {
        transfer: String,
        id: u32,
        retry: bool,
        reason: String,
    },
    AskPause {
        transfer: String,
        paused: bool,
    },
    AskStop {
        transfer: String,
    },
    Finished {
        transfer: String,
    },
}

pub(crate) enum Out {
    Msg(Msg),
    /// The permit limits how much data waits to be written.
    Data(Vec<u8>, OwnedSemaphorePermit),
}

pub(crate) enum In {
    Msg(Msg),
    Data(Vec<u8>),
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

/// `read_exact` that gives up if the link stays silent for `idle`.
async fn fill<R: AsyncRead + Unpin>(r: &mut R, buf: &mut [u8], idle: Duration) -> io::Result<()> {
    let mut at = 0;
    while at < buf.len() {
        let n = timeout(idle, r.read(&mut buf[at..]))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "the link went quiet"))??;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the link closed",
            ));
        }
        at += n;
    }
    Ok(())
}

async fn read_frame<R: AsyncRead + Unpin>(r: &mut R, idle: Duration) -> io::Result<In> {
    let mut head = [0u8; 5];
    fill(r, &mut head, idle).await?;
    let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
    if len > MAX_FRAME {
        return Err(bad("oversized frame"));
    }
    let mut body = vec![0; len];
    fill(r, &mut body, idle).await?;
    match head[4] {
        KIND_MSG => serde_json::from_slice(&body)
            .map(In::Msg)
            .map_err(|_| bad("bad message")),
        KIND_DATA => Ok(In::Data(body)),
        _ => Err(bad("unknown frame kind")),
    }
}

/// Feeds `tx` until the stream fails; the last item is the error.
pub(crate) async fn reader<R: AsyncRead + Unpin>(
    mut r: R,
    tx: mpsc::Sender<io::Result<In>>,
    idle: Duration,
) {
    loop {
        let frame = read_frame(&mut r, idle).await;
        if matches!(frame, Ok(In::Msg(Msg::Ping))) {
            continue;
        }
        let failed = frame.is_err();
        if tx.send(frame).await.is_err() || failed {
            return;
        }
    }
}

async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, kind: u8, body: &[u8]) -> io::Result<()> {
    let mut head = [0u8; 5];
    head[..4].copy_from_slice(&(body.len() as u32).to_be_bytes());
    head[4] = kind;
    w.write_all(&head).await?;
    w.write_all(body).await
}

/// Writes queued frames, and a ping when there is nothing else to say.
pub(crate) async fn writer<W: AsyncWrite + Unpin>(
    mut w: W,
    mut rx: mpsc::UnboundedReceiver<Out>,
    ping: Duration,
) -> io::Result<()> {
    loop {
        let out = match timeout(ping, rx.recv()).await {
            Ok(Some(out)) => out,
            Ok(None) => return w.shutdown().await,
            Err(_) => Out::Msg(Msg::Ping),
        };
        match out {
            Out::Msg(m) => {
                let body = serde_json::to_vec(&m).map_err(io::Error::other)?;
                write_frame(&mut w, KIND_MSG, &body).await?;
            }
            Out::Data(d, _permit) => write_frame(&mut w, KIND_DATA, &d).await?,
        }
        if rx.is_empty() {
            w.flush().await?;
        }
    }
}
