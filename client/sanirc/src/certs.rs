//! Settings → Certificates: the client certificate library (`certs.toml`,
//! `sanirc_config::certs`). Networks pick one in their Login tab; servers
//! know it by its fingerprint (CertFP, SASL EXTERNAL).
//!
//! Generated certificates go into the password store in use, like a
//! password; added files stay where they are. Changes take effect at once
//! (there is nothing to Save here).

use gpui::{
    App, ClickEvent, ClipboardItem, Context, Entity, EventEmitter, PathPromptOptions, Window, div,
    prelude::*,
};
use sanirc_config::certs::{self, fingerprint_colons};
use sanirc_config::{CertEntry, CertKind, CertsFile, Config, Paths, SecretKind};

use crate::dialog::{DialogSpec, Outcome};
use crate::passwords::PasswordStore;
use crate::theme;
use crate::ui::{self, Tone};

pub enum CertsEvent {
    /// `certs.toml` (and maybe the password store) changed on disk.
    Changed,
}

impl EventEmitter<CertsEvent> for CertsPage {}

enum Status {
    Ok(String),
    Error(String),
}

pub struct CertsPage {
    paths: Option<Paths>,
    certs: CertsFile,
    /// (network, its certificate id), to tell which ones are in use.
    uses: Vec<(String, String)>,
    /// Suggested as a new certificate's name.
    nick: String,
    passwords: Entity<PasswordStore>,
    status: Option<Status>,
}

impl CertsPage {
    pub fn new(
        paths: Option<Paths>,
        config: &Config,
        nick: String,
        passwords: Entity<PasswordStore>,
    ) -> Self {
        let uses = config
            .networks
            .networks
            .iter()
            .filter_map(|n| Some((n.name.clone(), n.client_cert.clone()?)))
            .collect();
        Self {
            paths,
            certs: config.certs.clone(),
            uses,
            nick,
            passwords,
            status: None,
        }
    }

    fn users(&self, id: &str) -> Vec<&str> {
        self.uses
            .iter()
            .filter(|(_, c)| c == id)
            .map(|(n, _)| n.as_str())
            .collect()
    }

    /// Write `certs.toml` with `edit` applied; on failure nothing changes.
    fn commit(
        &mut self,
        edit: impl FnOnce(&mut CertsFile) -> Result<(), String>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let paths = self
            .paths
            .as_ref()
            .ok_or("No configuration directory, so nothing can be saved.")?;
        let mut certs = self.certs.clone();
        edit(&mut certs)?;
        certs.save(&paths.certs())?;
        self.certs = certs;
        cx.emit(CertsEvent::Changed);
        Ok(())
    }

    fn report(&mut self, result: Result<String, String>, cx: &mut Context<Self>) {
        self.status = Some(match result {
            Ok(text) => Status::Ok(text),
            Err(text) => Status::Error(text),
        });
        cx.notify();
    }

    fn dialog(
        &self,
        spec: DialogSpec,
        handler: impl FnMut(&'static str, &[String], &mut Window, &mut App) -> Outcome + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialogs = self.passwords.read(cx).dialogs();
        dialogs.update(cx, |d, cx| d.open(spec, handler, window, cx));
    }

    /// Ask for a name, then make a certificate and keep it in the password
    /// store (unlocking it first if needed).
    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let spec = DialogSpec::new(
            "Generate a client certificate",
            "A new key and a self-signed certificate. It is kept in your password store.",
        )
        .text("Name", self.nick.clone())
        .default_button("ok", "Generate")
        .cancel_button("cancel", "Cancel");
        let page = cx.weak_entity();
        self.dialog(
            spec,
            move |button, values, _, _| {
                if button != "ok" {
                    return Outcome::Close;
                }
                let name = values[0].trim().to_string();
                if name.is_empty() {
                    return Outcome::Error("Give it a name.".into());
                }
                let page = page.clone();
                Outcome::CloseThen(Box::new(move |_, cx| {
                    let _ = page.update(cx, |this, cx| this.store_generated(name, cx));
                }))
            },
            window,
            cx,
        );
    }

