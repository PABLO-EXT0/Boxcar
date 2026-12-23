use std::future::Future;
use std::time::Duration;

use snow::{Builder, HandshakeState};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::{DeviceId, Error, PairingWindow, Peer, SecureStream, Store};

/// How long a whole pairing or connection handshake may take.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Pairing: keys are unknown, and the key from SPAKE2 authenticates them.
const PAIR_PATTERN: &str = "Noise_XXpsk0_25519_ChaChaPoly_BLAKE2s";
/// Later connections: each side checks the other's key against its list.
pub(crate) const CONNECT_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";

const PAIR: &[u8; 5] = b"BXC1P";
const CONNECT: &[u8; 5] = b"BXC1C";

const OK: u8 = 0;
const UNAVAILABLE: u8 = 1;
const WRONG_CODE: u8 = 2;
const REFUSED: u8 = 3;

const MAX_HANDSHAKE_FRAME: usize = 1024;

/// What [`accept`] got.
pub struct Accepted<S> {
    pub stream: SecureStream<S>,
    /// True if the device paired just now, with the code on screen.
    pub newly_paired: bool,
}

/// Phone side, first time: pair using the code shown on the laptop, over a
/// socket already connected to it. Returns the connection, ready to use.
pub async fn pair<S>(socket: S, store: &Store, code: &str) -> Result<SecureStream<S>, Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    within_timeout(pair_inner(socket, store, code)).await
}

/// Phone side, afterwards: connect to a paired laptop over a socket already
/// connected to it. [`SecureStream::peer`] says which laptop answered.
pub async fn connect<S>(socket: S, store: &Store) -> Result<SecureStream<S>, Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    within_timeout(connect_inner(socket, store)).await
}

/// Laptop side: handle one incoming socket. Pass the [`PairingWindow`] while a
/// code is on screen, and `None` otherwise.
pub async fn accept<S>(
    socket: S,
    store: &Store,
    window: Option<&PairingWindow>,
) -> Result<Accepted<S>, Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    within_timeout(async move {
        let mut socket = socket;
        let mut preamble = [0u8; 5];
        socket.read_exact(&mut preamble).await?;
        match &preamble {
            PAIR => accept_pairing(socket, store, window).await,
            CONNECT => accept_connection(socket, store).await,
            _ => Err(Error::Protocol("not a Boxcar connection")),
        }
    })
    .await
}

async fn within_timeout<T>(work: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    tokio::time::timeout(HANDSHAKE_TIMEOUT, work)
        .await
        .unwrap_or(Err(Error::Timeout))
}

pub(crate) fn noise_builder<'a>(pattern: &str) -> Result<Builder<'a>, Error> {
    Ok(Builder::new(pattern.parse()?))
}

fn identities() -> (Identity, Identity) {
    (
        Identity::new(b"boxcar-phone"),
        Identity::new(b"boxcar-laptop"),
    )
}

fn pair_noise(store: &Store, key: &[u8], initiator: bool) -> Result<HandshakeState, Error> {
    let key: [u8; 32] = key
        .try_into()
        .map_err(|_| Error::Protocol("bad pairing key"))?;
    let private = store.private_key();
    let builder = noise_builder(PAIR_PATTERN)?
        .prologue(PAIR)?
        .local_private_key(&private)?
        .psk(0, &key)?;
    Ok(if initiator {
        builder.build_initiator()?
    } else {
        builder.build_responder()?
    })
}

fn connect_noise(store: &Store, initiator: bool) -> Result<HandshakeState, Error> {
    let private = store.private_key();
    let builder = noise_builder(CONNECT_PATTERN)?
        .prologue(CONNECT)?
        .local_private_key(&private)?;
    Ok(if initiator {
        builder.build_initiator()?
    } else {
        builder.build_responder()?
    })
}

async fn pair_inner<S>(mut socket: S, store: &Store, code: &str) -> Result<SecureStream<S>, Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    // People type "123 456" or "123-456".
    let code: String = code.chars().filter(char::is_ascii_digit).collect();
    let (phone, laptop) = identities();
    let (spake, hello) =
        Spake2::<Ed25519Group>::start_a(&Password::new(code.as_bytes()), &phone, &laptop);

    socket.write_all(PAIR).await?;
    write_frame(&mut socket, &hello).await?;
    let reply = read_reply(&mut socket).await?;
    let key = spake.finish(&reply).map_err(|_| Error::WrongCode)?;

    let mut noise = pair_noise(store, &key, true)?;
    send_noise(&mut socket, &mut noise, &[]).await?;
    let reply = read_reply(&mut socket).await?;
    let mut buf = [0u8; MAX_HANDSHAKE_FRAME];
    let n = noise
        .read_message(&reply, &mut buf)
        .map_err(|_| Error::WrongCode)?;
    let name = String::from_utf8_lossy(&buf[..n]).into_owned();
    let id = remote_id(&noise)?;
    send_noise(&mut socket, &mut noise, store.name().as_bytes()).await?;

    let mut stream = SecureStream::new(socket, noise.into_transport_mode()?, id);
    match stream.read_u8().await? {
        OK => {}
        _ => return Err(Error::PairingUnavailable),
    }
    stream.set_peer(store.add_peer(id, &name)?);
    Ok(stream)
}

