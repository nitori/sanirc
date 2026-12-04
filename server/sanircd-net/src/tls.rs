//! The server's TLS certificate: loaded from PEM files (a full chain and a
//! private key), with its fingerprint for the log. Clients may present a
//! certificate of their own: any one is accepted, only its fingerprint
//! (CertFP) matters.

use std::io;
use std::path::Path;
use std::sync::Arc;

use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer, UnixTime};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::client::danger::HandshakeSignatureValid;
use tokio_rustls::rustls::crypto::ring::default_provider;
use tokio_rustls::rustls::crypto::{
    WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature,
};
use tokio_rustls::rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use tokio_rustls::rustls::{
    DigitallySignedStruct, DistinguishedName, Error, ServerConfig, SignatureScheme,
};

/// What TLS listeners need: the acceptor, and the certificate's SHA-256
/// fingerprint (`AA:BB:…`) to show in the log.
#[derive(Clone)]
pub struct TlsConfig {
    pub(crate) acceptor: TlsAcceptor,
    pub fingerprint: String,
}

/// Load `cert` (PEM, the server's certificate first, then any
/// intermediates) and `key` (PEM, PKCS#8, PKCS#1 or SEC1). `client_certs`:
/// ask clients for a certificate (optional, any accepted) and hand its
/// fingerprint to the core; off when nothing uses them.
pub fn load(cert: &Path, key: &Path, client_certs: bool) -> io::Result<TlsConfig> {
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
    let provider = Arc::new(default_provider());
    let verifier = AnyClientCert(provider.signature_verification_algorithms);
    let builder = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| context(cert, &e))?;
    let builder = if client_certs {
        builder.with_client_cert_verifier(Arc::new(verifier))
    } else {
        builder.with_no_client_auth()
    };
    let config = builder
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

/// A client certificate's fingerprint (CertFP): SHA-256 of the DER
/// certificate, lowercase hex without separators.
pub(crate) fn certfp(cert: &CertificateDer<'_>) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, cert.as_ref());
    digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// Asks clients for a certificate without requiring one, and accepts any
/// (self-signed ones included): no chain is checked, the fingerprint is what
/// accounts are matched by. The handshake signatures are still verified, so
/// the client holds the certificate's private key.
#[derive(Debug)]
struct AnyClientCert(WebPkiSupportedAlgorithms);

impl ClientCertVerifier for AnyClientCert {
    fn offer_client_auth(&self) -> bool {
        true
    }

    fn client_auth_mandatory(&self) -> bool {
        false
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, dss, &self.0)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn certfp_is_lowercase_hex() {
        let fp = certfp(&CertificateDer::from(b"abc".to_vec()));
        // SHA-256("abc")
        assert_eq!(
            fp,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
