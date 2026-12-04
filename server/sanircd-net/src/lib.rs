//! The tokio driver for `sanircd-core`.
//!
//! One task per connection does everything that needs no shared state: the
//! TLS handshake, framing, the UTF-8 check, length limits, parsing, a read
//! rate limit (fakelag) and writing. A single core task owns the
//! [`Server`], feeds it inputs one at a time and carries out its outputs.
//! See `docs/server/design.md`.

mod dns;
mod tls;

pub use tls::{TlsConfig, load as load_tls};

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use sanircd_core::proto::{LineBuffer, Message, ParseError};
use sanircd_core::{JobId, JobResult, Output, Server, SessionId, Time};

use crate::dns::Dns;
use tokio::io::{
    AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufWriter, ReadHalf, WriteHalf,
};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc};
use tokio_rustls::TlsAcceptor;

/// Lines queued for one client before it counts as not keeping up.
const SENDQ_LINES: usize = 1024;
/// The hard cap on one line: tags (8191) plus a message (512). A client going
/// past it without a line end is disconnected; only lines between
/// [`MAX_BODY`] and this get a `417` and are survivable.
const FRAME_MAX: usize = 8191 + 512;
/// The message without tags, CRLF excluded.
const MAX_BODY: usize = 510;
/// Tags from a client, `@` and the space after them included.
const MAX_CLIENT_TAGS: usize = 4096;
/// Fakelag: a burst of this many lines…
const FAKELAG_BURST: f64 = 10.0;
/// …then this many per second.
const FAKELAG_RATE: f64 = 2.0;
/// For operators: looser, but still a limit.
const OPER_FAKELAG_BURST: f64 = 50.0;
const OPER_FAKELAG_RATE: f64 = 10.0;
/// Stop reading while this many lines wait for fakelag.
const PENDING_MAX: usize = 32;
/// How long a connection closed with `ERROR` keeps reading (and discarding)
/// before it closes for good.
const LINGER: Duration = Duration::from_secs(2);
/// How long shutdown waits for connections to write their last lines.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);
/// How long a TLS handshake may take.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

fn now() -> Time {
    let unix_ms = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    Time {
        instant: Instant::now(),
        unix_ms,
    }
}

/// Bound listening sockets, ready to [`serve`](Listeners::serve); each with
/// TLS or plaintext.
pub struct Listeners(Vec<(TcpListener, Option<TlsAcceptor>)>);

/// Bind the plaintext addresses, and the TLS ones with `tls` (required if
/// there are any). Port 0 picks a free port; see [`Listeners::local_addrs`].
pub async fn bind(
    plain: &[SocketAddr],
    tls_addrs: &[SocketAddr],
    tls: Option<&TlsConfig>,
) -> io::Result<Listeners> {
    let mut listeners = Vec::new();
    for addr in plain {
        listeners.push((TcpListener::bind(addr).await?, None));
    }
    if !tls_addrs.is_empty() {
        let tls = tls.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "TLS listeners need a certificate",
            )
        })?;
        for addr in tls_addrs {
            listeners.push((TcpListener::bind(addr).await?, Some(tls.acceptor.clone())));
        }
    }
    Ok(Listeners(listeners))
}

impl Listeners {
    /// The bound addresses, plaintext first, each with whether it is TLS.
    pub fn local_addrs(&self) -> io::Result<Vec<(SocketAddr, bool)>> {
        self.0
            .iter()
            .map(|(l, tls)| Ok((l.local_addr()?, tls.is_some())))
            .collect()
    }

    /// Accept connections and run `server` until `shutdown` completes. Then
    /// every client gets `ERROR` and a moment to receive it.
    pub async fn serve(self, server: Server, shutdown: impl Future<Output = ()>) {
        let (tx, rx) = mpsc::channel::<Input>(4096);
        let (alive_tx, mut alive_rx) = mpsc::channel::<()>(1);
        let next_id = Arc::new(AtomicU64::new(1));
        let accepting: Vec<_> = self
            .0
            .into_iter()
            .map(|(l, tls)| {
                tokio::spawn(accept_loop(
                    l,
                    tls,
                    tx.clone(),
                    Arc::clone(&next_id),
                    alive_tx.clone(),
                ))
            })
            .collect();

        // The core loop keeps `tx` for job results.
        core_loop(server, rx, tx, shutdown).await;

        for task in accepting {
            task.abort();
        }
        drop(alive_tx);
        // Every connection task holds a sender: `None` once all have ended.
        let _ = tokio::time::timeout(SHUTDOWN_GRACE, alive_rx.recv()).await;
    }
}

