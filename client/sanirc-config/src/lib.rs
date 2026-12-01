//! User configuration: where it lives, and the files sanirc reads.
//!
//! See `docs/client/configuration/storage.md`. Everything here is plain data plus
//! validation, so it can be tested without a UI.

mod edit;
pub mod forms;
mod networks;
mod notify;
mod secret_store;
mod secrets;
mod session;
mod settings;
mod sts;
mod template;
mod window;

use std::fmt;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;

pub use edit::{TomlDoc, edit_networks, edit_notify, edit_secrets, edit_settings};
pub use networks::{AutoJoin, Identity, Login, NetworkEntry, NetworksFile, Server};
pub use notify::{NotifyEntry, NotifyFile};
pub use secret_store::{MemoryStore, OsKeyring, SecretKind, SecretStore, Secrets};
pub use secrets::{NetworkSecrets, SecretsFile};
pub use session::{NetworkSession, Session};
pub use settings::{
    BanType, BufferSettings, CHAT_KEEP_DAYS, CHAT_MAX_SIZE, CTCP_FLOOD_COUNT, CTCP_FLOOD_SECONDS,
    CtcpSettings, DisplaySettings, FloodSettings, InputSettings, IntRange, LogSettings,
    NoticeTarget, RAW_KEEP_DAYS, RAW_MAX_SIZE, REPLAY_LINES, ReplyTarget, SCROLLBACK_LINES,
    ServerNoticeTarget, SettingsFile, VersionReply, settings_template,
};
pub use sts::{StsPolicies, StsPolicy};
pub use template::networks_template;
pub use window::{
    Layout, Pane, Rect, WindowMode, WindowPlacement, WindowState, place as place_window,
};

/// sanirc's directory and the files in it.
#[derive(Clone, Debug)]
pub struct Paths {
    pub config_dir: PathBuf,
    /// Logs and history (`docs/client/configuration/storage.md`). The same directory
    /// as the configuration, so everything of sanirc is in one place.
    pub data_dir: PathBuf,
}

impl Paths {
    /// `override_dir` (e.g. `--config-dir`), else `$SANIRC_CONFIG_DIR`, else the
    /// platform config directory plus `sanirc`. Logs and history live there too.
    pub fn resolve(override_dir: Option<PathBuf>) -> Option<Self> {
        let dir = override_dir
            .or_else(|| std::env::var_os("SANIRC_CONFIG_DIR").map(PathBuf::from))
            .or_else(|| dirs::config_dir().map(|d| d.join("sanirc")))?;
        Some(Self::at(dir))
    }

    /// Configuration and data both in `dir`.
    pub fn at(dir: PathBuf) -> Self {
        Self {
            data_dir: dir.clone(),
            config_dir: dir,
        }
    }

    /// Chat logs, raw logs and the app log.
    pub fn logs_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }

    pub fn session(&self) -> PathBuf {
        self.state_dir().join("session.toml")
    }

    pub fn networks(&self) -> PathBuf {
        self.config_dir.join("networks.toml")
    }

    pub fn secrets(&self) -> PathBuf {
        self.config_dir.join("secrets.toml")
    }

    pub fn settings(&self) -> PathBuf {
        self.config_dir.join("settings.toml")
    }

    pub fn notify(&self) -> PathBuf {
        self.config_dir.join("notify.toml")
    }

    /// Machine-managed state, as opposed to files the user edits.
    pub fn state_dir(&self) -> PathBuf {
        self.config_dir.join("state")
    }

    pub fn sts(&self) -> PathBuf {
        self.state_dir().join("sts.toml")
    }

    pub fn window(&self) -> PathBuf {
        self.state_dir().join("window.toml")
    }
}

/// A file that could not be read or parsed. The file is left untouched.
#[derive(Clone, Debug)]
pub struct ConfigError {
    pub path: PathBuf,
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.message)
    }
}

impl std::error::Error for ConfigError {}

/// A parsed file plus non-fatal problems (unknown keys, …).
#[derive(Clone, Debug, Default)]
pub struct Loaded<T> {
    pub value: T,
    pub warnings: Vec<String>,
}

