//! Host name lookups for the core (`Output::Resolve`): reverse DNS, then a
//! forward lookup of the name that has to lead back to the address, so
//! nobody gets a host name just by controlling their reverse zone.

use std::cell::OnceCell;
use std::net::IpAddr;
use std::time::Duration;

use hickory_resolver::TokioResolver;
use hickory_resolver::proto::rr::RData;
use sanircd_core::SessionId;
use tokio::sync::mpsc;

use crate::Input;

/// A lookup gives up after this long. The core stops waiting earlier (its
/// `resolve_timeout`); this only ends lookups nobody waits for any more.
const GIVE_UP: Duration = Duration::from_secs(30);

/// The resolver, made on first use from the system's DNS settings.
pub(crate) struct Dns {
    resolver: OnceCell<Option<TokioResolver>>,
}

impl Dns {
    pub(crate) fn new() -> Self {
        Self {
            resolver: OnceCell::new(),
        }
    }

    /// Look up `ip`'s host name in the background and send the answer to
    /// the core as `Input::Resolved` (`None`: no confirmed name).
    pub(crate) fn start(&self, id: SessionId, ip: IpAddr, tx: &mpsc::Sender<Input>) {
        let resolver = self.resolver.get_or_init(make_resolver).clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let host = match resolver {
                Some(r) => tokio::time::timeout(GIVE_UP, lookup(&r, ip))
                    .await
                    .ok()
                    .flatten(),
                None => None,
            };
            let _ = tx.send(Input::Resolved { id, host }).await;
        });
    }
}

fn make_resolver() -> Option<TokioResolver> {
    match TokioResolver::builder_tokio().and_then(|b| b.build()) {
        Ok(r) => Some(r),
        Err(e) => {
            log::warn!("host name lookups are off: can't use the system's DNS settings: {e}");
            None
        }
    }
}

/// The name `ip` points to, if that name points back to `ip`.
async fn lookup(resolver: &TokioResolver, ip: IpAddr) -> Option<String> {
    let ip = ip.to_canonical();
    let reverse = resolver.reverse_lookup(ip).await.ok()?;
    let name = reverse
        .answers()
        .iter()
        .find_map(|record| match &record.data {
            RData::PTR(ptr) => Some(ptr.0.to_ascii()),
            _ => None,
        })?;
    let forward = resolver.lookup_ip(name.as_str()).await.ok()?;
    let confirmed = forward.iter().any(|a| a.to_canonical() == ip);
    if !confirmed {
        log::debug!("{ip}: {name} doesn't point back to the address");
    }
    confirmed.then_some(name)
}
