use std::fmt;
use std::io;
use std::sync::Arc;

use futures_rustls::pki_types::pem::PemObject;
use futures_rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use futures_rustls::rustls::client::WantsClientCert;
use futures_rustls::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use futures_rustls::rustls::crypto::{self, CryptoProvider};
use futures_rustls::rustls::{
    ClientConfig, ConfigBuilder, DigitallySignedStruct, Error, SignatureScheme,
};
use rustls_platform_verifier::BuilderVerifierExt;

fn provider() -> Arc<CryptoProvider> {
    Arc::new(crypto::ring::default_provider())
}

fn to_io(e: Error) -> io::Error {
    io::Error::other(e)
}

/// A TLS client certificate (chain) and its private key, presented in the
/// handshake so the server can identify us by the certificate's fingerprint
/// (CertFP, SASL EXTERNAL).
pub struct ClientCert {
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
}

impl ClientCert {
    /// From PEM text holding the certificate (first), any intermediates and
    /// the private key (PKCS#8, PKCS#1 or SEC1), in any order.
    pub fn from_pem(pem: &[u8]) -> io::Result<Self> {
        let invalid = |what: String| io::Error::new(io::ErrorKind::InvalidData, what);
        let chain = CertificateDer::pem_slice_iter(pem)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| invalid(format!("client certificate: {e}")))?;
        if chain.is_empty() {
            return Err(invalid("client certificate: no certificate in it".into()));
        }
        let key = PrivateKeyDer::from_pem_slice(pem)
            .map_err(|e| invalid(format!("client certificate: private key: {e}")))?;
        let cert = Self { chain, key };
        // A key that doesn't belong to the certificate fails here, not in the
        // middle of a handshake.
        client_config(true, Some(&cert))
            .map_err(|e| invalid(format!("client certificate: {e}")))?;
        Ok(cert)
    }
}

impl Clone for ClientCert {
    fn clone(&self) -> Self {
        Self {
            chain: self.chain.clone(),
            key: self.key.clone_key(),
        }
    }
}

impl fmt::Debug for ClientCert {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientCert")
            .field("chain", &self.chain.len())
            .finish_non_exhaustive()
    }
}

/// TLS client config using the `ring` provider and the platform trust store,
/// or no verification at all when `insecure`; presenting `cert` if given.
pub fn client_config(insecure: bool, cert: Option<&ClientCert>) -> io::Result<ClientConfig> {
    let builder = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(to_io)?;
    let builder = if insecure {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoVerify(provider())))
    } else {
        builder.with_platform_verifier().map_err(to_io)?
    };
    with_client_auth(builder, cert)
}

fn with_client_auth(
    builder: ConfigBuilder<ClientConfig, WantsClientCert>,
    cert: Option<&ClientCert>,
) -> io::Result<ClientConfig> {
    match cert {
        Some(cert) => builder
            .with_client_auth_cert(cert.chain.clone(), cert.key.clone_key())
            .map_err(to_io),
        None => Ok(builder.with_no_client_auth()),
    }
}

/// Accepts any certificate but still checks handshake signatures.
#[derive(Debug)]
struct NoVerify(Arc<CryptoProvider>);

impl ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generated() -> (String, String) {
        let c = rcgen::generate_simple_self_signed(vec!["me".to_string()]).unwrap();
        (c.cert.pem(), c.signing_key.serialize_pem())
    }

    #[test]
    fn client_cert_from_pem() {
        let (cert, key) = generated();
        // Either order.
        assert!(ClientCert::from_pem(format!("{cert}{key}").as_bytes()).is_ok());
        assert!(ClientCert::from_pem(format!("{key}{cert}").as_bytes()).is_ok());
        let err = ClientCert::from_pem(cert.as_bytes()).unwrap_err();
        assert!(err.to_string().contains("private key"), "{err}");
        let err = ClientCert::from_pem(key.as_bytes()).unwrap_err();
        assert!(err.to_string().contains("no certificate"), "{err}");
        // Someone else's key.
        let (_, other) = generated();
        assert!(ClientCert::from_pem(format!("{cert}{other}").as_bytes()).is_err());
        let with = client_config(
            false,
            Some(&ClientCert::from_pem(format!("{cert}{key}").as_bytes()).unwrap()),
        );
        assert!(with.unwrap().client_auth_cert_resolver.has_certs());
        assert!(
            !client_config(false, None)
                .unwrap()
                .client_auth_cert_resolver
                .has_certs()
        );
    }
}
