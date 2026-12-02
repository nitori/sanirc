//! The settings overlay: sections on the left (Identity, Messages, …,
//! Passwords, the networks), the selected form on the right, Save / Revert
//! below. Forms come from `sanirc_config::forms`; saving writes
//! `networks.toml` or `settings.toml` (keeping comments) and puts passwords in
//! the password store, which Passwords chooses (and moving them is up to
//! `passwords`).

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use sanirc_config::forms::{
    SecretWriter, check_network_name, identity_entry, identity_form, identity_values,
    logging_entry, logging_form, logging_values, messages_entry, messages_form, messages_values,
    network_entry, network_form, network_values, passwords_entry, passwords_form, passwords_values,
    privacy_entry, privacy_form, privacy_values, secret_edits,
};
use sanirc_config::{
    Config, NetworkEntry, Paths, StoreKind, edit_channels, edit_networks, edit_settings,
};
use sanirc_forms::Form;

use crate::actions::{
    CloseSettings, FocusNextField, FocusPrevField, NextFormPage, PrevFormPage, SaveSettings,
};
use crate::form::{FormEvent, FormView, button, primary_button};
use crate::passwords::{MoveResult, PasswordEvent, PasswordStore};
use crate::theme;

pub enum SettingsEvent {
    /// The user closed the panel.
    Close,
    /// Configuration files changed on disk.
    Saved,
    /// A network got a new name (sent before `Saved`).
    NetworkRenamed { old: String, new: String },
}

impl EventEmitter<SettingsEvent> for SettingsPanel {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Section {
    Identity,
    /// Where notices and command replies go (`settings.toml`).
    Messages,
    /// Chat logs, history and replay, the raw log (`settings.toml`).
    Logging,
    /// CTCP answers and flood limits (`settings.toml`).
    Privacy,
    /// Where passwords are kept (`[secrets]` in `settings.toml`).
    Passwords,
    /// An existing network, by name.
    Network(String),
    NewNetwork,
}

/// What to do once unsaved changes are saved or discarded.
#[derive(Clone)]
enum After {
    Show(Section),
    Close,
}

enum Prompt {
    Unsaved(After),
    Delete,
}

enum Status {
    Ok(String),
    Error(String),
}

pub struct SettingsPanel {
    focus_handle: FocusHandle,
    paths: Option<Paths>,
    /// The files as last read from disk.
    config: Config,
    default_nick: String,
    passwords: Entity<PasswordStore>,
    _password_events: Subscription,
    forms: Forms,
    section: Section,
    view: Entity<FormView>,
    _view_events: Subscription,
    prompt: Option<Prompt>,
    status: Option<Status>,
}

/// The settings forms, loaded once.
struct Forms {
    network: Rc<Form>,
    identity: Rc<Form>,
    messages: Rc<Form>,
    logging: Rc<Form>,
    privacy: Rc<Form>,
    passwords: Rc<Form>,
}

/// A built-in layout is checked by a unit test; failing at runtime is a bug.
fn built_in(form: Result<Form, Vec<sanirc_forms::Finding>>) -> Rc<Form> {
    match form {
        Ok(form) => Rc::new(form),
        Err(findings) => {
            let list: Vec<String> = findings.iter().map(ToString::to_string).collect();
            panic!("broken built-in form layout:\n{}", list.join("\n"));
        }
    }
}

impl SettingsPanel {
    pub fn new(
        paths: Option<Paths>,
        config: Config,
        default_nick: String,
        passwords: Entity<PasswordStore>,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let forms = Forms {
            network: built_in(network_form()),
            identity: built_in(identity_form()),
            messages: built_in(messages_form()),
            logging: built_in(logging_form()),
            privacy: built_in(privacy_form()),
            passwords: built_in(passwords_form()),
        };
        let (view, events) = Self::make_view(&section, &config, &passwords, &forms, window, cx);
        // Unlocking, locking or moving changes what the forms show: rebuild
        // the page unless it has unsaved edits.
        let password_events = cx.subscribe_in(
            &passwords,
            window,
            |this, _, _: &PasswordEvent, window, cx| {
                if !this.view.read(cx).is_dirty() {
                    let page = this.view.read(cx).page();
                    this.show(this.section.clone(), window, cx);
                    this.view.update(cx, |v, cx| v.show_page(page, window, cx));
                }
                cx.notify();
            },
        );
        Self {
            focus_handle: cx.focus_handle(),
            paths,
            config,
            default_nick,
            passwords,
            _password_events: password_events,
            forms,
            section,
            view,
            _view_events: events,
            prompt: None,
            status: None,
        }
    }

