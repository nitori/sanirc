//! User configuration: where it lives, and the files sanirc reads.
//!
//! See `docs/client/configuration/storage.md`. Everything here is plain data plus
//! validation, so it can be tested without a UI.

pub mod certs;
mod channels;
mod edit;
mod encrypted;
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

pub use certs::{CertEntry, CertKind, CertsFile};
pub use channels::{ChannelEntry, ChannelsFile};
pub use edit::{TomlDoc, edit_channels, edit_networks, edit_notify, edit_secrets, edit_settings};
pub use encrypted::{EncryptedStore, KdfCost, NewKey, UnlockError};
pub use networks::{AutoJoin, Identity, Login, NetworkEntry, NetworksFile, Server};
pub use notify::{NotifyEntry, NotifyFile};
pub use secret_store::{
    LOCKED, MemoryStore, OsKeyring, PlainStore, SecretKind, SecretStore, Secrets, delete_moved,
    move_secrets, stored_in,
};
pub use secrets::{NetworkSecrets, SecretsFile};
pub use session::{NetworkSession, Session};
pub use settings::{
    BanType, BufferSettings, CHAT_KEEP_DAYS, CHAT_MAX_SIZE, CTCP_FLOOD_COUNT, CTCP_FLOOD_SECONDS,
    CtcpSettings, DisplaySettings, FloodSettings, InputSettings, IntRange, JoinPartMode,
    LogSettings, NoticeTarget, RAW_KEEP_DAYS, RAW_MAX_SIZE, REPLAY_LINES, ReplyTarget,
    SCROLLBACK_LINES, SecretsSettings, ServerNoticeTarget, SettingsFile, StoreKind, VersionReply,
    settings_template,
};
pub use sts::{StsPolicies, StsPolicy};
pub use template::networks_template;
pub use window::{
    Layout, Pane, Rect, WindowMode, WindowPlacement, WindowState, place as place_window,
};

/// The file beside the executable that turns on portable mode.
pub const PORTABLE_MARKER: &str = "portable.txt";

/// The folder beside the executable that holds a portable copy's data.
pub const PORTABLE_DATA_DIR: &str = "data";

/// sanirc's directory and the files in it.
#[derive(Clone, Debug)]
pub struct Paths {
    pub config_dir: PathBuf,
    /// Logs and history (`docs/client/configuration/storage.md`). The same directory
    /// as the configuration, so everything of sanirc is in one place.
    pub data_dir: PathBuf,
    /// A portable copy: everything lives beside the executable, and nothing
    /// may be written elsewhere (no OS credential store either).
    pub portable: bool,
}

/// A portable copy's data folder can't be used. sanirc then runs with
/// defaults and writes nothing, rather than spreading the user's data over
/// two places.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableError {
    pub dir: PathBuf,
    pub message: String,
}

impl fmt::Display for PortableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PortableError {}

impl Paths {
    /// The first of (`docs/client/configuration/storage.md#locations`):
    /// `override_dir` (`--config-dir`); portable mode, when
    /// [`PORTABLE_MARKER`] sits beside the executable; `$SANIRC_CONFIG_DIR`;
    /// the platform config directory plus `sanirc`. Logs and history live
    /// there too. `Ok(None)` when no directory is known at all.
    pub fn resolve(override_dir: Option<PathBuf>) -> Result<Option<Self>, PortableError> {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        Self::resolve_from(
            override_dir,
            exe_dir.as_deref(),
            std::env::var_os("SANIRC_CONFIG_DIR").map(PathBuf::from),
            dirs::config_dir().map(|d| d.join("sanirc")),
            &std::env::temp_dir(),
        )
    }

    /// [`Self::resolve`] with its inputs given, for tests.
    pub fn resolve_from(
        override_dir: Option<PathBuf>,
        exe_dir: Option<&Path>,
        env_dir: Option<PathBuf>,
        platform_dir: Option<PathBuf>,
        temp_dir: &Path,
    ) -> Result<Option<Self>, PortableError> {
        if let Some(dir) = override_dir {
            return Ok(Some(Self::at(dir)));
        }
        if let Some(exe_dir) = exe_dir.filter(|d| d.join(PORTABLE_MARKER).is_file()) {
            let dir = exe_dir.join(PORTABLE_DATA_DIR);
            check_portable(exe_dir, &dir, temp_dir)?;
            return Ok(Some(Self {
                portable: true,
                ..Self::at(dir)
            }));
        }
        Ok(env_dir.or(platform_dir).map(Self::at))
    }