/// The core task's view of a connection.
struct Conn {
    out: mpsc::Sender<Out>,
    /// Ends the connection at once, without writing what is queued.
    kill: Arc<Notify>,
}

/// From the core task to a connection task.
enum Out {
    Line(Arc<[u8]>),
    /// Close after writing everything before this.
    Close,
    /// The user is an operator now: loosen the flood limit.
    Relax,
}

/// From the connection tasks to the core task.
enum Input {
    Connected {
        id: SessionId,
        addr: SocketAddr,
        tls: bool,
        conn: Conn,
    },
    /// The TLS handshake finished with a client certificate: its
    /// fingerprint (CertFP). Comes before the connection's first line.
    Certificate {
        id: SessionId,
        fingerprint: String,
    },
    Line {
        id: SessionId,
        line: Line,
    },
    Disconnected {
        id: SessionId,
        reason: String,
    },
    /// A job the core started finished (on the blocking thread pool).
    JobDone {
        id: JobId,
        result: JobResult,
    },
    /// A host name lookup finished: the confirmed name, if any.
    Resolved {
        id: SessionId,
        host: Option<String>,
    },
}

/// One received line, checked and parsed.
enum Line {
    Message(Message),
    TooLong,
    UnknownCommand(String),
}

async fn accept_loop(
    listener: TcpListener,
    tls: Option<TlsAcceptor>,
    tx: mpsc::Sender<Input>,
    next_id: Arc<AtomicU64>,
    alive: mpsc::Sender<()>,
) {
    loop {
        let (stream, addr) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(e) => {
                // Usually out of file descriptors: don't spin.
                log::warn!("accept failed: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let _ = stream.set_nodelay(true);
        let id = SessionId(next_id.fetch_add(1, Ordering::Relaxed));
        let (out_tx, out_rx) = mpsc::channel(SENDQ_LINES);
        let kill = Arc::new(Notify::new());
        let conn = Conn {
            out: out_tx,
            kill: Arc::clone(&kill),
        };
        // Sent before the connection task starts, so it is the first input
        // for this id.
        let connected = Input::Connected {
            id,
            addr,
            tls: tls.is_some(),
            conn,
        };
        if tx.send(connected).await.is_err() {
            return;
        }
        tokio::spawn(start_connection(
            stream,
            tls.clone(),
            id,
            tx.clone(),
            out_rx,
            kill,
            alive.clone(),
        ));
    }
}

/// The TLS handshake (if any), in the connection's own task so a slow
/// client never holds up accepting others; then the connection.
async fn start_connection(
    stream: TcpStream,
    tls: Option<TlsAcceptor>,
    id: SessionId,
    tx: mpsc::Sender<Input>,
    out: mpsc::Receiver<Out>,
    kill: Arc<Notify>,
    alive: mpsc::Sender<()>,
) {
    let Some(acceptor) = tls else {
        return connection(stream, id, tx, out, kill, alive).await;
    };
    let reason = match tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
        Ok(Ok(stream)) => {
            // Before any line is read, so the core knows the fingerprint
            // before the client's first CAP or AUTHENTICATE.
            let fingerprint = stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(|certs| certs.first())
                .map(tls::certfp);
            if let Some(fingerprint) = fingerprint
                && tx
                    .send(Input::Certificate { id, fingerprint })
                    .await
                    .is_err()
            {
                return;
            }
            return connection(stream, id, tx, out, kill, alive).await;
        }
        Ok(Err(e)) => format!("TLS handshake failed: {e}"),
        Err(_) => "TLS handshake timed out".to_string(),
    };
    let _ = tx.send(Input::Disconnected { id, reason }).await;
}

async fn core_loop(
    mut server: Server,
    mut rx: mpsc::Receiver<Input>,
    jobs: mpsc::Sender<Input>,
    shutdown: impl Future<Output = ()>,
) {
    let mut conns: HashMap<SessionId, Conn> = HashMap::new();
    let dns = Dns::new();
    let mut shutdown = std::pin::pin!(shutdown);
    // SIGHUP reloads the configuration, like REHASH.
    #[cfg(unix)]
    let mut hangups = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()).ok();
    loop {
        let deadline = server.next_deadline();
        let timer = async {
            match deadline {
                Some(d) => tokio::time::sleep_until(tokio::time::Instant::from_std(d)).await,
                None => std::future::pending().await,
            }
        };
        let hangup = async {
            #[cfg(unix)]
            if let Some(h) = &mut hangups {
                h.recv().await;
                return;
            }
            std::future::pending::<()>().await
        };
        tokio::select! {
            () = &mut shutdown => {
                log::info!("shutting down");
                stop(&mut server, &mut conns, &jobs, &dns);
                return;
            }
            input = rx.recv() => match input {
                Some(input) => handle(&mut server, &mut conns, input),
                None => return,
            },
            () = timer => server.timeout(now()),
            () = hangup => {
                log::info!("SIGHUP: reloading the configuration");
                server.rehash(now());
            }
        }
        // An operator's DIE.
        if let Some(reason) = flush(&mut server, &mut conns, &jobs, &dns) {
            log::info!("shutting down: DIE ({reason})");
            stop(&mut server, &mut conns, &jobs, &dns);
            return;
        }
    }
}

