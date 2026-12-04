//! The password store in use (`docs/client/configuration/storage.md#secrets`):
//! which of the three it is, whether it is locked, and the dialogs around it:
//! unlocking at start, the first master password, changing it, moving the
//! passwords to another store, and passwords left in a store not in use.
//!
//! The stores themselves are in `sanirc_config`; this holds the one in use
//! and drives the conversations. Deriving a key from a master password is
//! slow on purpose, so it runs on the background executor while the dialog
//! shows that it is working.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::{AnyWindowHandle, App, AsyncApp, Context, Entity, EventEmitter, WeakEntity, Window};
use sanirc_config::{
    EncryptedStore, MemoryStore, NewKey, OsKeyring, Paths, PlainStore, SecretKind, SecretStore,
    Secrets, SecretsSettings, StoreKind, UnlockError, delete_moved, edit_settings, move_secrets,
    stored_in,
};
use zeroize::Zeroizing;

use crate::dialog::{DialogHost, DialogSpec, Outcome, Then};

/// A continuation that needs the store and a window.
pub type Step = Box<dyn FnOnce(&mut PasswordStore, &mut Window, &mut Context<PasswordStore>)>;

/// Called with an unlocked encrypted store; may continue with a step.
type OnStore = Box<
    dyn FnMut(
        EncryptedStore,
        &mut PasswordStore,
        &mut Context<PasswordStore>,
    ) -> Result<Option<Step>, String>,
>;

/// Called with a key derived from a new master password.
type OnKey = Box<
    dyn FnMut(
        NewKey,
        &mut PasswordStore,
        &mut Context<PasswordStore>,
    ) -> Result<Option<Step>, String>,
>;

pub enum PasswordEvent {
    /// The encrypted store was unlocked: waiting networks can connect.
    Unlocked,
    /// The store in use or its state changed (moved, locked, created).
    Changed,
}

/// How moving the passwords to another store ended.
pub enum MoveResult {
    Moved(String),
    Cancelled,
    Failed(String),
}

type MoveDone = Box<dyn FnOnce(MoveResult, &mut Window, &mut App)>;

enum State {
    /// Readable and writable.
    Ready(Rc<dyn SecretStore>),
    /// The encrypted store, without a file yet: nothing stored. Writing
    /// first sets the master password.
    NotCreated,
    /// The encrypted store, not unlocked.
    Locked,
    /// The store can't be used (no keyring, unreadable file): reads report why.
    Unavailable(Rc<dyn SecretStore>),
}

/// A store that can't be reached: every access reports why.
struct Broken(String);

impl SecretStore for Broken {
    fn get(&self, _: &str, _: SecretKind) -> Result<Option<String>, String> {
        Err(self.0.clone())
    }
    fn set(&self, _: &str, _: SecretKind, _: &str) -> Result<(), String> {
        Err(self.0.clone())
    }
    fn delete(&self, _: &str, _: SecretKind) -> Result<(), String> {
        Err(self.0.clone())
    }
}

/// A move in progress: what is known so far. Each missing piece is asked
/// for in a dialog, which then continues with [`PasswordStore::move_step`].
struct MoveJob {
    to: StoreKind,
    networks: Vec<String>,
    confirmed: bool,
    plain_confirmed: bool,
    source: Option<Rc<dyn SecretStore>>,
    dest: Option<Rc<dyn SecretStore>>,
    /// The destination when it is the encrypted store (kept typed, for
    /// changing its master password later).
    dest_encrypted: Option<Rc<EncryptedStore>>,
    done: MoveDone,
}

impl MoveJob {
    fn destination(&self) -> Option<Rc<dyn SecretStore>> {
        self.dest.clone().or_else(|| {
            self.dest_encrypted
                .clone()
                .map(|s| s as Rc<dyn SecretStore>)
        })
    }
}

/// A move waiting on a dialog's answer, which continues it or reports it
/// cancelled. Shared by a dialog's handlers, which may run more than once.
#[derive(Clone)]
struct Slot(Rc<RefCell<Option<MoveJob>>>);

impl Slot {
    fn new(job: MoveJob) -> Self {
        Self(Rc::new(RefCell::new(Some(job))))
    }

    /// Continue the move with `update` applied (`None` once taken).
    fn next(&self, update: impl FnOnce(&mut MoveJob)) -> Option<Step> {
        let mut job = self.0.borrow_mut().take()?;
        update(&mut job);
        Some(Box::new(move |p, window, cx| p.move_step(job, window, cx)))
    }

