//! `secrets.toml`: passwords in plain text, kept out of `networks.toml` so that
//! file can be shared. The plain text password store, and the schema of the
//! encrypted file's contents (`docs/client/configuration/storage.md#secrets`);
//! see `secret_store`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use serde::Deserialize;

use crate::secret_store::SecretKind;

#[derive(Clone, Default, Deserialize)]
pub struct SecretsFile {
    /// Format version (1).
    #[serde(default)]
    pub version: u32,
    /// Keyed by network name.
    #[serde(default)]
    pub network: BTreeMap<String, NetworkSecrets>,
    /// Generated client certificates, keyed by id (`certs.toml`).
    #[serde(default)]
    pub cert: BTreeMap<String, CertSecrets>,
}

#[derive(Clone, Default, Deserialize)]
pub struct NetworkSecrets {
    pub server_password: Option<String>,
    pub sasl_password: Option<String>,
    pub oper_password: Option<String>,
}

#[derive(Clone, Default, Deserialize)]
pub struct CertSecrets {
    /// The certificate and its private key, PEM.
    pub pem: Option<String>,
}

impl SecretsFile {
    /// Secrets for a network, matching its name case-insensitively.
    pub fn network(&self, name: &str) -> Option<&NetworkSecrets> {
        self.network
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
    }

    /// `owner`: the network, or for a client certificate its id.
    pub fn get(&self, owner: &str, kind: SecretKind) -> Option<&str> {
        let value = match kind {
            SecretKind::ClientCert => self
                .cert
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(owner))
                .and_then(|(_, c)| c.pem.as_deref()),
            SecretKind::SaslPassword => self.network(owner)?.sasl_password.as_deref(),
            SecretKind::ServerPassword => self.network(owner)?.server_password.as_deref(),
            SecretKind::OperPassword => self.network(owner)?.oper_password.as_deref(),
        };
        value.filter(|v| !v.is_empty())
    }

    /// Every stored secret, by owner (as written) and kind.
    pub fn entries(&self) -> Vec<(String, SecretKind)> {
        self.network
            .keys()
            .chain(self.cert.keys())
            .flat_map(|name| {
                SecretKind::ALL
                    .into_iter()
                    .filter(|kind| self.get(name, *kind).is_some())
                    .map(|kind| (name.clone(), kind))
            })
            .collect()
    }
}

// Never print secrets, not even in debug output.
impl fmt::Debug for SecretsFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set()
            .entries(self.network.keys().chain(self.cert.keys()))
            .finish()
    }
}

impl fmt::Debug for CertSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CertSecrets")
    }
}

impl fmt::Debug for NetworkSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hide = |o: &Option<String>| o.as_ref().map(|_| "****");
        f.debug_struct("NetworkSecrets")
            .field("server_password", &hide(&self.server_password))
            .field("sasl_password", &hide(&self.sasl_password))
            .field("oper_password", &hide(&self.oper_password))
            .finish()
    }
}

/// On Unix, warn when the secrets file is readable by others.
#[cfg(unix)]
pub(crate) fn permission_warning(path: &Path) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path).ok()?.permissions().mode();
    (mode & 0o077 != 0).then(|| {
        format!(
            "{}: readable by other users (mode {:o}); run `chmod 600` on it",
            path.display(),
            mode & 0o777
        )
    })
}

#[cfg(not(unix))]
pub(crate) fn permission_warning(_path: &Path) -> Option<String> {
    // %APPDATA% is private to the user by default.
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_passwords() {
        let s: SecretsFile = toml::from_str(
            "[network.Libera]\nsasl_password = \"hunter2\"\nserver_password = \"pw\"\n",
        )
        .unwrap();
        let shown = format!("{s:?} {:?}", s.network("libera").unwrap());
        assert!(
            !shown.contains("hunter2") && !shown.contains("\"pw\""),
            "{shown}"
        );
    }
}
