use std::io;
use std::pin::Pin;
use std::task::{ready, Context, Poll};

use snow::TransportState;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::{DeviceId, Peer};

/// Largest Noise message, and the authentication tag inside it.
const MAX_MESSAGE: usize = 65_535;
const TAG: usize = 16;

/// An encrypted, authenticated connection to a paired device.
///
/// Call `flush` after writing: data may stay buffered until then. Call
/// `shutdown` when finished, so the other side sees a clean end. A connection
/// that just stops reads as `UnexpectedEof`, and altered, repeated or
/// reordered data reads as `InvalidData`. Neither is ever a normal end.
pub struct SecureStream<S> {
    socket: S,
    noise: TransportState,
    peer: Peer,
    /// The frame being received: two length bytes, then the message.
    incoming: Vec<u8>,
    received: usize,
    plain: Vec<u8>,
    plain_len: usize,
    plain_taken: usize,
    read_closed: bool,
    broken: bool,
    /// The frame being sent.
    outgoing: Vec<u8>,
    sent: usize,
    outgoing_len: usize,
    close_queued: bool,
}

impl<S> SecureStream<S> {
    pub(crate) fn new(socket: S, noise: TransportState, id: DeviceId) -> Self {
        Self {
            socket,
            noise,
            peer: Peer {
                id,
                name: String::new(),
                paired_at: 0,
            },
            incoming: vec![0; 2 + MAX_MESSAGE],
            received: 0,
            plain: vec![0; MAX_MESSAGE],
            plain_len: 0,
            plain_taken: 0,
            read_closed: false,
            broken: false,
            outgoing: vec![0; 2 + MAX_MESSAGE],
            sent: 0,
            outgoing_len: 0,
            close_queued: false,
        }
    }

    pub(crate) fn set_peer(&mut self, peer: Peer) {
        self.peer = peer;
    }

    /// The paired device at the other end.
    pub fn peer(&self) -> &Peer {
        &self.peer
    }

    pub fn get_ref(&self) -> &S {
        &self.socket
    }

    fn seal(&mut self, plain: &[u8]) -> io::Result<()> {
        let n = self
            .noise
            .write_message(plain, &mut self.outgoing[2..])
            .map_err(io::Error::other)?;
        self.outgoing[..2].copy_from_slice(&(n as u16).to_be_bytes());
        self.outgoing_len = 2 + n;
        self.sent = 0;
        Ok(())
    }
}

impl<S: AsyncWrite + Unpin> SecureStream<S> {
    fn poll_drain(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while self.sent < self.outgoing_len {
            let rest = &self.outgoing[self.sent..self.outgoing_len];
            let n = ready!(Pin::new(&mut self.socket).poll_write(cx, rest))?;
            if n == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
            self.sent += n;
        }
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for SecureStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            if this.broken {
                return Poll::Ready(Err(tampered()));
            }
            if this.plain_taken < this.plain_len {
                let n = buf.remaining().min(this.plain_len - this.plain_taken);
                buf.put_slice(&this.plain[this.plain_taken..this.plain_taken + n]);
                this.plain_taken += n;
                return Poll::Ready(Ok(()));
            }
            if this.read_closed || buf.remaining() == 0 {
                return Poll::Ready(Ok(()));
            }
            let need = if this.received < 2 {
                2
            } else {
                2 + usize::from(u16::from_be_bytes([this.incoming[0], this.incoming[1]]))
            };
            if this.received < need {
                let mut part = ReadBuf::new(&mut this.incoming[this.received..need]);
                ready!(Pin::new(&mut this.socket).poll_read(cx, &mut part))?;
                let n = part.filled().len();
                if n == 0 {
                    return Poll::Ready(Err(io::ErrorKind::UnexpectedEof.into()));
                }
                this.received += n;
                continue;
            }
            match this
                .noise
                .read_message(&this.incoming[2..need], &mut this.plain)
            {
                // An empty message is the authenticated goodbye.
                Ok(0) => this.read_closed = true,
                Ok(n) => {
                    this.plain_len = n;
                    this.plain_taken = 0;
                }
                Err(_) => this.broken = true,
            }
            this.received = 0;
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for SecureStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.close_queued {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        ready!(this.poll_drain(cx))?;
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let n = buf.len().min(MAX_MESSAGE - TAG);
        this.seal(&buf[..n])?;
        // The bytes are taken now; whatever does not fit goes out later.
        if let Poll::Ready(Err(e)) = this.poll_drain(cx) {
            return Poll::Ready(Err(e));
        }
        Poll::Ready(Ok(n))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_drain(cx))?;
        Pin::new(&mut this.socket).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_drain(cx))?;
        if !this.close_queued {
            this.seal(&[])?;
            this.close_queued = true;
            ready!(this.poll_drain(cx))?;
        }
        ready!(Pin::new(&mut this.socket).poll_flush(cx))?;
        Pin::new(&mut this.socket).poll_shutdown(cx)
    }
}

fn tampered() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "data was altered on the way; connection dropped",
    )
}
