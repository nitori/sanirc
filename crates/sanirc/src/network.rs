//! One IRC connection as seen by the UI: the sans-IO `Connection` (owned on the UI
//! thread) plus its buffers and the channel to the background I/O task.

use std::time::{Duration, Instant};

use async_channel::Sender;
use gpui::{SharedString, Task};
use sanirc_client::Connection;

use crate::buffer::{Buffer, BufferKind};

pub struct Network {
    pub id: u64,
    pub host: String,
    pub conn: Connection,
    /// Bytes to the I/O task. `None` until the transport is up.
    pub out: Option<Sender<Vec<u8>>>,
    /// `buffers[0]` is always the server buffer.
    pub buffers: Vec<Buffer>,
    pub timer: Option<Task<()>>,
    pub timer_deadline: Option<Instant>,
    pub lag: Option<Duration>,
    /// Channels the user asked to join; their buffers take focus when joined.
    pub pending_focus: Vec<Vec<u8>>,
}

impl Network {
    pub fn new(id: u64, host: String, conn: Connection) -> Self {
        let server = Buffer::new(BufferKind::Server, Vec::new(), host.clone());
        Self {
            id,
            host,
            conn,
            out: None,
            buffers: vec![server],
            timer: None,
            timer_deadline: None,
            lag: None,
            pending_focus: Vec::new(),
        }
    }

    pub fn label(&self) -> SharedString {
        self.conn
            .state()
            .isupport
            .network()
            .map(|n| n.to_string())
            .unwrap_or_else(|| self.host.clone())
            .into()
    }

    pub fn decode(&self, bytes: &[u8]) -> String {
        self.conn.decode(bytes).into_owned()
    }

    pub fn same_name(&self, a: &[u8], b: &[u8]) -> bool {
        self.conn.state().casemapping().eq(a, b)
    }

    /// Index of the buffer for `target`; an empty target is the server buffer.
    pub fn find(&self, target: &[u8]) -> Option<usize> {
        if target.is_empty() {
            return Some(0);
        }
        self.buffers
            .iter()
            .skip(1)
            .position(|b| self.same_name(&b.target, target))
            .map(|i| i + 1)
    }

    /// Find or create a channel/query buffer, keeping channels before queries,
    /// each group sorted by name.
    pub fn buffer_for(&mut self, kind: BufferKind, target: &[u8]) -> usize {
        if let Some(i) = self.find(target) {
            return i;
        }
        let title = self.decode(target);
        let cm = self.conn.state().casemapping();
        let rank = |k: BufferKind| match k {
            BufferKind::Channel => 0,
            _ => 1,
        };
        let key = cm.fold(target);
        let pos = self
            .buffers
            .iter()
            .skip(1)
            .position(|b| (rank(b.kind), cm.fold(&b.target)) > (rank(kind), key.clone()))
            .map_or(self.buffers.len(), |i| i + 1);
        self.buffers
            .insert(pos, Buffer::new(kind, target.to_vec(), title));
        pos
    }
}
