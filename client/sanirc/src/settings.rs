//! The settings overlay: sections on the left (Identity, Messages, the
//! networks), the selected form on the right, Save / Revert below. Forms come
//! from `sanirc_config::forms`; saving writes `networks.toml` or `settings.toml`
//! (keeping comments) and puts passwords in the credential store.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use sanirc_config::forms::{
    SecretWriter, check_network_name, identity_entry, identity_form, identity_values,
    logging_entry, logging_form, logging_values, messages_entry, messages_form, messages_values,
    network_entry, network_form, network_values, privacy_entry, privacy_form, privacy_values,
    secret_edits,
};
use sanirc_config::{
    Config, NetworkEntry, OsKeyring, Paths, SecretStore, Secrets, edit_networks, edit_settings,
};
use sanirc_forms::Form;

use crate::actions::{
    CloseSettings, FocusNextField, FocusPrevField, NextFormPage, PrevFormPage, SaveSettings,
};
use crate::form::{FormEvent, FormView, button, primary_button};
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
    store: Option<OsKeyring>,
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
        };
        let store = OsKeyring::new().ok();
        let (view, events) = Self::make_view(&section, &config, store.as_ref(), &forms, window, cx);
        Self {
            focus_handle: cx.focus_handle(),
            paths,
            config,
            default_nick,
            store,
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
        store: Option<&OsKeyring>,
        forms: &Forms,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<FormView>, Subscription) {
        let secrets = Secrets::new(store.map(|s| s as &dyn SecretStore), &config.secrets);
        let Forms {
            network: network_form,
            identity: identity_form,
            messages: messages_form,
            logging: logging_form,
            privacy: privacy_form,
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
        let view = cx.new(|cx| FormView::new(form, draft, cx));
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
            self.store.as_ref(),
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
            Section::Identity | Section::Messages | Section::Logging | Section::Privacy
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
                .map(|_| (Section::Identity, Vec::new()))
            }
            Section::Messages => {
                let old = &self.config.settings;
                let (display, input) = messages_entry(&draft, old);
                edit_settings(&paths, |doc| {
                    doc.set_display(&old.display, &display)?;
                    doc.set_input(&old.input, &input)
                })
                .map(|_| (Section::Messages, Vec::new()))
            }
            Section::Logging => {
                let old = &self.config.settings;
                let new = logging_entry(&draft, old);
                edit_settings(&paths, |doc| {
                    doc.set_display(&old.display, &new.display)?;
                    doc.set_buffers(&old.buffers, &new.buffers)?;
                    doc.set_log(&old.log, &new.log)
                })
                .map(|_| (Section::Logging, Vec::new()))
            }
            Section::Privacy => {
                let old = &self.config.settings;
                let (ctcp, flood) = privacy_entry(&draft, old);
                edit_settings(&paths, |doc| {
                    doc.set_ctcp(&old.ctcp, &ctcp)?;
                    doc.set_flood(&old.flood, &flood)
                })
                .map(|_| (Section::Privacy, Vec::new()))
            }
            Section::Network(_) | Section::NewNetwork => {
                let old = self
                    .original_name()
                    .and_then(|n| self.config.networks.find(n))
                    .cloned();
                let mut entry = network_entry(&draft);
                entry.log_folder = old.as_ref().and_then(|o| o.log_folder.clone());
                renamed = old
                    .as_ref()
                    .filter(|o| o.name != entry.name)
                    .map(|o| (o.name.clone(), entry.name.clone()));
                edit_networks(&paths, &self.default_nick, |doc| {
                    doc.upsert_network(old.as_ref(), &entry)
                })
                .and_then(|_| {
                    let writer = SecretWriter {
                        store: self.store.as_ref().map(|s| s as &dyn SecretStore),
                        paths: &paths,
                        file: &self.config.secrets,
                    };
                    writer.save(
                        old.as_ref().map(|e| e.name.as_str()),
                        &entry.name,
                        &secret_edits(&draft),
                    )
                })
                .map(|notes| (Section::Network(entry.name.clone()), notes))
            }
        };
        match result {
            Ok((section, notes)) => {
                self.reload(&paths);
                // The form is rebuilt from the saved files; stay on its tab.
                let page = self.view.read(cx).page();
                self.show(section, window, cx);
                self.view.update(cx, |v, cx| v.show_page(page, window, cx));
                let mut message = "Saved.".to_string();
                for note in notes {
                    message.push(' ');
                    message.push_str(&note);
                }
                self.status = Some(Status::Ok(message));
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
        let result = edit_networks(&paths, &self.default_nick, |doc| {
            doc.remove_network(&name).map(|_| ())
        })
        .and_then(|_| {
            SecretWriter {
                store: self.store.as_ref().map(|s| s as &dyn SecretStore),
                paths: &paths,
                file: &self.config.secrets,
            }
            .delete_all(&name)
        });
        match result {
            Ok(()) => {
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
            .when(self.store.is_none(), |d| {
                d.child(
                    div()
                        .px_3()
                        .pb_2()
                        .text_size(px(11.))
                        .text_color(theme::warning())
                        .child("No credential store available: passwords are saved in secrets.toml (plain text)."),
                )
            })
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

    fn title(&self) -> String {
        match &self.section {
            Section::Identity => "Identity".into(),
            Section::Messages => "Messages".into(),
            Section::Logging => "Logging".into(),
            Section::Privacy => "Privacy".into(),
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
                            // The form scrolls itself, below its tabs.
                            .child(div().flex_1().min_h_0().child(self.view.clone()))
                            .child(self.render_footer(cx)),
                    ),
            )
    }
}
