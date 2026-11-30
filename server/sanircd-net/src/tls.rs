//! The server's TLS certificate: loaded from PEM files (a full chain and a
//! private key), with its fingerprint for the log.

use std::io;
use std::path::Path;
use std::sync::Arc;

use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::ring::default_provider;

/// What TLS listeners need: the acceptor, and the certificate's SHA-256
/// fingerprint (`AA:BB:…`) to show in the log.
#[derive(Clone)]
pub struct TlsConfig {
    pub(crate) acceptor: TlsAcceptor,
    pub fingerprint: String,
}

/// Load `cert` (PEM, the server's certificate first, then any
/// intermediates) and `key` (PEM, PKCS#8, PKCS#1 or SEC1).
pub fn load(cert: &Path, key: &Path) -> io::Result<TlsConfig> {
    let context = |path: &Path, e: &dyn std::fmt::Display| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: {e}", path.display()),
        )
    };
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert)
        .map_err(|e| context(cert, &e))?
        .collect::<Result<_, _>>()
        .map_err(|e| context(cert, &e))?;
    let Some(first) = certs.first() else {
        return Err(context(cert, &"no certificate in it"));
    };
    let fingerprint = fingerprint(first);
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| context(key, &e))?;
    let config = ServerConfig::builder_with_provider(Arc::new(default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| context(cert, &e))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| context(cert, &e))?;
    Ok(TlsConfig {
        acceptor: TlsAcceptor::from(Arc::new(config)),
        fingerprint,
    })
}

/// SHA-256 of the DER certificate, as `AA:BB:…`.
fn fingerprint(cert: &CertificateDer<'_>) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, cert.as_ref());
    digest
        .as_ref()
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}