    /// Report the move cancelled.
    fn cancel_step(&self) -> Step {
        let slot = self.clone();
        Box::new(move |p, _, cx| {
            if let Some(job) = slot.0.borrow_mut().take() {
                p.report_move(job.done, MoveResult::Cancelled, cx);
            }
        })
    }

    /// A confirmation's answer: go on, or cancel.
    fn answer(
        &self,
        this: &WeakEntity<PasswordStore>,
        yes: bool,
        update: impl FnOnce(&mut MoveJob),
    ) -> Outcome {
        let step = if yes {
            self.next(update)
        } else {
            Some(self.cancel_step())
        };
        close_then(this, step)
    }
}

pub struct PasswordStore {
    paths: Option<Paths>,
    /// `[secrets] store` as in `settings.toml`.
    setting: Option<StoreKind>,
    kind: StoreKind,
    /// Whether the keyring can be used, and if not, why.
    keyring: Result<(), String>,
    state: State,
    /// The unlocked encrypted store, when that is the one in use (for
    /// changing its master password).
    encrypted: Option<Rc<EncryptedStore>>,
    /// Read through while nothing is stored yet.
    empty: Rc<MemoryStore>,
    dialogs: Entity<DialogHost>,
    window: AnyWindowHandle,
}

impl EventEmitter<PasswordEvent> for PasswordStore {}

impl PasswordStore {
    pub fn new(dialogs: Entity<DialogHost>, window: AnyWindowHandle) -> Self {
        let empty = Rc::new(MemoryStore::default());
        Self {
            paths: None,
            setting: None,
            kind: StoreKind::Encrypted,
            keyring: Err("not checked".into()),
            state: State::Ready(empty.clone()),
            encrypted: None,
            empty,
            dialogs,
            window,
        }
    }

    /// Open the store `settings.toml` names (or the default) in `paths`.
    pub fn configure(
        &mut self,
        paths: Option<Paths>,
        setting: Option<StoreKind>,
        cx: &mut Context<Self>,
    ) {
        self.keyring = match &paths {
            Some(p) if p.portable => Err("a portable copy doesn't use the system keyring".into()),
            _ => OsKeyring::new().map(|_| ()),
        };
        self.setting = setting;
        self.kind = StoreKind::effective(
            setting,
            paths.as_ref().is_some_and(|p| p.portable),
            self.keyring.is_ok(),
        );
        self.paths = paths;
        self.encrypted = None;
        self.state = self.open_state(self.kind);
        cx.emit(PasswordEvent::Changed);
        cx.notify();
    }

    fn open_state(&self, kind: StoreKind) -> State {
        let Some(paths) = &self.paths else {
            // Nowhere to save anything: passwords live for this session only.
            return State::Ready(Rc::new(MemoryStore::default()));
        };
        let broken = |e: String| State::Unavailable(Rc::new(Broken(e)));
        match kind {
            StoreKind::Keyring => match OsKeyring::new() {
                Ok(store) if self.keyring.is_ok() => State::Ready(Rc::new(store)),
                Ok(_) => broken(self.keyring.clone().unwrap_err()),
                Err(e) => broken(format!("the system keyring isn't available ({e})")),
            },
            StoreKind::Plain => match PlainStore::open(paths) {
                Ok(store) => State::Ready(Rc::new(store)),
                Err(e) => broken(e),
            },
            StoreKind::Encrypted => {
                if paths.secrets_encrypted().exists() {
                    State::Locked
                } else {
                    State::NotCreated
                }
            }
        }
    }

    // ------------------------------------------------------------- state

    pub fn kind(&self) -> StoreKind {
        self.kind
    }

    /// Where dialogs about passwords (and certificates) are shown.
    pub fn dialogs(&self) -> Entity<DialogHost> {
        self.dialogs.clone()
    }

    /// `[secrets] store` as last read or written.
    pub fn setting(&self) -> Option<StoreKind> {
        self.setting
    }

    /// `Err` with the reason when the keyring can't be used.
    pub fn keyring(&self) -> Result<(), &str> {
        self.keyring.as_ref().map(|_| ()).map_err(String::as_str)
    }

    pub fn is_locked(&self) -> bool {
        matches!(self.state, State::Locked)
    }