    /// Build the form for a section from the files on disk.
    fn make_view(
        section: &Section,
        config: &Config,
        passwords: &Entity<PasswordStore>,
        forms: &Forms,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<FormView>, Subscription) {
        let store = passwords.read(cx);
        let secrets = store.secrets();
        let locked = store.is_locked();
        let Forms {
            network: network_form,
            identity: identity_form,
            messages: messages_form,
            logging: logging_form,
            privacy: privacy_form,
            passwords: passwords_form,
        } = forms;
        let (form, draft) = match section {
            Section::Identity => (
                identity_form.clone(),
                identity_form.draft(identity_values(&config.networks.identity)),
            ),
            Section::Messages => (
                messages_form.clone(),
                messages_form.draft(messages_values(&config.settings)),
            ),
            Section::Logging => (
                logging_form.clone(),
                logging_form.draft(logging_values(&config.settings)),
            ),
            Section::Privacy => (
                privacy_form.clone(),
                privacy_form.draft(privacy_values(&config.settings)),
            ),
            Section::Passwords => (
                passwords_form.clone(),
                passwords_form.draft(passwords_values(store.kind())),
            ),
            Section::Network(name) => {
                let entry = config
                    .networks
                    .find(name)
                    .cloned()
                    .unwrap_or_else(|| NetworkEntry::new(name.clone()));
                (
                    network_form.clone(),
                    network_form.draft(network_values(&entry, &secrets)),
                )
            }
            Section::NewNetwork => {
                let mut draft =
                    network_form.draft(network_values(&NetworkEntry::new(""), &secrets));
                // Start with one empty server row; that alone isn't a change.
                if let Some(def) = network_form.contract.field("servers") {
                    draft.add_record(def);
                }
                draft.mark_saved();
                (network_form.clone(), draft)
            }
        };
        let view = cx.new(|cx| {
            let mut view = FormView::new(form, draft, cx);
            // Password fields can't tell whether anything is stored.
            view.set_secrets_locked(locked);
            view
        });
        let events = cx.subscribe_in(&view, window, |this, _, ev: &FormEvent, _, cx| match ev {
            FormEvent::Changed => {
                this.status = None;
                this.check_name(cx);
                cx.notify();
            }
        });
        // Focus the first field once it exists.
        cx.on_next_frame(window, |this, window, cx| {
            let handle = this.view.read(cx).initial_focus(cx);
            window.focus(&handle);
        });
        (view, events)
    }

    fn show(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        let (view, events) = Self::make_view(
            &section,
            &self.config,
            &self.passwords,
            &self.forms,
            window,
            cx,
        );
        self.section = section;
        self.view = view;
        self._view_events = events;
        self.prompt = None;
        cx.notify();
    }

    /// Go somewhere else, asking first if there are unsaved changes.
    pub fn go(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        if section != self.section {
            self.request(After::Show(section), window, cx);
        }
    }

    pub fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request(After::Close, window, cx);
    }

    fn request(&mut self, after: After, window: &mut Window, cx: &mut Context<Self>) {
        if self.view.read(cx).is_dirty() {
            self.prompt = Some(Prompt::Unsaved(after));
            cx.notify();
        } else {
            self.finish(after, window, cx);
        }
    }

    fn finish(&mut self, after: After, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt = None;
        match after {
            After::Show(section) => {
                self.status = None;
                self.show(section, window, cx);
            }
            After::Close => cx.emit(SettingsEvent::Close),
        }
    }

    /// The network's name as stored, before this edit.
    fn original_name(&self) -> Option<&str> {
        match &self.section {
            Section::Network(name) => Some(name),
            _ => None,
        }
    }

