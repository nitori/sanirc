//! The driver over real sockets: registration, a channel conversation, the
//! UTF-8 check, oversized lines, jobs, shutdown and TLS.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use sanircd_core::{
    CommandSpec, Ctx, Job, JobId, JobResult, Module, Server, ServerConfig, SessionId,
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::crypto::ring::default_provider;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, RootCertStore};

const WAIT: Duration = Duration::from_secs(5);

struct Running {
    addr: SocketAddr,
    /// With [`start_tls`].
    tls_addr: Option<SocketAddr>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

async fn start() -> Running {
    start_with(Server::new(ServerConfig::new("irc.test", "Test", 0))).await
}

async fn start_with(server: Server) -> Running {
    serve(server, None).await
}

/// A plaintext and a TLS listener.
async fn start_tls(tls: &sanircd_net::TlsConfig) -> Running {
    serve(
        Server::new(ServerConfig::new("irc.test", "Test", 0)),
        Some(tls),
    )
    .await
}

async fn serve(server: Server, tls: Option<&sanircd_net::TlsConfig>) -> Running {
    let any: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let tls_addrs = if tls.is_some() { vec![any] } else { vec![] };
    let listeners = sanircd_net::bind(&[any], &tls_addrs, tls).await.unwrap();
    let addrs = listeners.local_addrs().unwrap();
    let addr = addrs[0].0;
    let tls_addr = addrs.get(1).map(|(a, tls)| {
        assert!(tls);
        *a
    });
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(listeners.serve(server, async {
        let _ = stopped.await;
    }));
    Running {
        addr,
        tls_addr,
        stop,
        task,
    }
}

/// A throwaway self-signed certificate for `localhost`, as PEM files.
struct TestCert {
    _dir: tempfile::TempDir,
    cert: std::path::PathBuf,
    key: std::path::PathBuf,
    der: Vec<u8>,
}

fn test_cert() -> TestCert {
    let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cert = dir.path().join("cert.pem");
    let key = dir.path().join("key.pem");
    std::fs::write(&cert, generated.cert.pem()).unwrap();
    std::fs::write(&key, generated.signing_key.serialize_pem()).unwrap();
    TestCert {
        _dir: dir,
        cert,
        key,
        der: generated.cert.der().to_vec(),
    }
}

type Reader = Box<dyn AsyncRead + Unpin + Send>;
type Writer = Box<dyn AsyncWrite + Unpin + Send>;

struct Client {
    lines: tokio::io::Lines<BufReader<Reader>>,
    w: Writer,
}

impl Client {
    async fn connect(addr: SocketAddr) -> Self {
        let (r, w) = TcpStream::connect(addr).await.unwrap().into_split();
        Self {
            lines: BufReader::new(Box::new(r) as Reader).lines(),
            w: Box::new(w),
        }
    }

    /// Over TLS, trusting only `cert`.
    async fn connect_tls(addr: SocketAddr, cert: &TestCert) -> Self {
        Self::connect_tls_as(addr, cert, None).await
    }