async fn accept_pairing<S>(
    mut socket: S,
    store: &Store,
    window: Option<&PairingWindow>,
) -> Result<Accepted<S>, Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let hello = read_frame(&mut socket).await?;
    let Some(window) = window.filter(|w| w.start_attempt()) else {
        write_frame(&mut socket, &[UNAVAILABLE]).await?;
        return Err(Error::PairingUnavailable);
    };
    let (phone, laptop) = identities();
    let (spake, reply) =
        Spake2::<Ed25519Group>::start_b(&Password::new(window.code().as_bytes()), &phone, &laptop);
    let key = spake
        .finish(&hello)
        .map_err(|_| Error::Protocol("bad pairing message"))?;
    write_frame(&mut socket, &[&[OK], reply.as_slice()].concat()).await?;

    let mut noise = pair_noise(store, &key, false)?;
    let mut buf = [0u8; MAX_HANDSHAKE_FRAME];
    let first = read_frame(&mut socket).await?;
    if noise.read_message(&first, &mut buf).is_err() {
        write_frame(&mut socket, &[WRONG_CODE]).await?;
        return Err(Error::WrongCode);
    }
    let mut message = [0u8; MAX_HANDSHAKE_FRAME];
    let n = noise.write_message(store.name().as_bytes(), &mut message)?;
    write_frame(&mut socket, &[&[OK], &message[..n]].concat()).await?;

    let third = read_frame(&mut socket).await?;
    let n = noise
        .read_message(&third, &mut buf)
        .map_err(|_| Error::WrongCode)?;
    let name = String::from_utf8_lossy(&buf[..n]).into_owned();
    let id = remote_id(&noise)?;
    let mut stream = SecureStream::new(socket, noise.into_transport_mode()?, id);

    // The code may have expired, been cancelled or been used while we talked.
    if !window.finish() {
        send_status(&mut stream, UNAVAILABLE).await?;
        return Err(Error::PairingUnavailable);
    }
    stream.set_peer(store.add_peer(id, &name)?);
    send_status(&mut stream, OK).await?;
    Ok(Accepted {
        stream,
        newly_paired: true,
    })
}

async fn connect_inner<S>(mut socket: S, store: &Store) -> Result<SecureStream<S>, Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let mut noise = connect_noise(store, true)?;
    socket.write_all(CONNECT).await?;
    send_noise(&mut socket, &mut noise, &[]).await?;
    let mut buf = [0u8; MAX_HANDSHAKE_FRAME];
    noise.read_message(&read_frame(&mut socket).await?, &mut buf)?;
    // Check who answered before telling them who we are.
    let peer = known_peer(store, &noise)?;
    send_noise(&mut socket, &mut noise, &[]).await?;

    let mut stream = SecureStream::new(socket, noise.into_transport_mode()?, peer.id);
    stream.set_peer(peer);
    match stream.read_u8().await? {
        OK => Ok(stream),
        _ => Err(Error::Refused),
    }
}

async fn accept_connection<S>(mut socket: S, store: &Store) -> Result<Accepted<S>, Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let mut noise = connect_noise(store, false)?;
    let mut buf = [0u8; MAX_HANDSHAKE_FRAME];
    noise.read_message(&read_frame(&mut socket).await?, &mut buf)?;
    send_noise(&mut socket, &mut noise, &[]).await?;
    noise.read_message(&read_frame(&mut socket).await?, &mut buf)?;

    let id = remote_id(&noise)?;
    let peer = store.peer(id);
    let mut stream = SecureStream::new(socket, noise.into_transport_mode()?, id);
    let Some(peer) = peer else {
        send_status(&mut stream, REFUSED).await?;
        return Err(Error::UnknownDevice);
    };
    stream.set_peer(peer);
    send_status(&mut stream, OK).await?;
    Ok(Accepted {
        stream,
        newly_paired: false,
    })
}

fn remote_id(noise: &HandshakeState) -> Result<DeviceId, Error> {
    noise
        .get_remote_static()
        .and_then(|key| key.try_into().ok())
        .map(DeviceId)
        .ok_or(Error::Protocol("no identity key received"))
}

fn known_peer(store: &Store, noise: &HandshakeState) -> Result<Peer, Error> {
    store.peer(remote_id(noise)?).ok_or(Error::UnknownDevice)
}

async fn send_status<S>(stream: &mut SecureStream<S>, status: u8) -> Result<(), Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    stream.write_u8(status).await?;
    stream.flush().await?;
    Ok(())
}

async fn send_noise<S: AsyncWrite + Unpin>(
    socket: &mut S,
    noise: &mut HandshakeState,
    payload: &[u8],
) -> Result<(), Error> {
    let mut message = [0u8; MAX_HANDSHAKE_FRAME];
    let n = noise.write_message(payload, &mut message)?;
    write_frame(socket, &message[..n]).await
}

async fn write_frame<S: AsyncWrite + Unpin>(socket: &mut S, body: &[u8]) -> Result<(), Error> {
    let mut frame = Vec::with_capacity(body.len() + 2);
    frame.extend_from_slice(&(body.len() as u16).to_be_bytes());
    frame.extend_from_slice(body);
    socket.write_all(&frame).await?;
    socket.flush().await?;
    Ok(())
}

async fn read_frame<S: AsyncRead + Unpin>(socket: &mut S) -> Result<Vec<u8>, Error> {
    let len = usize::from(socket.read_u16().await?);
    if len > MAX_HANDSHAKE_FRAME {
        return Err(Error::Protocol("handshake message too long"));
    }
    let mut body = vec![0; len];
    socket.read_exact(&mut body).await?;
    Ok(body)
}

/// A frame from the laptop that starts with a status byte.
async fn read_reply<S: AsyncRead + Unpin>(socket: &mut S) -> Result<Vec<u8>, Error> {
    let mut body = read_frame(socket).await?;
    match body.first() {
        Some(&OK) => Ok(body.split_off(1)),
        Some(&UNAVAILABLE) => Err(Error::PairingUnavailable),
        Some(&WRONG_CODE) => Err(Error::WrongCode),
        _ => Err(Error::Protocol("unknown reply")),
    }
}
