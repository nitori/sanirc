//! Executor-agnostic async driver for a [`sanirc_client::Connection`].
//!
//! Owns the socket, TLS and timers; the protocol logic stays in the sans-IO core.
//! Uses `async-io`/`async-net` (which run their own reactor), so the future returned
//! by [`run`] can be polled by any executor: `smol::block_on`, GPUI's background
//! executor, …

mod tls;

pub use tls::ClientCert;

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use async_io::Timer;
use async_net::TcpStream;
use futures_lite::future;
use futures_lite::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use futures_rustls::TlsConnector;
use futures_rustls::pki_types::ServerName;
use sanirc_client::{ClientCommand, Connection, ConnectionConfig, Event, Security};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const READ_BUF: usize = 16 * 1024;
/// How long [`pump`] keeps reading after the application hung up.
pub const LINGER: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsMode {
    /// Plain TCP.
    Off,
    /// TLS, validated against the platform trust store.
    Verified,
    /// TLS without certificate validation. For testing only.
    Insecure,
}

impl TlsMode {
    /// What the protocol core needs to know about the transport.
    pub fn security(self) -> Security {
        match self {
            TlsMode::Off => Security::Plaintext,
            TlsMode::Verified => Security::Tls,
            TlsMode::Insecure => Security::TlsUnverified,
        }
    }
}

#[derive(Clone, Debug)]
pub struct NetConfig {
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
    /// Presented in the TLS handshake (CertFP, SASL EXTERNAL). Unused
    /// without TLS.
    pub client_cert: Option<ClientCert>,
}

impl NetConfig {
    /// TLS on 6697 by default; plain TCP on 6667. No client certificate.
    pub fn new(host: impl Into<String>, port: Option<u16>, tls: TlsMode) -> Self {
        let default_port = if tls == TlsMode::Off { 6667 } else { 6697 };
        Self {
            host: host.into(),
            port: port.unwrap_or(default_port),
            tls,
            client_cert: None,
        }
    }
}