    fn store_generated(&mut self, name: String, cx: &mut Context<Self>) {
        let page = cx.weak_entity();
        self.passwords.update(cx, |p, cx| {
            p.with_writable(
                Box::new(move |_, cx| {
                    let _ = page.update(cx, |this, cx| {
                        let result = this.add_generated(&name, cx);
                        this.report(result, cx);
                    });
                }),
                cx,
            )
        });
    }

    fn add_generated(&mut self, name: &str, cx: &mut Context<Self>) -> Result<String, String> {
        let store = self
            .passwords
            .read(cx)
            .writer()
            .ok_or("The password store can't be written to.")?;
        let (pem, entry) = certs::generate(name)?;
        store
            .set(&entry.id, SecretKind::ClientCert, &pem)
            .map_err(|e| format!("Couldn't save the certificate: {e}"))?;
        let id = entry.id.clone();
        if let Err(e) = self.commit(|c| c.add(entry), cx) {
            let _ = store.delete(&id, SecretKind::ClientCert);
            return Err(e);
        }
        Ok(format!(
            "Generated {name}. Choose it in a network's Login tab."
        ))
    }

    /// Pick a PEM file (certificate and key) and add it by reference.
    fn add_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Add certificate".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let result = this.add_path(&path, cx);
                this.report(result, cx);
            });
        })
        .detach();
    }

    fn add_path(
        &mut self,
        path: &std::path::Path,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Certificate".into());
        let entry = certs::file_entry(path, &name)?;
        // The key must belong to the certificate: checked as the TLS driver
        // will use it.
        let pem = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        sanirc_net::ClientCert::from_pem(&pem).map_err(|e| format!("{}: {e}", path.display()))?;
        self.commit(|c| c.add(entry), cx)?;
        Ok(format!("Added {name}."))
    }

    fn rename(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.certs.find(&id) else {
            return;
        };
        let spec = DialogSpec::new("Rename certificate", "The name is only shown here.")
            .text("Name", entry.name.clone())
            .default_button("ok", "Rename")
            .cancel_button("cancel", "Cancel");
        let page = cx.weak_entity();
        self.dialog(
            spec,
            move |button, values, _, cx| {
                if button != "ok" {
                    return Outcome::Close;
                }
                let name = values[0].trim().to_string();
                if name.is_empty() {
                    return Outcome::Error("Give it a name.".into());
                }
                let result = page.update(cx, |this, cx| {
                    let result = this.commit(
                        |c| {
                            c.rename(&id, &name);
                            Ok(())
                        },
                        cx,
                    );
                    cx.notify();
                    result
                });
                match result {
                    Ok(Ok(())) | Err(_) => Outcome::Close,
                    Ok(Err(e)) => Outcome::Error(e),
                }
            },
            window,
            cx,
        );
    }

    fn delete(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.certs.find(&id).cloned() else {
            return;
        };
        let users = self.users(&id);
        if !users.is_empty() {
            let text = format!(
                "{} is used by {}. Choose another certificate there first.",
                entry.name,
                users.join(", ")
            );
            return self.report(Err(text), cx);
        }
        let message = match entry.kind {
            CertKind::Generated => format!(
                "Delete {}? Its key is gone for good: servers that know its fingerprint won't \
                 recognise you by it any more.",
                entry.name
            ),
            CertKind::File => format!(
                "Remove {} from the list? The file itself stays where it is.",
                entry.name
            ),
        };
        let spec = DialogSpec::new("Delete certificate", message)
            .destructive_button("delete", "Delete")
            .cancel_button("cancel", "Cancel");
        let page = cx.weak_entity();
        self.dialog(
            spec,
            move |button, _, _, cx| {
                if button == "delete" {
                    let entry = entry.clone();
                    let _ = page.update(cx, |this, cx| this.remove(entry, cx));
                }
                Outcome::Close
            },
            window,
            cx,
        );
    }

    fn remove(&mut self, entry: CertEntry, cx: &mut Context<Self>) {
        if entry.kind == CertKind::File {
            let result = self
                .commit(
                    |c| c.remove(&entry.id).map(drop).ok_or("not found".into()),
                    cx,
                )
                .map(|()| format!("Removed {}.", entry.name));
            return self.report(result, cx);
        }
        // A generated one's PEM is in the password store, which may be locked.
        let page = cx.weak_entity();
        self.passwords.update(cx, |p, cx| {
            p.with_writable(
                Box::new(move |_, cx| {
                    let _ = page.update(cx, |this, cx| {
                        let result = this.remove_generated(&entry, cx);
                        this.report(result, cx);
                    });
                }),
                cx,
            )
        });
    }

    fn remove_generated(
        &mut self,
        entry: &CertEntry,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let store = self
            .passwords
            .read(cx)
            .writer()
            .ok_or("The password store can't be written to.")?;
        self.commit(
            |c| c.remove(&entry.id).map(drop).ok_or("not found".into()),
            cx,
        )?;
        store
            .delete(&entry.id, SecretKind::ClientCert)
            .map_err(|e| format!("Removed from the list, but its key is still stored: {e}"))?;
        let _ = store.discard_if_empty();
        Ok(format!("Deleted {}.", entry.name))
    }

    fn copy(&mut self, fingerprint: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(fingerprint));
        self.report(Ok("Fingerprint copied.".into()), cx);
    }

    fn render_entry(
        &self,
        index: usize,
        entry: &CertEntry,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let kind = match (&entry.kind, &entry.path) {
            (CertKind::Generated, _) => "Generated, in the password store".to_string(),
            (CertKind::File, Some(path)) => format!("File: {}", path.display()),
            (CertKind::File, None) => "File".to_string(),
        };
        let users = self.users(&entry.id);
        let used = if users.is_empty() {
            "Not used by a network".to_string()
        } else {
            format!("Used by {}", users.join(", "))
        };
        let (copy_fp, rename_id, delete_id) = (
            entry.fingerprint.clone(),
            entry.id.clone(),
            entry.id.clone(),
        );
        div()
            .flex()
            .flex_col()
            .gap(ui::TIGHT)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(ui::INLINE)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(entry.name.clone()),
                    )
                    .child(
                        ui::button(("cert-copy", index), "Copy fingerprint").on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| this.copy(copy_fp.clone(), cx),
                        )),
                    )
                    .child(
                        ui::button(("cert-rename", index), "Rename").on_click(cx.listener(
                            move |this, _: &ClickEvent, window, cx| {
                                this.rename(rename_id.clone(), window, cx)
                            },
                        )),
                    )
                    .child(
                        ui::button(("cert-delete", index), "Delete").on_click(cx.listener(
                            move |this, _: &ClickEvent, window, cx| {
                                this.delete(delete_id.clone(), window, cx)
                            },
                        )),
                    ),
            )
            .child(ui::help(fingerprint_colons(&entry.fingerprint)))
            .child(ui::help(format!("{kind} · {used}")))
    }
}