    /// Network names must be unique; only the panel knows the others.
    fn check_name(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.section,
            Section::Identity
                | Section::Messages
                | Section::Logging
                | Section::Privacy
                | Section::Passwords
        ) {
            return;
        }
        let name = self.view.read(cx).draft().get("name").as_str().to_string();
        let original = self.original_name().map(str::to_lowercase);
        let others = self
            .config
            .networks
            .networks
            .iter()
            .map(|n| n.name.as_str())
            .filter(|n| Some(n.to_lowercase()) != original);
        let problem = check_network_name(&name, others);
        self.view
            .update(cx, |v, cx| v.set_extra_error("name", problem, cx));
    }

    /// Validate and write the current form. Returns whether it was saved.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(paths) = self.paths.clone() else {
            self.status = Some(Status::Error(
                "No configuration directory, so nothing can be saved. Set SANIRC_CONFIG_DIR."
                    .into(),
            ));
            cx.notify();
            return false;
        };
        self.check_name(cx);
        if !self.view.read(cx).errors().is_empty() {
            self.view.update(cx, |v, cx| v.show_errors(cx));
            self.status = Some(Status::Error("Some fields need attention.".into()));
            cx.notify();
            return false;
        }
        let mut draft = self.view.read(cx).draft().clone();
        self.view.read(cx).form().apply_hidden_values(&mut draft);

        // A network's (old, new) name, if this save renames it.
        let mut renamed = None;
        let result = match &self.section {
            Section::Identity => {
                let old = self.config.networks.identity.clone();
                let new = identity_entry(&draft);
                edit_networks(&paths, &self.default_nick, |doc| {
                    doc.set_identity(&old, &new)
                })
                .map(|_| Section::Identity)
            }
            Section::Messages => {
                let old = &self.config.settings;
                let (display, input) = messages_entry(&draft, old);
                edit_settings(&paths, |doc| {
                    doc.set_display(&old.display, &display)?;
                    doc.set_input(&old.input, &input)
                })
                .map(|_| Section::Messages)
            }
            Section::Logging => {
                let old = &self.config.settings;
                let new = logging_entry(&draft, old);
                edit_settings(&paths, |doc| {
                    doc.set_display(&old.display, &new.display)?;
                    doc.set_buffers(&old.buffers, &new.buffers)?;
                    doc.set_log(&old.log, &new.log)
                })
                .map(|_| Section::Logging)
            }
            Section::Privacy => {
                let old = &self.config.settings;
                let (ctcp, flood) = privacy_entry(&draft, old);
                edit_settings(&paths, |doc| {
                    doc.set_ctcp(&old.ctcp, &ctcp)?;
                    doc.set_flood(&old.flood, &flood)
                })
                .map(|_| Section::Privacy)
            }
            Section::Passwords => {
                let Some(to) = passwords_entry(&draft) else {
                    return false;
                };
                let store = self.passwords.read(cx);
                if to == store.kind() {
                    self.passwords.update(cx, |p, _| p.pin_setting());
                    Ok(Section::Passwords)
                } else if let (StoreKind::Keyring, Err(why)) = (to, store.keyring()) {
                    Err(format!("The system keyring can't be used: {why}."))
                } else {
                    self.start_move(to, cx);
                    return false;
                }
            }
            Section::Network(_) | Section::NewNetwork => {
                let old = self
                    .original_name()
                    .and_then(|n| self.config.networks.find(n))
                    .cloned();
                let mut entry = network_entry(&draft);
                entry.log_folder = old.as_ref().and_then(|o| o.log_folder.clone());
                let old_name = old.as_ref().map(|e| e.name.clone());
                let edits = secret_edits(&draft);
                let renaming = old_name
                    .as_deref()
                    .is_some_and(|o| !o.eq_ignore_ascii_case(&entry.name));
                let store = self.passwords.read(cx);
                let writer = store.writer();
                // A rename takes the passwords along, which needs them unlocked.
                let needs_store =
                    SecretWriter::touches_store(old_name.as_deref(), &entry.name, &edits)
                        || (renaming && store.is_locked());
                if needs_store && writer.is_none() {
                    // Unlock (or set the first master password), then save again.
                    self.when_writable(
                        |this, window, cx| {
                            this.save(window, cx);
                        },
                        cx,
                    );
                    return false;
                }
                if needs_store {
                    self.passwords.update(cx, |p, _| p.pin_setting());
                }
                renamed = old
                    .as_ref()
                    .filter(|o| o.name != entry.name)
                    .map(|o| (o.name.clone(), entry.name.clone()));
                edit_networks(&paths, &self.default_nick, |doc| {
                    doc.upsert_network(old.as_ref(), &entry)
                })
                .and_then(|_| match &writer {
                    Some(store) => SecretWriter { store: &**store }.save(
                        old_name.as_deref(),
                        &entry.name,
                        &edits,
                    ),
                    None => Ok(()),
                })
                .map(|()| Section::Network(entry.name.clone()))
            }
        };
        match result {
            Ok(section) => {
                self.reload(&paths);
                // The form is rebuilt from the saved files; stay on its tab.
                let page = self.view.read(cx).page();
                self.show(section, window, cx);
                self.view.update(cx, |v, cx| v.show_page(page, window, cx));
                self.status = Some(Status::Ok("Saved.".into()));
                if let Some((old, new)) = renamed {
                    cx.emit(SettingsEvent::NetworkRenamed { old, new });
                }
                cx.emit(SettingsEvent::Saved);
                cx.notify();
                true
            }
            Err(e) => {
                self.status = Some(Status::Error(e));
                cx.notify();
                false
            }
        }
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(paths), Section::Network(name)) = (self.paths.clone(), self.section.clone())
        else {
            return;
        };
        let store = self.passwords.read(cx);
        let writer = store.writer();
        if writer.is_none() && store.is_locked() {
            // Its passwords go too: unlock first, then delete.
            self.prompt = None;
            self.when_writable(|this, window, cx| this.delete(window, cx), cx);
            return;
        }
        let result = edit_networks(&paths, &self.default_nick, |doc| {
            doc.remove_network(&name).map(|_| ())
        })
        .and_then(|_| match &writer {
            Some(store) => SecretWriter { store: &**store }.delete_all(&name),
            None => Ok(()),
        });
        match result {
            Ok(()) => {
                // Its channels' options go too; the network is gone either way.
                if paths.channels().exists()
                    && let Err(e) = edit_channels(&paths, |doc| doc.remove_channels_network(&name))
                {
                    log::warn!("cannot remove {name} from channels.toml: {e}");
                }
                self.reload(&paths);
                self.show(Section::Identity, window, cx);
                self.status = Some(Status::Ok(format!("Deleted {name}.")));
                cx.emit(SettingsEvent::Saved);
            }
            Err(e) => self.status = Some(Status::Error(e)),
        }
        self.prompt = None;
        cx.notify();
    }

    /// Make the password store writable (unlock it, or set the first master
    /// password), then run `f` on the panel.
    fn when_writable(
        &mut self,
        f: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let panel = cx.weak_entity();
        self.passwords.update(cx, |p, cx| {
            p.with_writable(
                Box::new(move |window, cx| {
                    let _ = panel.update(cx, |this, cx| f(this, window, cx));
                }),
                cx,
            )
        });
    }

    /// Move the passwords to another store (Save on the Passwords page).
    fn start_move(&mut self, to: StoreKind, cx: &mut Context<Self>) {
        let networks = self
            .config
            .networks
            .networks
            .iter()
            .map(|n| n.name.clone())
            .collect();
        let panel = cx.weak_entity();
        self.passwords.update(cx, |p, cx| {
            p.move_to(
                to,
                networks,
                move |result, window, cx| {
                    let _ = panel.update(cx, |this, cx| this.moved(result, window, cx));
                },
                cx,
            )
        });
    }

    fn moved(&mut self, result: MoveResult, window: &mut Window, cx: &mut Context<Self>) {
        match result {
            MoveResult::Moved(message) => {
                if let Some(paths) = self.paths.clone() {
                    self.reload(&paths);
                }
                self.show(Section::Passwords, window, cx);
                self.status = Some(Status::Ok(message));
                cx.emit(SettingsEvent::Saved);
            }
            MoveResult::Cancelled => self.status = None,
            MoveResult::Failed(e) => {
                self.status = Some(Status::Error(format!("The passwords were not moved: {e}")));
            }
        }
        cx.notify();
    }

    fn reload(&mut self, paths: &Paths) {
        let (config, _warnings, errors) = Config::load(paths);
        if let Some(e) = errors.first() {
            self.status = Some(Status::Error(e.to_string()));
        }
        self.config = config;
    }

    // ------------------------------------------------------------ render

    fn nav_item(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        section: Section,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let selected = self.section == section;
        div()
            .id(gpui::ElementId::Name(id.into()))
            .px_3()
            .py(px(3.))
            .mx_1()
            .rounded_sm()
            .truncate()
            .cursor_pointer()
            .when(selected, |d| {
                d.bg(theme::selection()).text_color(theme::text())
            })
            .when(!selected, |d| d.text_color(theme::dim()))
            .hover(|s| s.bg(theme::selection()))
            .child(label.into())
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.go(section.clone(), window, cx)
            }))
    }

    fn render_nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let heading = |text: &'static str| {
            div()
                .px_3()
                .pt_3()
                .pb_1()
                .text_size(px(11.))
                .text_color(theme::dim())
                .child(text)
        };
        let networks: Vec<String> = self
            .config
            .networks
            .networks
            .iter()
            .map(|n| n.name.clone())
            .collect();
        div()
            .id("settings-nav")
            .w(px(200.))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(1.))
            .pb_2()
            .bg(theme::background())
            .border_r_1()
            .border_color(theme::border())
            .overflow_y_scroll()
            .child(heading("GENERAL"))
            .child(self.nav_item("nav-identity", "Identity", Section::Identity, cx))
            .child(self.nav_item("nav-messages", "Messages", Section::Messages, cx))
            .child(self.nav_item("nav-logging", "Logging", Section::Logging, cx))
            .child(self.nav_item("nav-privacy", "Privacy", Section::Privacy, cx))
            .child(self.nav_item("nav-passwords", "Passwords", Section::Passwords, cx))
            .child(heading("NETWORKS"))
            .children(networks.into_iter().enumerate().map(|(i, name)| {
                self.nav_item(
                    format!("nav-net-{i}"),
                    name.clone(),
                    Section::Network(name),
                    cx,
                )
            }))
            .child(self.nav_item("nav-new", "+ Add network", Section::NewNetwork, cx))
            // Pushed to the bottom: notes and the way to the files themselves.
            .child(div().flex_1())
            .when(self.paths.is_some(), |d| {
                d.child(
                    div()
                        .id("settings-folder")
                        .mx_3()
                        .text_size(px(11.))
                        .text_color(theme::dim())
                        .cursor_pointer()
                        .hover(|s| s.text_color(theme::link()).underline())
                        .child("Open settings folder")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            let dir = this.paths.as_ref().map(|p| p.config_dir.clone());
                            this.open_folder(dir, cx)
                        })),
                )
                .child(
                    div()
                        .id("logs-folder")
                        .mx_3()
                        .mt_1()
                        .text_size(px(11.))
                        .text_color(theme::dim())
                        .cursor_pointer()
                        .hover(|s| s.text_color(theme::link()).underline())
                        .child("Open logs folder")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            let dir = this.paths.as_ref().map(Paths::logs_dir);
                            this.open_folder(dir, cx)
                        })),
                )
            })
    }

    fn open_folder(&mut self, dir: Option<std::path::PathBuf>, cx: &mut Context<Self>) {
        let Some(dir) = dir else {
            return;
        };
        match std::fs::create_dir_all(&dir) {
            Ok(()) => cx.open_with_system(&dir),
            Err(e) => {
                self.status = Some(Status::Error(format!(
                    "Cannot create {}: {e}",
                    dir.display()
                )));
                cx.notify();
            }
        }
    }

    fn render_prompt(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let prompt = self.prompt.as_ref()?;
        let strip = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .bg(theme::background())
            .border_b_1()
            .border_color(theme::border());
        Some(match prompt {
            Prompt::Unsaved(after) => {
                let (save_after, discard_after) = (after.clone(), after.clone());
                strip
                    .child(
                        div()
                            .flex_1()
                            .text_color(theme::warning())
                            .child("You have unsaved changes."),
                    )
                    .child(primary_button("prompt-save", "Save").on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            if this.save(window, cx) {
                                this.finish(save_after.clone(), window, cx);
                            } else {
                                this.prompt = None;
                            }
                        },
                    )))
                    .child(button("prompt-discard", "Discard").on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            this.finish(discard_after.clone(), window, cx)
                        },
                    )))
                    .child(button("prompt-cancel", "Cancel").on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.prompt = None;
                            cx.notify();
                        },
                    )))
            }
            Prompt::Delete => {
                let name = self.original_name().unwrap_or_default().to_string();
                strip
                    .child(
                        div()
                            .flex_1()
                            .text_color(theme::warning())
                            .child(format!("Delete {name} and its stored passwords?")),
                    )
                    .child(
                        button("prompt-delete", "Delete")
                            .bg(theme::error())
                            .border_color(theme::error())
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.delete(window, cx)
                            })),
                    )
                    .child(button("prompt-cancel", "Cancel").on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.prompt = None;
                            cx.notify();
                        },
                    )))
            }
        })
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dirty = self.view.read(cx).is_dirty();
        let status = self.status.as_ref().map(|s| match s {
            Status::Ok(t) => div().text_color(theme::dim()).child(t.clone()),
            Status::Error(t) => div().text_color(theme::error()).child(t.clone()),
        });
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(theme::border())
            .child(
                primary_button("settings-save", "Save").on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| {
                        this.save(window, cx);
                    },
                )),
            )
            .child(
                button("settings-revert", "Revert")
                    .when(!dirty, |b| b.opacity(0.4))
                    .when(dirty, |b| {
                        b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.view.update(cx, |v, cx| v.revert(cx));
                            this.status = None;
                        }))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .children(status),
            )
            .when(matches!(self.section, Section::Network(_)), |d| {
                d.child(
                    button("settings-delete", "Delete network").on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.prompt = Some(Prompt::Delete);
                            cx.notify();
                        },
                    )),
                )
            })
    }

    /// On the Passwords page: the store in use and what can be done with it.
    /// On a network page while locked: a way to unlock.
    fn render_password_strip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let store = self.passwords.read(cx);
        let (locked, unlocked_encrypted) = (store.is_locked(), store.is_unlocked_encrypted());
        let on_network = matches!(self.section, Section::Network(_) | Section::NewNetwork);
        let text = match &self.section {
            Section::Passwords => store.status(),
            _ if on_network && locked => {
                "The passwords are locked: password fields can't show whether one is stored.".into()
            }
            _ => return None,
        };
        let mut buttons: Vec<AnyElement> = Vec::new();
        let action = |id: &'static str,
                      label: &'static str,
                      f: fn(&mut PasswordStore, &mut Context<PasswordStore>),
                      cx: &mut Context<Self>| {
            button(id, label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.passwords.update(cx, f);
                }))
                .into_any_element()
        };
        if locked {
            buttons.push(action(
                "pw-unlock",
                "Unlock",
                |p, cx| p.request_unlock(None, cx),
                cx,
            ));
        } else if matches!(self.section, Section::Passwords) && unlocked_encrypted {
            buttons.push(action("pw-lock", "Lock now", PasswordStore::lock, cx));
            buttons.push(action(
                "pw-change",
                "Change master password",
                PasswordStore::change_password,
                cx,
            ));
        }
        let warn = on_network || locked;
        Some(
            div()
                .flex_none()
                .mx_6()
                .mb_2()
                .px_3()
                .py_2()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .rounded_sm()
                .border_1()
                .border_color(theme::border())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(warn, |d| d.text_color(theme::warning()))
                        .child(text),
                )
                .children(buttons)
                .into_any_element(),
        )
    }

    fn title(&self) -> String {
        match &self.section {
            Section::Identity => "Identity".into(),
            Section::Messages => "Messages".into(),
            Section::Logging => "Logging".into(),
            Section::Privacy => "Privacy".into(),
            Section::Passwords => "Passwords".into(),
            Section::Network(name) => name.clone(),
            Section::NewNetwork => "New network".into(),
        }
    }
}