    /// Passwords as connections and forms see them (none while locked).
    pub fn secrets(&self) -> Secrets<'_> {
        Secrets::new(match &self.state {
            State::Ready(s) | State::Unavailable(s) => Some(&**s),
            State::NotCreated => Some(&*self.empty),
            State::Locked => None,
        })
    }

    /// The store, if passwords can be written to it right now.
    pub fn writer(&self) -> Option<Rc<dyn SecretStore>> {
        match &self.state {
            State::Ready(s) => Some(s.clone()),
            _ => None,
        }
    }

    /// One line for the Passwords page.
    pub fn status(&self) -> String {
        let count = |s: &Rc<dyn SecretStore>| match s.entries() {
            Some(e) if e.len() == 1 => ", 1 password".to_string(),
            Some(e) => format!(", {} passwords", e.len()),
            None => String::new(),
        };
        let label = self.kind.label();
        match &self.state {
            State::Ready(s) if self.kind == StoreKind::Encrypted => {
                format!("In use: {label}, unlocked{}.", count(s))
            }
            State::Ready(s) => format!("In use: {label}{}.", count(s)),
            State::NotCreated => format!(
                "In use: {label}. No passwords yet; the master password is set with the first one."
            ),
            State::Locked => format!("In use: {label}, locked."),
            State::Unavailable(s) => {
                let why = s
                    .get("", SecretKind::SaslPassword)
                    .err()
                    .unwrap_or_default();
                format!("In use: {label}, but it can't be used: {why}.")
            }
        }
    }

    /// Whether the encrypted store is in use and unlocked.
    pub fn is_unlocked_encrypted(&self) -> bool {
        self.encrypted.is_some() && matches!(self.state, State::Ready(_))
    }

    /// Write the store in effect to `settings.toml` if it isn't there yet,
    /// so it never changes by itself later.
    pub fn pin_setting(&mut self) {
        if self.setting.is_some() {
            return;
        }
        let Some(paths) = &self.paths else {
            return;
        };
        let new = SecretsSettings {
            store: Some(self.kind),
        };
        match edit_settings(paths, |doc| {
            doc.set_secrets(&SecretsSettings::default(), &new)
        }) {
            Ok(_) => self.setting = Some(self.kind),
            Err(e) => log::warn!("cannot record the password store in settings.toml: {e}"),
        }
    }

    fn set_encrypted(&mut self, store: EncryptedStore, cx: &mut Context<Self>) {
        let store = Rc::new(store);
        self.encrypted = Some(store.clone());
        self.state = State::Ready(store);
        cx.emit(PasswordEvent::Unlocked);
        cx.emit(PasswordEvent::Changed);
        cx.notify();
    }

    /// Forget the key: passwords need the master password again.
    pub fn lock(&mut self, cx: &mut Context<Self>) {
        if self.is_unlocked_encrypted() {
            self.encrypted = None;
            self.state = State::Locked;
            cx.emit(PasswordEvent::Changed);
            cx.notify();
        }
    }

    // ----------------------------------------------------------- plumbing

    /// Run `f` with the window, after whatever is updating now.
    fn in_window(&self, cx: &mut Context<Self>, f: Step) {
        let window = self.window;
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = this.update(cx, |p, cx| f(p, window, cx));
            });
        });
    }

    /// Run a caller's continuation once this store's update is over: it may
    /// read the store (rebuilding a settings page does), which would panic
    /// while the store is still being updated.
    fn run_then(&self, then: Then, cx: &mut Context<Self>) {
        let window = self.window;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| then(window, cx));
        });
    }

    /// Report how a move ended, likewise after this update.
    fn report_move(&self, done: MoveDone, result: MoveResult, cx: &mut Context<Self>) {
        self.run_then(Box::new(move |window, cx| done(result, window, cx)), cx);
    }

    fn encrypted_path(&self) -> Option<PathBuf> {
        self.paths.as_ref().map(Paths::secrets_encrypted)
    }

    fn open_dialog(
        &self,
        spec: DialogSpec,
        handler: impl FnMut(&'static str, &[String], &mut Window, &mut App) -> Outcome + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dialogs
            .update(cx, |d, cx| d.open(spec, handler, window, cx));
    }

    fn notice(&self, title: &str, message: String, window: &mut Window, cx: &mut Context<Self>) {
        let title = title.to_string();
        self.dialogs
            .update(cx, |d, cx| d.notice(title, message, window, cx));
    }

    /// Ask for the master password of the file at `path`; `on_store` gets
    /// the unlocked store. Wrong passwords wait a little longer each time.
    #[allow(clippy::too_many_arguments)]
    fn ask_unlock(
        &self,
        title: &str,
        message: &str,
        cancel: &'static str,
        path: PathBuf,
        on_store: OnStore,
        on_cancel: Option<Step>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let on_store = Rc::new(RefCell::new(on_store));
        let mut on_cancel = on_cancel;
        let failures = Rc::new(Cell::new(0u32));
        let spec = DialogSpec::new(title.to_string(), message.to_string())
            .password("Master password")
            .default_button("unlock", "Unlock")
            .cancel_button("cancel", cancel);
        self.open_dialog(
            spec,
            move |id, values, _, cx| {
                if id != "unlock" {
                    return close_then(&this, on_cancel.take());
                }
                let password = Zeroizing::new(values[0].clone());
                if password.is_empty() {
                    return Outcome::Error("Enter the master password.".into());
                }
                let path = path.clone();
                let unlock = cx
                    .background_executor()
                    .spawn(async move { EncryptedStore::unlock(&path, &password) });
                let (this, on_store, failures) = (this.clone(), on_store.clone(), failures.clone());
                Outcome::Busy(cx.spawn(async move |cx: &mut AsyncApp| match unlock.await {
                    Ok(store) => {
                        let step = this
                            .update(cx, |p, cx| (on_store.borrow_mut())(store, p, cx))
                            .map_err(|e| e.to_string())??;
                        Ok(step.map(|s| then(this, s)))
                    }
                    Err(UnlockError::Wrong) => {
                        failures.set(failures.get() + 1);
                        let wait = Duration::from_millis(500 * u64::from(failures.get().min(10)));
                        cx.background_executor().timer(wait).await;
                        Err(UnlockError::Wrong.to_string())
                    }
                    Err(e) => Err(e.to_string()),
                }))
            },
            window,
            cx,
        );
    }

    /// Ask for a new master password, twice; `on_key` gets the derived key.
    fn ask_new_password(
        &self,
        title: &str,
        message: &str,
        on_key: OnKey,
        on_cancel: Option<Step>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let on_key = Rc::new(RefCell::new(on_key));
        let mut on_cancel = on_cancel;
        let spec = DialogSpec::new(title.to_string(), message.to_string())
            .password("New master password")
            .password("Repeat it")
            .default_button("set", "Set master password")
            .cancel_button("cancel", "Cancel");
        self.open_dialog(
            spec,
            move |id, values, _, cx| {
                if id != "set" {
                    return close_then(&this, on_cancel.take());
                }
                let password = Zeroizing::new(values[0].clone());
                if password.is_empty() {
                    return Outcome::Error("Enter a master password.".into());
                }
                if *password != values[1] {
                    return Outcome::Error("The two passwords differ.".into());
                }
                let derive = cx
                    .background_executor()
                    .spawn(async move { NewKey::derive(&password) });
                let (this, on_key) = (this.clone(), on_key.clone());
                Outcome::Busy(cx.spawn(async move |cx: &mut AsyncApp| {
                    let key = derive.await?;
                    let step = this
                        .update(cx, |p, cx| (on_key.borrow_mut())(key, p, cx))
                        .map_err(|e| e.to_string())??;
                    Ok(step.map(|s| then(this, s)))
                }))
            },
            window,
            cx,
        );
    }

    // -------------------------------------------------------------- flows

    /// At start: ask for the master password if the encrypted store is in
    /// use and locked (Skip leaves it locked), then report leftovers.
    pub fn start(&mut self, networks: Vec<String>, cx: &mut Context<Self>) {
        self.in_window(
            cx,
            Box::new(move |p, window, cx| {
                if !p.is_locked() {
                    p.check_leftovers(networks, window, cx);
                    return;
                }
                let Some(path) = p.encrypted_path() else {
                    return;
                };
                let mut networks = Some(networks);
                p.ask_unlock(
                    "Unlock your passwords",
                    "Enter the master password of your encrypted password file. \
                     Skip, and networks that need a password wait until you unlock it \
                     (Settings → Passwords).",
                    "Skip",
                    path,
                    Box::new(move |store, p, cx| {
                        p.set_encrypted(store, cx);
                        let networks = networks.take().unwrap_or_default();
                        Ok(Some(Box::new(move |p, window, cx| {
                            p.check_leftovers(networks, window, cx)
                        })))
                    }),
                    None,
                    window,
                    cx,
                );
            }),
        );
    }

    /// Ask for the master password; `then` runs once unlocked.
    pub fn request_unlock(&mut self, then: Option<Then>, cx: &mut Context<Self>) {
        let mut then = then;
        self.in_window(
            cx,
            Box::new(move |p, window, cx| {
                let Some(path) = p.encrypted_path().filter(|_| p.is_locked()) else {
                    if let Some(then) = then.take() {
                        p.run_then(then, cx);
                    }
                    return;
                };
                p.ask_unlock(
                    "Unlock your passwords",
                    "Enter the master password of your encrypted password file.",
                    "Not now",
                    path,
                    Box::new(move |store, p, cx| {
                        p.set_encrypted(store, cx);
                        Ok(then
                            .take()
                            .map(|then| -> Step { Box::new(move |p, _, cx| p.run_then(then, cx)) }))
                    }),
                    None,
                    window,
                    cx,
                );
            }),
        );
    }

    /// Make the store writable (unlock it, or set the first master
    /// password), record it in `settings.toml`, then run `then`.
    pub fn with_writable(&mut self, then: Then, cx: &mut Context<Self>) {
        self.in_window(
            cx,
            Box::new(move |p, window, cx| match &p.state {
                State::Ready(_) => {
                    p.pin_setting();
                    p.run_then(then, cx);
                }
                State::Locked => {
                    let Some(path) = p.encrypted_path() else {
                        return;
                    };
                    let mut then = Some(then);
                    p.ask_unlock(
                        "Unlock your passwords",
                        "Saving a password needs the master password of your encrypted password file.",
                        "Cancel",
                        path,
                        Box::new(move |store, p, cx| {
                            p.set_encrypted(store, cx);
                            p.pin_setting();
                            Ok(then.take().map(|then| -> Step {
                                Box::new(move |p, _, cx| p.run_then(then, cx))
                            }))
                        }),
                        None,
                        window,
                        cx,
                    );
                }
                State::NotCreated => {
                    let Some(path) = p.encrypted_path() else {
                        return;
                    };
                    let mut then = Some(then);
                    p.ask_new_password(
                        "Set a master password",
                        "Your passwords are kept in a file encrypted with a master password, \
                         asked for when sanirc starts.\n\n\
                         A forgotten master password can't be recovered: you would have to set \
                         the network passwords again.",
                        Box::new(move |key, p, cx| {
                            let store = EncryptedStore::create(&path, key)?;
                            p.set_encrypted(store, cx);
                            p.pin_setting();
                            Ok(then.take().map(|then| -> Step {
                                Box::new(move |p, _, cx| p.run_then(then, cx))
                            }))
                        }),
                        None,
                        window,
                        cx,
                    );
                }
                State::Unavailable(s) => {
                    let why = s.get("", SecretKind::SaslPassword).err().unwrap_or_default();
                    p.notice(
                        "Passwords can't be saved",
                        format!(
                            "The password store in use can't be used: {why}.\n\n\
                             Choose another one in Settings → Passwords."
                        ),
                        window,
                        cx,
                    );
                }
            }),
        );
    }

    /// Change the master password of the unlocked encrypted store: the
    /// current one first, then the new one twice.
    pub fn change_password(&mut self, cx: &mut Context<Self>) {
        self.in_window(
            cx,
            Box::new(|p, window, cx| {
                let (Some(store), Some(path)) = (p.encrypted.clone(), p.encrypted_path()) else {
                    return;
                };
                let spec = DialogSpec::new(
                    "Change the master password",
                    "A forgotten master password can't be recovered.",
                )
                .password("Current master password")
                .password("New master password")
                .password("Repeat the new one")
                .default_button("change", "Change")
                .cancel_button("cancel", "Cancel");
                p.open_dialog(
                    spec,
                    move |id, values, _, cx| {
                        if id != "change" {
                            return Outcome::Close;
                        }
                        let current = Zeroizing::new(values[0].clone());
                        let new = Zeroizing::new(values[1].clone());
                        if new.is_empty() {
                            return Outcome::Error("Enter a new master password.".into());
                        }
                        if *new != values[2] {
                            return Outcome::Error("The two new passwords differ.".into());
                        }
                        let path = path.clone();
                        let work = cx.background_executor().spawn(async move {
                            EncryptedStore::unlock(&path, &current).map_err(|e| e.to_string())?;
                            NewKey::derive(&new)
                        });
                        let store = store.clone();
                        Outcome::Busy(cx.spawn(async move |_: &mut AsyncApp| {
                            store.rekey(work.await?)?;
                            Ok(None)
                        }))
                    },
                    window,
                    cx,
                );
            }),
        );
    }

    /// Move the passwords of `networks` (and whatever the store can list) to
    /// another store, with confirmations
    /// (`docs/client/configuration/storage.md#moving-between-stores`).
    pub fn move_to(
        &mut self,
        to: StoreKind,
        networks: Vec<String>,
        done: impl FnOnce(MoveResult, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let job = MoveJob {
            to,
            networks,
            confirmed: false,
            plain_confirmed: false,
            source: None,
            dest: None,
            dest_encrypted: None,
            done: Box::new(done),
        };
        self.in_window(
            cx,
            Box::new(move |p, window, cx| p.move_step(job, window, cx)),
        );
    }

    /// Ask for the next missing piece of a move, or carry it out.
    fn move_step(&mut self, mut job: MoveJob, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();

        if !job.confirmed {
            let what = match &self.state {
                State::Ready(s) => match stored_in(&**s, &job.networks) {
                    Ok(e) => describe(&e),
                    Err(_) => "Your passwords".into(),
                },
                State::NotCreated => "No passwords (none are stored yet)".into(),
                _ => "Your passwords".into(),
            };
            let message = format!(
                "{what} will be moved from {} to {}.",
                self.kind.label(),
                job.to.label()
            );
            let spec = DialogSpec::new("Move your passwords?", message)
                .default_button("move", "Move")
                .cancel_button("cancel", "Cancel");
            let slot = Slot::new(job);
            self.open_dialog(
                spec,
                move |id, _, _, _| slot.answer(&this, id == "move", |j| j.confirmed = true),
                window,
                cx,
            );
            return;
        }

        if job.to == StoreKind::Plain && !job.plain_confirmed {
            let spec = DialogSpec::new(
                "Keep passwords in plain text?",
                "secrets.toml can be read by anyone who gets hold of the file, also from backups \
                 or a lost USB stick. Use this only if you really want to edit passwords by hand.",
            )
            .destructive_button("plain", "Keep them in plain text")
            .cancel_button("cancel", "Cancel");
            let slot = Slot::new(job);
            self.open_dialog(
                spec,
                move |id, _, _, _| slot.answer(&this, id == "plain", |j| j.plain_confirmed = true),
                window,
                cx,
            );
            return;
        }

        if job.source.is_none() {
            match &self.state {
                State::Ready(s) => job.source = Some(s.clone()),
                // Nothing stored, or nothing reachable: nothing to move.
                State::NotCreated | State::Unavailable(_) => job.source = Some(self.empty.clone()),
                State::Locked => {
                    let Some(path) = self.encrypted_path() else {
                        return;
                    };
                    let slot = Slot::new(job);
                    let cancel = slot.cancel_step();
                    self.ask_unlock(
                        "Unlock your passwords",
                        "Moving your passwords needs the master password of your encrypted password file.",
                        "Cancel",
                        path,
                        Box::new(move |store, p, cx| {
                            p.set_encrypted(store, cx);
                            let source = p.writer();
                            Ok(slot.next(|j| j.source = source.clone()))
                        }),
                        Some(cancel),
                        window,
                        cx,
                    );
                    return;
                }
            }
        }

        // `destination`, not `dest`: an encrypted one is kept in `dest_encrypted`.
        if job.destination().is_none() {
            let Some(paths) = self.paths.clone() else {
                return self.finish_move(job, Err("no configuration directory".into()), cx);
            };
            match job.to {
                StoreKind::Keyring => match OsKeyring::new() {
                    Ok(store) if self.keyring.is_ok() => job.dest = Some(Rc::new(store)),
                    _ => {
                        let why = self.keyring.clone().err().unwrap_or_default();
                        let error = format!("the system keyring isn't available ({why})");
                        return self.finish_move(job, Err(error), cx);
                    }
                },
                StoreKind::Plain => match PlainStore::open(&paths) {
                    Ok(store) => job.dest = Some(Rc::new(store)),
                    Err(e) => return self.finish_move(job, Err(e), cx),
                },
                StoreKind::Encrypted => {
                    let path = paths.secrets_encrypted();
                    let slot = Slot::new(job);
                    let cancel = slot.cancel_step();
                    if path.exists() {
                        self.ask_unlock(
                            "Unlock the encrypted file",
                            "There is an encrypted password file already. Enter its master password \
                             to move your passwords into it.",
                            "Cancel",
                            path,
                            Box::new(move |store, _, _| {
                                let store = Rc::new(store);
                                Ok(slot.next(|j| j.dest_encrypted = Some(store.clone())))
                            }),
                            Some(cancel),
                            window,
                            cx,
                        );
                    } else {
                        self.ask_new_password(
                            "Set a master password",
                            "Your passwords will be kept in a file encrypted with this master password, \
                             asked for when sanirc starts.\n\n\
                             A forgotten master password can't be recovered.",
                            Box::new(move |key, _, _| {
                                let store = Rc::new(EncryptedStore::create(&path, key)?);
                                Ok(slot.next(|j| j.dest_encrypted = Some(store.clone())))
                            }),
                            Some(cancel),
                            window,
                            cx,
                        );
                    }
                    return;
                }
            }
        }

        let Some(source) = job.source.clone() else {
            return;
        };
        let Some(dest) = job.destination() else {
            return;
        };
        let result = self.carry_out_move(&*source, &*dest, &job.networks, job.to);
        self.finish_move(job, result, cx);
    }

    /// Copy, switch the setting, then delete from the old store.
    fn carry_out_move(
        &mut self,
        source: &dyn SecretStore,
        dest: &dyn SecretStore,
        networks: &[String],
        to: StoreKind,
    ) -> Result<String, String> {
        let paths = self.paths.clone().ok_or("no configuration directory")?;
        let moved = move_secrets(source, dest, networks)?;
        let old = SecretsSettings {
            store: self.setting,
        };
        let new = SecretsSettings { store: Some(to) };
        if let Err(e) = edit_settings(&paths, |doc| doc.set_secrets(&old, &new)) {
            let _ = delete_moved(dest, &moved);
            return Err(e);
        }
        self.setting = Some(to);
        let mut message = format!("{} now in {}.", describe(&moved), to.label());
        if let Err(e) = delete_moved(source, &moved) {
            message.push_str(&format!(
                " They couldn't all be removed from {} ({e}); sanirc offers to clean up at the next start.",
                self.kind.label()
            ));
        }
        Ok(message)
    }

    fn finish_move(
        &mut self,
        job: MoveJob,
        result: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        let outcome = match result {
            Ok(message) => {
                self.kind = job.to;
                self.state = match job.destination() {
                    Some(dest) => State::Ready(dest),
                    None => self.open_state(job.to),
                };
                // An encrypted destination comes unlocked.
                self.encrypted = job.dest_encrypted.clone();
                cx.emit(PasswordEvent::Changed);
                cx.notify();
                MoveResult::Moved(message)
            }
            Err(e) => MoveResult::Failed(e),
        };
        self.report_move(job.done, outcome, cx);
    }

    /// Passwords in a store other than the one in use: offer to move them
    /// in, delete them, or ask again next time.
    fn check_leftovers(
        &mut self,
        networks: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(paths) = self.paths.clone() else {
            return;
        };
        let active = self.kind;
        for kind in StoreKind::ALL.into_iter().filter(|k| *k != active) {
            let found: Option<(Option<Rc<dyn SecretStore>>, String)> = match kind {
                StoreKind::Plain => PlainStore::open(&paths).ok().and_then(|s| {
                    let entries = s.entries().unwrap_or_default();
                    (!entries.is_empty())
                        .then(|| (Some(Rc::new(s) as Rc<dyn SecretStore>), describe(&entries)))
                }),
                StoreKind::Keyring if self.keyring.is_ok() => OsKeyring::new().ok().and_then(|s| {
                    let entries = stored_in(&s, &networks).unwrap_or_default();
                    (!entries.is_empty())
                        .then(|| (Some(Rc::new(s) as Rc<dyn SecretStore>), describe(&entries)))
                }),
                StoreKind::Keyring => None,
                StoreKind::Encrypted => paths
                    .secrets_encrypted()
                    .exists()
                    .then(|| (None, "An encrypted password file".to_string())),
            };
            if let Some((store, what)) = found {
                self.offer_leftovers(kind, store, what, networks.clone(), window, cx);
            }
        }
    }

    fn offer_leftovers(
        &mut self,
        kind: StoreKind,
        store: Option<Rc<dyn SecretStore>>,
        what: String,
        networks: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = format!(
            "{what} {} still in {}, which isn't in use. Passwords are kept in {} now.",
            if what.contains("passwords") {
                "are"
            } else {
                "is"
            },
            kind.label(),
            self.kind.label(),
        );
        let spec = DialogSpec::new("Passwords left behind", message)
            .default_button("move", "Move them in")
            .destructive_button("delete", "Delete them")
            .cancel_button("later", "Ask again next time");
        let this = cx.weak_entity();
        self.open_dialog(
            spec,
            move |id, _, _, _| {
                let (store, networks) = (store.clone(), networks.clone());
                let step: Step = match id {
                    "move" => Box::new(move |p, window, cx| {
                        p.move_leftovers_in(kind, store, networks, window, cx)
                    }),
                    "delete" => Box::new(move |p, window, cx| {
                        p.delete_leftovers(kind, store, networks, window, cx)
                    }),
                    _ => return Outcome::Close,
                };
                Outcome::CloseThen(then(this.clone(), step))
            },
            window,
            cx,
        );
    }

    fn move_leftovers_in(
        &mut self,
        kind: StoreKind,
        store: Option<Rc<dyn SecretStore>>,
        networks: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = store else {
            // The old encrypted file: its master password first.
            let Some(path) = self.encrypted_path() else {
                return;
            };
            let mut networks = Some(networks);
            self.ask_unlock(
                "Unlock the old encrypted file",
                "Enter the master password of the encrypted password file to move its passwords in.",
                "Cancel",
                path,
                Box::new(move |old, _, _| {
                    let networks = networks.take().unwrap_or_default();
                    let old: Rc<dyn SecretStore> = Rc::new(old);
                    Ok(Some(Box::new(move |p, window, cx| {
                        p.move_leftovers_in(kind, Some(old), networks, window, cx)
                    })))
                }),
                None,
                window,
                cx,
            );
            return;
        };
        let this = cx.weak_entity();
        let mut networks = Some(networks);
        self.with_writable(
            Box::new(move |window, cx| {
                let networks = networks.take().unwrap_or_default();
                let _ = this.update(cx, |p, cx| {
                    let Some(dest) = p.writer() else {
                        return;
                    };
                    let message = match move_secrets(&*source, &*dest, &networks)
                        .and_then(|moved| delete_moved(&*source, &moved).map(|()| moved))
                    {
                        Ok(moved) => format!(
                            "{} moved from {} into {}.",
                            describe(&moved),
                            kind.label(),
                            p.kind.label()
                        ),
                        Err(e) => format!("Moving the passwords failed: {e}"),
                    };
                    cx.emit(PasswordEvent::Changed);
                    p.notice("Passwords moved", message, window, cx);
                });
            }),
            cx,
        );
    }

    fn delete_leftovers(
        &mut self,
        kind: StoreKind,
        store: Option<Rc<dyn SecretStore>>,
        networks: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = match store {
            Some(store) => stored_in(&*store, &networks).and_then(|e| delete_moved(&*store, &e)),
            None => match self.encrypted_path() {
                Some(path) => {
                    std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))
                }
                None => Ok(()),
            },
        };
        if let Err(e) = result {
            self.notice(
                "Passwords not deleted",
                format!("Deleting the passwords in {} failed: {e}", kind.label()),
                window,
                cx,
            );
        }
    }
}

