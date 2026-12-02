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
}

#[derive(Clone, Default, Deserialize)]
pub struct NetworkSecrets {
    pub server_password: Option<String>,
    pub sasl_password: Option<String>,
    pub oper_password: Option<String>,
}

impl SecretsFile {
    /// Secrets for a network, matching its name case-insensitively.
    pub fn network(&self, name: &str) -> Option<&NetworkSecrets> {
        self.network
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
    }

    pub fn get(&self, network: &str, kind: SecretKind) -> Option<&str> {
        let s = self.network(network)?;
        match kind {
            SecretKind::SaslPassword => s.sasl_password.as_deref(),
            SecretKind::ServerPassword => s.server_password.as_deref(),
            SecretKind::OperPassword => s.oper_password.as_deref(),
        }
        .filter(|pw| !pw.is_empty())
    }

    /// Every stored password, by network (as written) and kind.
    pub fn entries(&self) -> Vec<(String, SecretKind)> {
        self.network
            .keys()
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
        f.debug_set().entries(self.network.keys()).finish()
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