    /// Over TLS, trusting only `cert`, presenting `identity` (a client
    /// certificate) if given.
    async fn connect_tls_as(
        addr: SocketAddr,
        cert: &TestCert,
        identity: Option<&rcgen::CertifiedKey<rcgen::KeyPair>>,
    ) -> Self {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(cert.der.clone())).unwrap();
        let builder = ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots);
        let config = match identity {
            Some(id) => {
                let key = PrivateKeyDer::try_from(id.signing_key.serialize_der()).unwrap();
                builder
                    .with_client_auth_cert(vec![id.cert.der().clone()], key)
                    .unwrap()
            }
            None => builder.with_no_client_auth(),
        };
        let tcp = TcpStream::connect(addr).await.unwrap();
        let name = ServerName::try_from("localhost").unwrap();
        let stream = TlsConnector::from(Arc::new(config))
            .connect(name, tcp)
            .await
            .unwrap();
        let (r, w) = tokio::io::split(stream);
        Self {
            lines: BufReader::new(Box::new(r) as Reader).lines(),
            w: Box::new(w),
        }
    }

    async fn send_raw(&mut self, bytes: &[u8]) {
        self.w.write_all(bytes).await.unwrap();
    }

    async fn send(&mut self, line: &str) {
        self.send_raw(format!("{line}\r\n").as_bytes()).await;
    }

    async fn next(&mut self) -> Option<String> {
        tokio::time::timeout(WAIT, self.lines.next_line())
            .await
            .expect("timed out")
            .unwrap()
    }

    /// Read until a line contains `needle`; return it.
    async fn until(&mut self, needle: &str) -> String {
        loop {
            match self.next().await {
                Some(line) if line.contains(needle) => return line,
                Some(_) => {}
                None => panic!("closed while waiting for {needle:?}"),
            }
        }
    }

    async fn register(addr: SocketAddr, nick: &str) -> Self {
        Self::connect(addr).await.registered(nick).await
    }

    async fn registered(mut self, nick: &str) -> Self {
        self.send(&format!("NICK {nick}")).await;
        self.send(&format!("USER {nick} 0 * :{nick}")).await;
        self.until(" 422 ").await; // end of the burst: no MOTD
        self
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tls_and_plain_side_by_side() {
    let cert = test_cert();
    let tls = sanircd_net::load_tls(&cert.cert, &cert.key, true).unwrap();
    // The fingerprint is the certificate's SHA-256.
    let digest = ring::digest::digest(&ring::digest::SHA256, &cert.der);
    let hex: Vec<String> = digest.as_ref().iter().map(|b| format!("{b:02X}")).collect();
    assert_eq!(tls.fingerprint, hex.join(":"));

    let srv = start_tls(&tls).await;
    let tls_addr = srv.tls_addr.unwrap();
    let mut a = Client::connect_tls(tls_addr, &cert)
        .await
        .registered("alice")
        .await;
    let mut b = Client::register(srv.addr, "bob").await;
    // WHOIS shows who is on TLS.
    b.send("WHOIS alice").await;
    assert_eq!(
        b.until(" 671 ").await,
        ":irc.test 671 bob alice :is using a secure connection"
    );
    b.until(" 318 ").await;
    a.send("WHOIS bob").await;
    let reply: Vec<String> = {
        let mut lines = Vec::new();
        loop {
            let line = a.next().await.unwrap();
            let end = line.contains(" 318 ");
            lines.push(line);
            if end {
                break lines;
            }
        }
    };
    assert!(!reply.iter().any(|l| l.contains(" 671 ")), "{reply:?}");
    // Messages cross between the two.
    a.send("PRIVMSG bob :over TLS").await;
    assert_eq!(
        b.next().await.unwrap(),
        ":alice!~alice@127.0.0.1 PRIVMSG bob :over TLS"
    );
    b.send("PRIVMSG alice :in the clear").await;
    assert_eq!(
        a.next().await.unwrap(),
        ":bob!~bob@127.0.0.1 PRIVMSG alice :in the clear"
    );
    srv.stop.send(()).unwrap();
    // Shutdown reaches TLS clients too.
    assert_eq!(
        a.next().await.unwrap(),
        "ERROR :Closing Link: 127.0.0.1 (Server shutting down)"
    );
    srv.task.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn client_certificates_are_fingerprinted() {
    let cert = test_cert();
    let tls = sanircd_net::load_tls(&cert.cert, &cert.key, true).unwrap();
    let srv = start_tls(&tls).await;
    let tls_addr = srv.tls_addr.unwrap();
    // Self-signed, nothing the server could verify: accepted all the same.
    let identity = rcgen::generate_simple_self_signed(vec!["alice".to_string()]).unwrap();
    let digest = ring::digest::digest(&ring::digest::SHA256, identity.cert.der());
    let fp: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    let mut a = Client::connect_tls_as(tls_addr, &cert, Some(&identity))
        .await
        .registered("alice")
        .await;
    a.send("WHOIS alice").await;
    assert_eq!(
        a.until(" 276 ").await,
        format!(":irc.test 276 alice alice :has client certificate fingerprint {fp}")
    );
    a.until(" 318 ").await;
    // Without a certificate: connected, no fingerprint.
    let mut b = Client::connect_tls(tls_addr, &cert)
        .await
        .registered("bob")
        .await;
    b.send("WHOIS bob").await;
    loop {
        let line = b.next().await.unwrap();
        assert!(!line.contains(" 276 "), "{line}");
        if line.contains(" 318 ") {
            break;
        }
    }
    srv.stop.send(()).unwrap();
    srv.task.await.unwrap();
}

/// With client certificates off, none is asked for: a client that has one
/// connects all the same, and nothing is fingerprinted.
#[tokio::test(flavor = "multi_thread")]
async fn client_certificates_can_be_left_out() {
    let cert = test_cert();
    let tls = sanircd_net::load_tls(&cert.cert, &cert.key, false).unwrap();
    let srv = start_tls(&tls).await;
    let identity = rcgen::generate_simple_self_signed(vec!["alice".to_string()]).unwrap();
    let mut a = Client::connect_tls_as(srv.tls_addr.unwrap(), &cert, Some(&identity))
        .await
        .registered("alice")
        .await;
    a.send("WHOIS alice").await;
    loop {
        let line = a.next().await.unwrap();
        assert!(!line.contains(" 276 "), "{line}");
        if line.contains(" 318 ") {
            break;
        }
    }
    srv.stop.send(()).unwrap();
    srv.task.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn plaintext_on_the_tls_port_fails_alone() {
    let cert = test_cert();
    let tls = sanircd_net::load_tls(&cert.cert, &cert.key, true).unwrap();
    let srv = start_tls(&tls).await;
    let tls_addr = srv.tls_addr.unwrap();
    // Not a TLS handshake: the server answers with a TLS alert (no IRC
    // lines) and closes.
    let mut confused = Client::connect(tls_addr).await;
    confused.send("NICK oops").await;
    let ended = tokio::time::timeout(WAIT, async {
        while let Ok(Some(line)) = confused.lines.next_line().await {
            assert!(!line.contains("irc.test"), "{line:?}");
        }
    })
    .await;
    assert!(ended.is_ok(), "the connection stayed open");
    // Others are unaffected.
    let mut a = Client::connect_tls(tls_addr, &cert)
        .await
        .registered("alice")
        .await;
    a.send("PING :fine").await;
    assert_eq!(a.next().await.unwrap(), ":irc.test PONG irc.test :fine");
    srv.stop.send(()).unwrap();
    srv.task.await.unwrap();
}

#[test]
fn loading_bad_certificates_fails() {
    let cert = test_cert();
    let missing = cert.cert.with_file_name("missing.pem");
    let err = sanircd_net::load_tls(&missing, &cert.key, true)
        .err()
        .unwrap();
    assert!(err.to_string().contains("missing.pem"), "{err}");
    // A key file where the certificate should be.
    assert!(sanircd_net::load_tls(&cert.key, &cert.key, true).is_err());
    // A certificate where the key should be.
    assert!(sanircd_net::load_tls(&cert.cert, &cert.cert, true).is_err());
    assert!(sanircd_net::load_tls(&cert.cert, &cert.key, true).is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn conversation() {
    let srv = start().await;
    let mut a = Client::register(srv.addr, "alice").await;
    let mut b = Client::register(srv.addr, "bob").await;
    a.send("JOIN #test").await;
    assert_eq!(
        a.until(" 353 ").await,
        ":irc.test 353 alice = #test :@alice"
    );
    b.send("JOIN #test").await;
    b.until(" 366 ").await;
    a.until("JOIN #test").await;
    b.send("PRIVMSG #test :hello alice").await;
    assert_eq!(
        a.next().await.unwrap(),
        ":bob!~bob@127.0.0.1 PRIVMSG #test :hello alice"
    );
    // CRLF, LF and CR all end lines; NULs are stripped.
    a.send_raw(b"PRIVMSG bob :one\nPRIVMSG bob :t\0wo\rPING :x\r\n")
        .await;
    assert_eq!(
        b.next().await.unwrap(),
        ":alice!~alice@127.0.0.1 PRIVMSG bob :one"
    );
    assert_eq!(
        b.next().await.unwrap(),
        ":alice!~alice@127.0.0.1 PRIVMSG bob :two"
    );
    assert_eq!(a.next().await.unwrap(), ":irc.test PONG irc.test :x");
    srv.stop.send(()).unwrap();
    srv.task.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_utf8_ends_the_connection() {
    let srv = start().await;
    let mut a = Client::register(srv.addr, "alice").await;
    let mut b = Client::register(srv.addr, "bob").await;
    a.send("JOIN #x").await;
    a.until(" 366 ").await;
    b.send("JOIN #x").await;
    b.until(" 366 ").await;
    // The line before the bad one is still processed; the one after isn't.
    b.send_raw(b"PRIVMSG #x :fine\r\nPRIVMSG #x :caf\xe9\r\nPRIVMSG #x :never\r\n")
        .await;
    assert_eq!(b.next().await.unwrap(), "ERROR :Invalid UTF-8 at byte 16");
    assert_eq!(b.next().await, None);
    a.until("PRIVMSG #x :fine").await;
    assert_eq!(
        a.next().await.unwrap(),
        ":bob!~bob@127.0.0.1 QUIT :Invalid UTF-8"
    );
    srv.stop.send(()).unwrap();
    srv.task.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn oversized_lines_get_417() {
    let srv = start().await;
    let mut a = Client::register(srv.addr, "alice").await;
    // Over 512 bytes, within the hard cap: refused, but survivable.
    a.send(&format!("PRIVMSG alice :{}", "x".repeat(600))).await;
    assert_eq!(
        a.next().await.unwrap(),
        ":irc.test 417 alice :Input line was too long"
    );
    a.send("PING :still").await;
    assert_eq!(a.next().await.unwrap(), ":irc.test PONG irc.test :still");
    srv.stop.send(()).unwrap();
    srv.task.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn endless_lines_end_the_connection() {
    let srv = start().await;
    let mut a = Client::register(srv.addr, "alice").await;
    let mut b = Client::register(srv.addr, "bob").await;
    a.send("JOIN #x").await;
    a.until(" 366 ").await;
    b.send("JOIN #x").await;
    b.until(" 366 ").await;
    // A complete line first, then far more than the hard cap without a line
    // end, so the client is still sending when the server gives up. (The
    // server lingers after the ERROR so such a client isn't reset before
    // reading it. Linux keeps received data readable after a reset, so this
    // passes there either way; Windows clients would lose it.)
    b.send("PRIVMSG #x :before").await;
    b.send_raw(&vec![b'z'; 100_000]).await;
    assert_eq!(
        b.next().await.unwrap(),
        "ERROR :Line too long (over 8703 bytes)"
    );
    assert_eq!(b.next().await, None);
    a.until("PRIVMSG #x :before").await;
    assert_eq!(
        a.next().await.unwrap(),
        ":bob!~bob@127.0.0.1 QUIT :Line too long"
    );
    srv.stop.send(()).unwrap();
    srv.task.await.unwrap();
}

/// `WORK <text>`: a job that takes a while (on the blocking pool) and
/// answers with a NOTICE.
#[derive(Default)]
struct Worker {
    waiting: HashMap<JobId, SessionId>,
}

impl Module for Worker {
    fn name(&self) -> &str {
        "worker"
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![CommandSpec::new("WORK", 1)]
    }

    fn on_command(&mut self, ctx: &mut Ctx, session: SessionId, _command: &str, params: &[String]) {
        let text = params[0].clone();
        let job: Job = Box::new(move || {
            std::thread::sleep(Duration::from_millis(100));
            Box::new(format!("done: {text}")) as JobResult
        });
        let id = ctx.spawn(job);
        self.waiting.insert(id, session);
    }

    fn on_job_done(&mut self, ctx: &mut Ctx, job: JobId, result: JobResult) {
        let session = self.waiting.remove(&job).unwrap();
        let text = result.downcast::<String>().unwrap();
        ctx.send(session, None, "NOTICE", ["*", text.as_str()]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn jobs_run_off_the_core() {
    let config = ServerConfig::new("irc.test", "Test", 0);
    let server = Server::with_modules(config, vec![Box::new(Worker::default())]).unwrap();
    let srv = start_with(server).await;
    let mut a = Client::register(srv.addr, "alice").await;
    a.send("WORK first").await;
    // The core keeps answering while the job runs.
    a.send("PING :meanwhile").await;
    assert_eq!(
        a.next().await.unwrap(),
        ":irc.test PONG irc.test :meanwhile"
    );
    assert_eq!(a.next().await.unwrap(), ":irc.test NOTICE * :done: first");
    srv.stop.send(()).unwrap();
    srv.task.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_tells_everyone() {
    let srv = start().await;
    let mut a = Client::register(srv.addr, "alice").await;
    let mut b = Client::connect(srv.addr).await;
    b.send("NICK bob").await;
    // Make sure the server has seen b before stopping.
    b.send("PING :here").await;
    b.until("PONG").await;
    srv.stop.send(()).unwrap();
    assert_eq!(
        a.next().await.unwrap(),
        "ERROR :Closing Link: 127.0.0.1 (Server shutting down)"
    );
    assert_eq!(a.next().await, None);
    assert_eq!(
        b.next().await.unwrap(),
        "ERROR :Closing Link: 127.0.0.1 (Server shutting down)"
    );
    srv.task.await.unwrap();
}