impl Focusable for SettingsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("settings")
            .key_context("Settings")
            .track_focus(&self.focus_handle)
            .on_action(
                cx.listener(|this, _: &CloseSettings, window, cx| this.request_close(window, cx)),
            )
            .on_action(cx.listener(|this, _: &SaveSettings, window, cx| {
                this.save(window, cx);
            }))
            .on_action(cx.listener(|_, _: &FocusNextField, window, _| window.focus_next()))
            .on_action(cx.listener(|_, _: &FocusPrevField, window, _| window.focus_prev()))
            .on_action(cx.listener(|this, _: &NextFormPage, window, cx| {
                this.view.update(cx, |v, cx| v.cycle_page(1, window, cx))
            }))
            .on_action(cx.listener(|this, _: &PrevFormPage, window, cx| {
                this.view.update(cx, |v, cx| v.cycle_page(-1, window, cx))
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::panel())
            .text_color(theme::text())
            .border_1()
            .border_color(theme::border())
            .rounded_lg()
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(theme::border())
                    .child(
                        div()
                            .flex_1()
                            .font_weight(gpui::FontWeight::BOLD)
                            .child("Settings"),
                    )
                    .child(
                        div()
                            .id("settings-close")
                            .px_2()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_color(theme::dim())
                            .hover(|s| s.bg(theme::selection()).text_color(theme::text()))
                            .child("✕")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.request_close(window, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_nav(cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .children(self.render_prompt(cx))
                            .child(
                                div()
                                    .flex_none()
                                    .px_6()
                                    .pt_4()
                                    .pb_2()
                                    .text_size(px(18.))
                                    .child(self.title()),
                            )
                            .children(self.render_password_strip(cx))
                            // The form scrolls itself, below its tabs.
                            .child(div().flex_1().min_h_0().child(self.view.clone()))
                            .child(self.render_footer(cx)),
                    ),
            )
    }
}