fn stop(
    server: &mut Server,
    conns: &mut HashMap<SessionId, Conn>,
    jobs: &mpsc::Sender<Input>,
    dns: &Dns,
) {
    server.shutdown("Server shutting down");
    flush(server, conns, jobs, dns);
}

fn handle(server: &mut Server, conns: &mut HashMap<SessionId, Conn>, input: Input) {
    match input {
        Input::Connected {
            id,
            addr,
            tls,
            conn,
        } => {
            let how = if tls { " (TLS)" } else { "" };
            log::info!("#{}: connection from {addr}{how}", id.0);
            conns.insert(id, conn);
            server.connected(id, addr.ip(), tls, now());
        }
        Input::Certificate { id, fingerprint } => {
            log::debug!("#{}: client certificate {fingerprint}", id.0);
            server.client_certificate(id, fingerprint, now());
        }
        Input::Line { id, line } => match line {
            Line::Message(msg) => server.message(id, msg, now()),
            Line::TooLong => server.input_too_long(id, now()),
            Line::UnknownCommand(token) => server.unknown_command(id, &token, now()),
        },
        Input::Disconnected { id, reason } => {
            // Not in `conns` when the server closed it first.
            if conns.remove(&id).is_some() {
                log::info!("#{}: closed: {reason}", id.0);
                server.disconnected(id, &reason, now());
            }
        }
        Input::JobDone { id, result } => server.job_done(id, result, now()),
        Input::Resolved { id, host } => {
            if let Some(name) = &host {
                log::debug!("#{}: host name {name}", id.0);
            }
            server.resolved(id, host, now());
        }
    }
}

/// Carry out the server's outputs. A client whose queue is full is cut off
/// at once ("SendQ exceeded"). Jobs run on the blocking thread pool; their
/// results come back as inputs, as do host name lookups. Returns the reason
/// if an operator asked the server to shut down.
fn flush(
    server: &mut Server,
    conns: &mut HashMap<SessionId, Conn>,
    jobs: &mpsc::Sender<Input>,
    dns: &Dns,
) -> Option<String> {
    let mut die = None;
    while let Some(out) = server.poll_output() {
        match out {
            Output::Send { to, line } => {
                let Some(conn) = conns.get(&to) else {
                    continue;
                };
                if let Err(mpsc::error::TrySendError::Full(_)) = conn.out.try_send(Out::Line(line))
                {
                    let conn = conns.remove(&to).expect("present");
                    conn.kill.notify_one();
                    log::info!("#{}: SendQ exceeded", to.0);
                    server.disconnected(to, "SendQ exceeded", now());
                }
            }
            Output::Close { session } => {
                if let Some(conn) = conns.remove(&session)
                    && conn.out.try_send(Out::Close).is_err()
                {
                    conn.kill.notify_one();
                }
            }
            Output::Log(text) => log::info!("{text}"),
            Output::Shutdown { reason } => die = Some(reason),
            Output::Relax { session } => {
                if let Some(conn) = conns.get(&session) {
                    let _ = conn.out.try_send(Out::Relax);
                }
            }
            Output::Resolve { session, ip } => dns.start(session, ip, jobs),
            Output::Job { id, job } => {
                let jobs = jobs.clone();
                tokio::spawn(async move {
                    match tokio::task::spawn_blocking(job).await {
                        Ok(result) => {
                            let _ = jobs.send(Input::JobDone { id, result }).await;
                        }
                        Err(e) => log::error!("job {} failed: {e}", id.0),
                    }
                });
            }
        }
    }
    die
}

/// Fakelag: a token bucket. Lines beyond the burst wait instead of being
/// refused, so a flooding client only slows itself down.
struct Fakelag {
    tokens: f64,
    last: Instant,
    burst: f64,
    rate: f64,
}

impl Fakelag {
    fn new(now: Instant) -> Self {
        Self {
            tokens: FAKELAG_BURST,
            last: now,
            burst: FAKELAG_BURST,
            rate: FAKELAG_RATE,
        }
    }