/// What the driver reports: transport progress plus everything from the core.
#[derive(Clone, Debug)]
pub enum NetEvent {
    Connecting { host: String, port: u16 },
    Connected { tls: TlsMode },
    Irc(Event),
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// An established byte stream (TCP or TLS) to an IRC server.
pub struct Transport {
    io: Box<dyn Io>,
    peer: Option<SocketAddr>,
}

impl Transport {
    /// The server address actually connected to (one of what the host resolved to).
    pub fn peer(&self) -> Option<SocketAddr> {
        self.peer
    }
}

/// Resolve, connect and (optionally) complete the TLS handshake.
pub async fn connect(net: &NetConfig) -> io::Result<Transport> {
    let tcp = with_timeout(
        TcpStream::connect((net.host.as_str(), net.port)),
        CONNECT_TIMEOUT,
        "connect timed out",
    )
    .await?;
    let _ = tcp.set_nodelay(true);
    let peer = tcp.peer_addr().ok();

    let stream: Box<dyn Io> = match net.tls {
        TlsMode::Off => Box::new(tcp),
        mode => {
            let config = tls::client_config(mode == TlsMode::Insecure, net.client_cert.as_ref())?;
            let name = ServerName::try_from(net.host.clone())
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            let connector = TlsConnector::from(Arc::new(config));
            Box::new(
                with_timeout(
                    connector.connect(name, tcp),
                    CONNECT_TIMEOUT,
                    "TLS handshake timed out",
                )
                .await?,
            )
        }
    };
    Ok(Transport { io: stream, peer })
}

/// Raw transport activity, for callers that drive the `Connection` themselves.
#[derive(Debug)]
pub enum TransportEvent {
    Data(Vec<u8>),
    /// The stream ended; `Some` carries the error if it failed.
    Closed(Option<String>),
}

/// Shuttle bytes between a transport and channels until the stream ends.
///
/// Received bytes go to `incoming`; bytes from `outgoing` are written. When
/// `outgoing` closes, the write side is shut down and reading continues until the
/// server closes the connection, for at most [`LINGER`] (a dead peer must not keep
/// the socket alive).
pub async fn pump(
    transport: Transport,
    incoming: Sender<TransportEvent>,
    outgoing: Receiver<Vec<u8>>,
) {
    let (mut reader, mut writer) = futures_lite::io::split(transport.io);
    let read = async {
        let mut buf = vec![0u8; READ_BUF];
        loop {
            match reader.read(&mut buf).await {
                Ok(0) => break incoming.send(TransportEvent::Closed(None)).await,
                Ok(n) => {
                    if incoming
                        .send(TransportEvent::Data(buf[..n].to_vec()))
                        .await
                        .is_err()
                    {
                        break Ok(());
                    }
                }
                Err(e) => {
                    break incoming
                        .send(TransportEvent::Closed(Some(e.to_string())))
                        .await;
                }
            }
        }
    };
    let write = async {
        while let Ok(bytes) = outgoing.recv().await {
            let result = match writer.write_all(&bytes).await {
                Ok(()) => writer.flush().await,
                Err(e) => Err(e),
            };
            if let Err(e) = result {
                return incoming
                    .send(TransportEvent::Closed(Some(e.to_string())))
                    .await;
            }
        }
        let _ = writer.close().await;
        Timer::after(LINGER).await;
        Ok(())
    };
    let _ = future::or(read, write).await;
}

/// Connect and run one connection until it closes.
///
/// Commands arrive on `commands`; events are sent on `events`. If the command
/// channel closes, the connection quits. Returns an error if the transport could
/// not be established or failed; a normal close returns `Ok(())`.
pub async fn run(
    net: NetConfig,
    client: ConnectionConfig,
    commands: Receiver<ClientCommand>,
    events: Sender<NetEvent>,
) -> io::Result<()> {
    let _ = events
        .send(NetEvent::Connecting {
            host: net.host.clone(),
            port: net.port,
        })
        .await;
    let transport = connect(&net).await?;
    let _ = events.send(NetEvent::Connected { tls: net.tls }).await;
    drive(transport.io, net.tls.security(), client, commands, &events).await
}

enum Wake {
    Read(io::Result<usize>),
    Command(Option<ClientCommand>),
    Timer,
}

async fn drive(
    stream: Box<dyn Io>,
    security: Security,
    client: ConnectionConfig,
    commands: Receiver<ClientCommand>,
    events: &Sender<NetEvent>,
) -> io::Result<()> {
    let (mut reader, mut writer) = futures_lite::io::split(stream);
    let mut conn = Connection::new(client, Instant::now());
    conn.handle_connected(Instant::now(), security);

    let mut buf = vec![0u8; READ_BUF];
    let mut commands_open = true;
    let mut result = Ok(());

    loop {
        if let Err(e) = flush(&mut conn, &mut writer, events).await {
            conn.handle_closed(e.to_string());
            result = Err(e);
        }
        if conn.is_closed() {
            break;
        }

        let deadline = conn.poll_timeout();
        let read = async { Wake::Read(reader.read(&mut buf).await) };
        let command = async {
            if commands_open {
                Wake::Command(commands.recv().await.ok())
            } else {
                future::pending().await
            }
        };
        let timer = async {
            match deadline {
                Some(t) => {
                    Timer::at(t).await;
                }
                None => future::pending::<()>().await,
            }
            Wake::Timer
        };

        match future::or(read, future::or(command, timer)).await {
            Wake::Read(Ok(0)) => conn.handle_closed("connection closed by server"),
            Wake::Read(Ok(n)) => conn.handle_bytes(&buf[..n], Instant::now()),
            Wake::Read(Err(e)) => {
                conn.handle_closed(e.to_string());
                result = Err(e);
            }
            Wake::Command(Some(cmd)) => conn.command(cmd),
            Wake::Command(None) => {
                // The application went away: leave politely.
                commands_open = false;
                conn.command(ClientCommand::Quit(None));
            }
            Wake::Timer => conn.handle_timeout(Instant::now()),
        }
    }

    // Deliver the final events (e.g. Disconnected).
    while let Some(ev) = conn.poll_event() {
        let _ = events.send(NetEvent::Irc(ev)).await;
    }
    let _ = writer.close().await;
    result
}

/// Write everything the core allows right now and forward its events.
async fn flush(
    conn: &mut Connection,
    writer: &mut (impl AsyncWrite + Unpin),
    events: &Sender<NetEvent>,
) -> io::Result<()> {
    let mut wrote = false;
    while let Some(bytes) = conn.poll_transmit(Instant::now()) {
        writer.write_all(&bytes).await?;
        wrote = true;
    }
    if wrote {
        writer.flush().await?;
    }
    while let Some(ev) = conn.poll_event() {
        let _ = events.send(NetEvent::Irc(ev)).await;
    }
    Ok(())
}

async fn with_timeout<T>(
    fut: impl Future<Output = io::Result<T>>,
    timeout: Duration,
    msg: &'static str,
) -> io::Result<T> {
    future::or(fut, async {
        Timer::after(timeout).await;
        Err(io::Error::new(io::ErrorKind::TimedOut, msg))
    })
    .await
}