impl Render for CertsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries: Vec<CertEntry> = self.certs.cert.clone();
        let status = self.status.as_ref().map(|s| match s {
            Status::Ok(t) => ui::callout(Tone::Info, t.clone()),
            Status::Error(t) => ui::callout(Tone::Warning, t.clone()),
        });
        div()
            .id("certs-page")
            .size_full()
            .flex()
            .flex_col()
            .gap(ui::ITEM)
            .py(ui::PAGE_Y)
            .overflow_y_scroll()
            .children(status)
            .child(
                div()
                    .px(ui::PAGE_X)
                    .flex()
                    .flex_col()
                    .gap(ui::ITEM)
                    .child(ui::note(
                        "Client certificates identify you to servers by their fingerprint, \
                         without a password. Choose one in a network's Login tab, connect, log \
                         in once with your password, then use Server → Add certificate to \
                         account. From then on, SASL EXTERNAL logs you in with it.",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(ui::INLINE)
                            .child(ui::button("cert-generate", "Generate…").primary().on_click(
                                cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.generate(window, cx)
                                }),
                            ))
                            .child(ui::button("cert-add", "Add file…").on_click(cx.listener(
                                |this, _: &ClickEvent, window, cx| this.add_file(window, cx),
                            ))),
                    )
                    .child(
                        ui::fieldset(Some("Certificates".into()))
                            .when(entries.is_empty(), |f| {
                                f.child(div().text_color(theme::dim()).child("None yet."))
                            })
                            .children(
                                entries
                                    .iter()
                                    .enumerate()
                                    .map(|(i, e)| self.render_entry(i, e, cx).into_any_element()),
                            ),
                    ),
            )
    }
}