    /// The operator limit, starting with a full burst.
    fn relax(&mut self) {
        self.burst = OPER_FAKELAG_BURST;
        self.rate = OPER_FAKELAG_RATE;
        self.tokens = self.burst;
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.rate).min(self.burst);
        self.last = now;
    }

    fn take(&mut self, now: Instant) -> bool {
        self.refill(now);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    /// When the next line may go.
    fn ready_at(&self) -> Instant {
        if self.tokens >= 1.0 {
            self.last
        } else {
            self.last + Duration::from_secs_f64((1.0 - self.tokens) / self.rate)
        }
    }
}

/// Check one framed line: `Err(position)` of the first invalid UTF-8 byte
/// (1-based), `Ok(None)` for a line to drop silently.
fn classify(line: &[u8]) -> Result<Option<Line>, usize> {
    let text = std::str::from_utf8(line).map_err(|e| e.valid_up_to() + 1)?;
    let (tags_len, body) = match text.strip_prefix('@') {
        Some(rest) => match rest.split_once(' ') {
            Some((tags, body)) => (tags.len() + 2, body.trim_start_matches(' ')),
            None => (text.len(), ""),
        },
        None => (0, text),
    };
    if tags_len > MAX_CLIENT_TAGS || body.len() > MAX_BODY {
        return Ok(Some(Line::TooLong));
    }
    match Message::parse(line) {
        Ok(mut msg) => {
            // The server always uses the client's real source.
            msg.source = None;
            Ok(Some(Line::Message(msg)))
        }
        Err(ParseError::InvalidCommand) => {
            let mut words = body.split(' ').filter(|w| !w.is_empty());
            let mut token = words.next().unwrap_or_default();
            if token.starts_with(':') {
                token = words.next().unwrap_or_default();
            }
            Ok(Some(Line::UnknownCommand(token.to_string())))
        }
        Err(ParseError::Empty | ParseError::MissingCommand) => Ok(None),
    }
}

/// A connection's byte stream: plain TCP, or TLS over it.
trait Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Stream for T {}

async fn write_line<S: Stream>(w: &mut BufWriter<WriteHalf<S>>, line: &[u8]) -> io::Result<()> {
    w.write_all(line).await
}

/// After sending `ERROR` and shutting down the write side, read and discard
/// until the client closes (at most [`LINGER`]). Closing a socket with unread
/// data makes the OS send a reset, and the client might lose the `ERROR`
/// before reading it.
async fn linger<S: Stream>(rd: &mut ReadHalf<S>, buf: &mut [u8]) {
    let drain = async {
        while let Ok(n) = rd.read(buf).await {
            if n == 0 {
                break;
            }
        }
    };
    let _ = tokio::time::timeout(LINGER, drain).await;
}

