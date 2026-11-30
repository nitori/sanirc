//! The driver over real sockets: registration, a channel conversation, the
//! UTF-8 check, oversized lines, jobs and shutdown.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;

use sanircd_core::{
    CommandSpec, Ctx, Job, JobId, JobResult, Module, Server, ServerConfig, SessionId,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

const WAIT: Duration = Duration::from_secs(5);

struct Running {
    addr: SocketAddr,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

async fn start() -> Running {
    start_with(Server::new(ServerConfig::new("irc.test", "Test", 0))).await
}

async fn start_with(server: Server) -> Running {
    let listeners = sanircd_net::bind(&["127.0.0.1:0".parse().unwrap()])
        .await
        .unwrap();
    let addr = listeners.local_addrs().unwrap()[0];
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(listeners.serve(server, async {
        let _ = stopped.await;
    }));
    Running { addr, stop, task }
}

struct Client {
    lines: tokio::io::Lines<BufReader<OwnedReadHalf>>,
    w: OwnedWriteHalf,
}

impl Client {
    async fn connect(addr: SocketAddr) -> Self {
        let (r, w) = TcpStream::connect(addr).await.unwrap().into_split();
        Self {
            lines: BufReader::new(r).lines(),
            w,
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
        let mut c = Self::connect(addr).await;
        c.send(&format!("NICK {nick}")).await;
        c.send(&format!("USER {nick} 0 * :{nick}")).await;
        c.until(" 422 ").await; // end of the burst: no MOTD
        c
    }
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