/// A step as a dialog follow-up.
fn then(this: WeakEntity<PasswordStore>, step: Step) -> Then {
    Box::new(move |window, cx| {
        let _ = this.update(cx, |p, cx| step(p, window, cx));
    })
}

/// Close the dialog, then run `step` if there is one.
fn close_then(this: &WeakEntity<PasswordStore>, step: Option<Step>) -> Outcome {
    match step {
        Some(step) => Outcome::CloseThen(then(this.clone(), step)),
        None => Outcome::Close,
    }
}

/// "3 passwords for 2 networks", "1 password for Libera.Chat", with
/// ", 1 client certificate" after it when there are any.
fn describe(entries: &[(String, SecretKind)]) -> String {
    let (certs, passwords): (Vec<_>, Vec<_>) = entries
        .iter()
        .partition(|(_, kind)| *kind == SecretKind::ClientCert);
    let mut networks: Vec<String> = passwords.iter().map(|(n, _)| n.to_lowercase()).collect();
    networks.sort();
    networks.dedup();
    let text = match (passwords.len(), networks.len()) {
        (0, _) if !certs.is_empty() => String::new(),
        (0, _) => "No passwords".into(),
        (1, _) => format!("1 password for {}", passwords[0].0),
        (n, 1) => format!("{n} passwords for {}", passwords[0].0),
        (n, m) => format!("{n} passwords for {m} networks"),
    };
    let certs = match certs.len() {
        0 => return text,
        1 => "1 client certificate".to_string(),
        n => format!("{n} client certificates"),
    };
    if text.is_empty() {
        certs
    } else {
        format!("{text}, {certs}")
    }
}