async fn connection<S: Stream>(
    stream: S,
    id: SessionId,
    tx: mpsc::Sender<Input>,
    mut out: mpsc::Receiver<Out>,
    kill: Arc<Notify>,
    _alive: mpsc::Sender<()>,
) {
    let (mut rd, wr) = tokio::io::split(stream);
    let mut wr = BufWriter::new(wr);
    let mut frames = LineBuffer::with_max_len(FRAME_MAX);
    let mut pending: VecDeque<Line> = VecDeque::new();
    let mut lag = Fakelag::new(Instant::now());
    let mut buf = vec![0u8; 4096];

    let reason: String = loop {
        let wake = (!pending.is_empty()).then(|| lag.ready_at());
        let fakelag = async {
            match wake {
                Some(t) => tokio::time::sleep_until(tokio::time::Instant::from_std(t)).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = kill.notified() => break "Killed".into(),
            read = rd.read(&mut buf), if pending.len() < PENDING_MAX => {
                let n = match read {
                    Ok(0) => break "Connection closed".into(),
                    Ok(n) => n,
                    Err(e) => break format!("Read error: {e}"),
                };
                frames.push(&buf[..n]);
                // (ERROR text, disconnect reason)
                let mut fatal: Option<(String, &str)> = None;
                while let Some(line) = frames.next_line() {
                    match classify(&line) {
                        Ok(Some(l)) => pending.push_back(l),
                        Ok(None) => {}
                        Err(at) => {
                            fatal = Some((format!("Invalid UTF-8 at byte {at}"), "Invalid UTF-8"));
                            break;
                        }
                    }
                }
                // The framer dropped a line past the hard cap: no honest
                // client sends that, and reading on would only mean
                // discarding whatever it keeps sending.
                if fatal.is_none() && frames.overflows() > 0 {
                    let text = format!("Line too long (over {FRAME_MAX} bytes)");
                    fatal = Some((text, "Line too long"));
                }
                if let Some((text, reason)) = fatal {
                    // The complete lines before the bad one still count.
                    for line in pending.drain(..) {
                        let _ = tx.send(Input::Line { id, line }).await;
                    }
                    let error = format!("ERROR :{text}\r\n");
                    let _ = write_line(&mut wr, error.as_bytes()).await;
                    let _ = wr.flush().await;
                    let _ = wr.shutdown().await;
                    linger(&mut rd, &mut buf).await;
                    break reason.into();
                }
                deliver(&mut pending, &mut lag, &tx, id).await;
            }
            () = fakelag => deliver(&mut pending, &mut lag, &tx, id).await,
            first = out.recv() => {
                let mut next = first;
                let mut close = false;
                let mut result = Ok(());
                // Write everything queued, then flush once.
                while let Some(item) = next {
                    match item {
                        Out::Line(line) => {
                            if let Err(e) = write_line(&mut wr, &line).await {
                                result = Err(e);
                                break;
                            }
                        }
                        Out::Close => {
                            close = true;
                            break;
                        }
                        Out::Relax => lag.relax(),
                    }
                    next = out.try_recv().ok();
                }
                if result.is_ok() {
                    result = wr.flush().await;
                }
                if let Err(e) = result {
                    break format!("Write error: {e}");
                }
                // A closed queue means the core task is gone.
                if close || (out.is_closed() && out.is_empty()) {
                    let _ = wr.shutdown().await;
                    linger(&mut rd, &mut buf).await;
                    break "Closed by server".into();
                }
            }
        }
    };
    // Ignored by the core when it closed the connection itself.
    let _ = tx.send(Input::Disconnected { id, reason }).await;
}

/// Pass on the lines fakelag allows now.
async fn deliver(
    pending: &mut VecDeque<Line>,
    lag: &mut Fakelag,
    tx: &mpsc::Sender<Input>,
    id: SessionId,
) {
    let now = Instant::now();
    while !pending.is_empty() && lag.take(now) {
        let line = pending.pop_front().expect("not empty");
        if tx.send(Input::Line { id, line }).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(line: &[u8]) -> String {
        match classify(line) {
            Ok(Some(Line::Message(m))) => format!("msg {}", m.command),
            Ok(Some(Line::TooLong)) => "too long".into(),
            Ok(Some(Line::UnknownCommand(t))) => format!("unknown {t}"),
            Ok(None) => "dropped".into(),
            Err(at) => format!("utf8 {at}"),
        }
    }

    #[test]
    fn classifying() {
        assert_eq!(kind(b"PRIVMSG #a :hi"), "msg PRIVMSG");
        assert_eq!(kind(b":fake!x@y PRIVMSG #a :hi"), "msg PRIVMSG");
        assert_eq!(kind(b"PRIVMSG #a :h\xffi"), "utf8 14");
        assert_eq!(kind(b"@a=b"), "dropped");
        assert_eq!(kind(b":src"), "dropped");
        assert_eq!(kind(b"FO-O bar"), "unknown FO-O");
        assert_eq!(kind(b":src FO-O bar"), "unknown FO-O");
        let long = format!("PRIVMSG #a :{}", "x".repeat(500));
        assert_eq!(kind(long.as_bytes()), "too long");
        let tagged = format!("@t={} PRIVMSG #a :hi", "x".repeat(3000));
        assert_eq!(kind(tagged.as_bytes()), "msg PRIVMSG");
        let tagged = format!("@t={} PRIVMSG #a :hi", "x".repeat(5000));
        assert_eq!(kind(tagged.as_bytes()), "too long");
    }

    #[test]
    fn fakelag() {
        let t0 = Instant::now();
        let mut lag = Fakelag::new(t0);
        for _ in 0..10 {
            assert!(lag.take(t0));
        }
        assert!(!lag.take(t0));
        assert_eq!(lag.ready_at(), t0 + Duration::from_millis(500));
        assert!(lag.take(t0 + Duration::from_millis(500)));
        assert!(!lag.take(t0 + Duration::from_millis(500)));
        // Operators: a bigger burst, a faster rate.
        lag.relax();
        let t1 = t0 + Duration::from_millis(500);
        for _ in 0..50 {
            assert!(lag.take(t1));
        }
        assert!(!lag.take(t1));
        assert_eq!(lag.ready_at(), t1 + Duration::from_millis(100));
    }
}