/// Parse TOML, collecting keys the schema doesn't know as warnings.
pub fn parse<T: DeserializeOwned>(text: &str, path: &Path) -> Result<Loaded<T>, ConfigError> {
    let err = |message: String| ConfigError {
        path: path.to_path_buf(),
        message,
    };
    let de = toml::Deserializer::parse(text).map_err(|e| err(e.to_string()))?;
    let mut unknown = Vec::new();
    let value: T =
        serde_ignored::deserialize(de, |p| unknown.push(p.to_string())).map_err(|e| {
            let mut e: toml::de::Error = e;
            e.set_input(Some(text));
            err(e.to_string())
        })?;
    let warnings = unknown
        .into_iter()
        .map(|key| format!("{}: unknown key `{key}` (not used)", path.display()))
        .collect();
    Ok(Loaded { value, warnings })
}

/// Read and parse a file; a missing file yields the default value.
pub fn load<T: DeserializeOwned + Default>(path: &Path) -> Result<Loaded<T>, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text, path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Loaded::default()),
        Err(e) => Err(ConfigError {
            path: path.to_path_buf(),
            message: e.to_string(),
        }),
    }
}

/// Replace a file atomically: write a temporary file next to it, sync it, then
/// rename it over the target, so a crash never leaves a half-written file.
pub fn write_atomic(path: &Path, contents: &str) -> std::io::Result<()> {
    write_file(path, contents, false)
}

/// Like [`write_atomic`], but readable only by the user (mode 0600 on Unix;
/// `%APPDATA%` is private on Windows anyway).
pub fn write_private(path: &Path, contents: &str) -> std::io::Result<()> {
    write_file(path, contents, true)
}

fn write_file(path: &Path, contents: &str, private: bool) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        #[cfg(not(unix))]
        let _ = private;
        f.write_all(contents.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Write `networks.toml` from the template if it does not exist yet.
/// Returns whether a file was created.
pub fn create_networks_file(paths: &Paths, nick: &str) -> std::io::Result<bool> {
    std::fs::create_dir_all(&paths.config_dir)?;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(paths.networks());
    match file {
        Ok(mut f) => {
            use std::io::Write;
            f.write_all(networks_template(nick).as_bytes())?;
            f.sync_all()?;
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// Everything sanirc reads at startup (and on `/reload`).
#[derive(Clone, Debug, Default)]
pub struct Config {
    pub networks: NetworksFile,
    pub secrets: SecretsFile,
    pub settings: SettingsFile,
    pub notify: NotifyFile,
}

impl Config {
    /// Load all files. Broken files are reported and replaced by defaults in
    /// memory only; problems come back as messages for the user.
    pub fn load(paths: &Paths) -> (Self, Vec<String>, Vec<ConfigError>) {
        let mut warnings = Vec::new();
        let mut errors = Vec::new();
        let networks = match load::<NetworksFile>(&paths.networks()) {
            Ok(l) => {
                warnings.extend(l.warnings);
                warnings.extend(
                    l.value
                        .validate()
                        .into_iter()
                        .map(|w| format!("{}: {w}", paths.networks().display())),
                );
                l.value
            }
            Err(e) => {
                errors.push(e);
                NetworksFile::default()
            }
        };
        let secrets = match load::<SecretsFile>(&paths.secrets()) {
            Ok(l) => {
                warnings.extend(l.warnings);
                warnings.extend(secrets::permission_warning(&paths.secrets()));
                l.value
            }
            Err(e) => {
                errors.push(e);
                SecretsFile::default()
            }
        };
        let settings = match load::<SettingsFile>(&paths.settings()) {
            Ok(l) => {
                warnings.extend(l.warnings);
                warnings.extend(
                    l.value
                        .validate()
                        .into_iter()
                        .map(|w| format!("{}: {w}", paths.settings().display())),
                );
                l.value
            }
            Err(e) => {
                errors.push(e);
                SettingsFile::default()
            }
        };
        let notify = match load::<NotifyFile>(&paths.notify()) {
            Ok(l) => {
                warnings.extend(l.warnings);
                l.value
            }
            Err(e) => {
                errors.push(e);
                NotifyFile::default()
            }
        };
        (
            Self {
                networks,
                secrets,
                settings,
                notify,
            },
            warnings,
            errors,
        )
    }
}