    /// Configuration and data both in `dir`.
    pub fn at(dir: PathBuf) -> Self {
        Self {
            data_dir: dir.clone(),
            config_dir: dir,
            portable: false,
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

    /// The encrypted password store.
    pub fn secrets_encrypted(&self) -> PathBuf {
        self.config_dir.join("secrets.encrypted.toml")
    }

    pub fn settings(&self) -> PathBuf {
        self.config_dir.join("settings.toml")
    }

    pub fn notify(&self) -> PathBuf {
        self.config_dir.join("notify.toml")
    }

    pub fn channels(&self) -> PathBuf {
        self.config_dir.join("channels.toml")
    }

    /// The client certificate library (`certs`).
    pub fn certs(&self) -> PathBuf {
        self.config_dir.join("certs.toml")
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

/// A portable copy's data folder must be writable and must not be in the
/// temporary folder: opening the archive and starting the program from it
/// runs it from there, and everything would be gone once it closes.
fn check_portable(exe_dir: &Path, dir: &Path, temp_dir: &Path) -> Result<(), PortableError> {
    let fail = |message: String| PortableError {
        dir: dir.to_path_buf(),
        message,
    };
    // Compare canonical forms: Windows may name the temporary folder by its
    // short (8.3) name.
    let canonical = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    if canonical(exe_dir).starts_with(canonical(temp_dir)) {
        return Err(fail(format!(
            "sanirc runs from a temporary folder ({}), probably from inside the archive. \
             Extract the archive first, then start sanirc from the extracted folder.",
            exe_dir.display()
        )));
    }
    let probe = dir.join(".sanirc-write-test");
    std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&probe, b""))
        .and_then(|()| std::fs::remove_file(&probe))
        .map_err(|e| {
            fail(format!(
                "Cannot write to the portable data folder {}: {e}. \
                 Move sanirc to a folder you can write to.",
                dir.display()
            ))
        })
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

/// Like [`write_atomic`], but readable only by the user (mode 0600 on Unix
/// where the file system has permissions; `%APPDATA%` is private on Windows
/// anyway).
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
        // Best effort: FAT and exFAT (USB sticks) have no Unix permissions.
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::PermissionsExt;
            let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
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
    pub channels: ChannelsFile,
    pub certs: CertsFile,
}

impl Config {
    /// What the password store holds secrets for: the networks' names and
    /// the generated client certificates' ids (for moving between stores).
    pub fn secret_owners(&self) -> Vec<String> {
        let networks = self.networks.networks.iter().map(|n| n.name.clone());
        networks
            .chain(self.certs.generated_ids().map(String::from))
            .collect()
    }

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
                // Removable media have no permissions to check.
                if !paths.portable {
                    warnings.extend(secrets::permission_warning(&paths.secrets()));
                }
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
        let channels = match load::<ChannelsFile>(&paths.channels()) {
            Ok(l) => {
                warnings.extend(l.warnings);
                l.value
            }
            Err(e) => {
                errors.push(e);
                ChannelsFile::default()
            }
        };
        let certs = match load::<CertsFile>(&paths.certs()) {
            Ok(l) => {
                warnings.extend(l.warnings);
                l.value
            }
            Err(e) => {
                errors.push(e);
                CertsFile::default()
            }
        };
        (
            Self {
                networks,
                secrets,
                settings,
                notify,
                channels,
                certs,
            },
            warnings,
            errors,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder for one test; `portable` puts the marker in it.
    fn exe_dir(tag: &str, portable: bool) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sanirc-paths-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        if portable {
            std::fs::write(dir.join(PORTABLE_MARKER), "portable").unwrap();
        }
        dir
    }

    /// Stands in for the system's temporary folder, so the test folders
    /// (which are in the real one) don't count as "inside the archive".
    fn no_temp() -> PathBuf {
        PathBuf::from("/sanirc-test-no-such-temp-dir")
    }

    #[test]
    fn precedence() {
        let exe = exe_dir("precedence", true);
        let env = Some(PathBuf::from("/env"));
        let platform = Some(PathBuf::from("/platform"));
        let resolve = |over: Option<&str>, exe: Option<&Path>, env: Option<PathBuf>| {
            Paths::resolve_from(
                over.map(PathBuf::from),
                exe,
                env,
                platform.clone(),
                &no_temp(),
            )
            .unwrap()
            .unwrap()
        };

        let p = resolve(Some("/override"), Some(&exe), env.clone());
        assert_eq!(
            (p.config_dir, p.portable),
            (PathBuf::from("/override"), false)
        );

        // The marker beats the environment variable.
        let p = resolve(None, Some(&exe), env.clone());
        assert_eq!(p.config_dir, exe.join(PORTABLE_DATA_DIR));
        assert_eq!(p.data_dir, exe.join(PORTABLE_DATA_DIR));
        assert!(p.portable);
        assert!(
            exe.join(PORTABLE_DATA_DIR).is_dir(),
            "created by the write check"
        );

        let plain = exe_dir("precedence-plain", false);
        let p = resolve(None, Some(&plain), env);
        assert_eq!((p.config_dir, p.portable), (PathBuf::from("/env"), false));
        let p = resolve(None, Some(&plain), None);
        assert_eq!(p.config_dir, PathBuf::from("/platform"));

        assert!(
            Paths::resolve_from(None, None, None, None, &no_temp())
                .unwrap()
                .is_none()
        );
        let _ = std::fs::remove_dir_all(&exe);
        let _ = std::fs::remove_dir_all(&plain);
    }

    #[test]
    fn portable_inside_the_temporary_folder_is_refused() {
        let exe = exe_dir("in-temp", true);
        let err =
            Paths::resolve_from(None, Some(&exe), None, None, &std::env::temp_dir()).unwrap_err();
        assert!(err.message.contains("Extract the archive"), "{err}");
        assert!(!exe.join(PORTABLE_DATA_DIR).exists(), "nothing written");
        let _ = std::fs::remove_dir_all(&exe);
    }

    #[test]
    fn portable_data_folder_must_be_writable() {
        let exe = exe_dir("unwritable", true);
        // A file where the data folder should be: it can't be created.
        std::fs::write(exe.join(PORTABLE_DATA_DIR), "in the way").unwrap();
        let err = Paths::resolve_from(None, Some(&exe), None, None, &no_temp()).unwrap_err();
        assert_eq!(err.dir, exe.join(PORTABLE_DATA_DIR));
        assert!(err.message.contains("Cannot write"), "{err}");
        let _ = std::fs::remove_dir_all(&exe);
    }
}
