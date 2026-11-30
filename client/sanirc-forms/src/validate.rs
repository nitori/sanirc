//! Checking a layout against its contract (the table in forms.md).

use std::collections::HashMap;
use std::fmt;

use crate::condition::Condition;
use crate::contract::{Contract, FieldDef, FieldType};
use crate::layout::{FieldItem, Item, Layout, Widget};
use crate::suggest::closest;
use crate::value::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warning,
    /// The layout can't be used.
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    /// Where in the layout, e.g. `fieldset[1].item[0]`; empty for the whole file.
    pub path: String,
    pub message: String,
}

impl Finding {
    pub fn new(severity: Severity, path: &str, message: String) -> Self {
        Self {
            severity,
            path: path.to_string(),
            message,
        }
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let level = match self.severity {
            Severity::Info => "note",
            Severity::Warning => "warning",
            Severity::Error => "error",
        };
        if self.path.is_empty() {
            write!(f, "{level}: {}", self.message)
        } else {
            write!(f, "{level}: {}: {}", self.path, self.message)
        }
    }
}

pub fn validate(contract: &Contract, layout: &Layout) -> Vec<Finding> {
    let mut v = Validator {
        contract,
        findings: Vec::new(),
        placed: HashMap::new(),
    };
    if layout.id != contract.id {
        v.error(
            "id",
            format!("layout is for `{}`, not `{}`", layout.id, contract.id),
        );
    }
    for (path, item) in layout.items() {
        match item {
            Item::Field(f) => v.field(f, &path),
            Item::Row(fields) => {
                for (i, f) in fields.iter().enumerate() {
                    v.field(f, &format!("{path}.row[{i}]"));
                }
            }
            Item::Repeat(r) => {
                v.condition(r.visible_if.as_ref(), &path);
                if let (Some(lo), Some(hi)) = (r.min, r.max)
                    && lo > hi
                {
                    v.error(&path, format!("min ({lo}) is larger than max ({hi})"));
                }
                let Some(def) = contract.field(&r.field) else {
                    v.unknown_field(&r.field, &path);
                    continue;
                };
                v.place(&r.field, &path);
                let Some(record) = def.record_fields() else {
                    v.error(
                        &path,
                        format!(
                            "`repeat` needs a list<record> field; `{}` is {}",
                            r.field,
                            def.ty.name()
                        ),
                    );
                    continue;
                };
                let mut seen: HashMap<&str, String> = HashMap::new();
                for (i, col) in r.columns.iter().enumerate() {
                    let cpath = format!("{path}.columns[{i}]");
                    match record.iter().find(|f| f.name == col.field) {
                        None => v.error(
                            &cpath,
                            format!("`{}` is not a field of `{}`'s records", col.field, r.field),
                        ),
                        Some(cdef) => {
                            if let Some(first) = seen.insert(cdef.name, cpath.clone()) {
                                v.error(
                                    &cpath,
                                    format!(
                                        "column `{}` is placed twice (also at {first})",
                                        cdef.name
                                    ),
                                );
                            }
                            v.field_details(col, cdef, &cpath);
                        }
                    }
                }
                for f in record {
                    if !seen.contains_key(f.name) {
                        v.error(
                            &path,
                            format!(
                                "record field `{}` of `{}` is missing from columns (add it, or declare it with hidden = true)",
                                f.name, r.field
                            ),
                        );
                    }
                }
            }
            Item::Action(a) => {
                v.condition(a.visible_if.as_ref(), &path);
                if !contract.actions.contains(&a.action.as_str()) {
                    v.error(
                        &path,
                        format!(
                            "action `{}` is unknown or not allowed in this form",
                            a.action
                        ),
                    );
                }
            }
            Item::Note(_) => {}
        }
    }
    for f in &contract.fields {
        if !v.placed.contains_key(f.name) {
            v.error(
                "",
                format!(
                    "field `{}` is missing from the layout (place it, or declare it with hidden = true)",
                    f.name
                ),
            );
        }
    }
    v.findings
}

struct Validator<'a> {
    contract: &'a Contract,
    findings: Vec<Finding>,
    /// Field name → where it was placed first.
    placed: HashMap<String, String>,
}

impl Validator<'_> {
    fn error(&mut self, path: &str, message: String) {
        self.findings
            .push(Finding::new(Severity::Error, path, message));
    }

    fn warning(&mut self, path: &str, message: String) {
        self.findings
            .push(Finding::new(Severity::Warning, path, message));
    }

    fn place(&mut self, field: &str, path: &str) {
        if let Some(first) = self.placed.get(field) {
            let message = format!("field `{field}` is placed twice (also at {first})");
            self.error(path, message);
        } else {
            self.placed.insert(field.to_string(), path.to_string());
        }
    }

    fn unknown_field(&mut self, field: &str, path: &str) {
        let names: Vec<&str> = self.contract.fields.iter().map(|f| f.name).collect();
        let hint = closest(field, &names)
            .map(|n| format!(" (did you mean `{n}`?)"))
            .unwrap_or_default();
        self.warning(
            path,
            format!(
                "field `{field}` is not in the form's contract: shown disabled, never saved{hint}"
            ),
        );
    }

    fn field(&mut self, item: &FieldItem, path: &str) {
        self.condition(item.visible_if.as_ref(), path);
        self.condition(item.enabled_if.as_ref(), path);
        let Some(def) = self.contract.field(&item.field) else {
            self.unknown_field(&item.field, path);
            return;
        };
        self.place(&item.field, path);
        if matches!(def.ty, FieldType::Records(_)) {
            let message = format!(
                "field `{}` is a list<record>; place it with `repeat`",
                item.field
            );
            self.error(path, message);
            return;
        }
        self.field_details(item, def, path);
    }

    /// Widget and hidden-value checks, shared by fields and repeat columns.
    fn field_details(&mut self, item: &FieldItem, def: &FieldDef, path: &str) {
        if let Some(name) = &item.widget {
            match Widget::parse(name) {
                None => {
                    let hint = closest(name, &Widget::names())
                        .map(|n| format!(" (did you mean `{n}`?)"))
                        .unwrap_or_default();
                    self.error(path, format!("unknown widget `{name}`{hint}"));
                }
                Some(w) if !w.accepts(&def.ty) => self.error(
                    path,
                    format!(
                        "widget `{name}` can't edit field `{}` ({})",
                        def.name,
                        def.ty.name()
                    ),
                ),
                Some(Widget::Slider)
                    if !matches!(
                        def.ty,
                        FieldType::Int {
                            min: Some(_),
                            max: Some(_)
                        }
                    ) =>
                {
                    let message = format!("a slider needs a range; `{}` has none", def.name);
                    self.error(path, message);
                }
                Some(_) => {}
            }
        }
        match (&item.value, item.hidden) {
            (Some(_), true) if matches!(def.ty, FieldType::Secret) => {
                let message = format!("secret field `{}` can't have a value", def.name);
                self.error(path, message);
            }
            (Some(value), true) => {
                if Value::from_toml(&def.ty, value).is_none() {
                    let message = format!(
                        "value `{value}` doesn't fit field `{}` ({})",
                        def.name,
                        expected(&def.ty)
                    );
                    self.error(path, message);
                }
            }
            (Some(_), false) => self.warning(
                path,
                "`value` only applies to hidden fields; ignored".into(),
            ),
            (None, _) => {}
        }
    }

    fn condition(&mut self, cond: Option<&Condition>, path: &str) {
        let Some(cond) = cond else { return };
        for (field, values) in cond.comparisons() {
            let Some(def) = self.contract.field(field) else {
                self.error(path, format!("condition refers to unknown field `{field}`"));
                continue;
            };
            for value in values {
                let fits = match &def.ty {
                    FieldType::String => value.is_str(),
                    FieldType::Bool => value.is_bool(),
                    FieldType::Int { .. } => value.is_integer(),
                    FieldType::Enum(options) => value
                        .as_str()
                        .is_some_and(|s| options.iter().any(|o| o.value == s)),
                    FieldType::Secret | FieldType::StringList | FieldType::Records(_) => {
                        let message = format!(
                            "conditions can't compare field `{field}` ({})",
                            def.ty.name()
                        );
                        self.error(path, message);
                        break;
                    }
                };
                if !fits {
                    let message = format!(
                        "condition compares `{field}` with `{value}`; expected {}",
                        expected(&def.ty)
                    );
                    self.error(path, message);
                }
            }
        }
    }
}

/// What values a type takes, for messages.
fn expected(ty: &FieldType) -> String {
    match ty {
        FieldType::Enum(options) => {
            let values: Vec<String> = options.iter().map(|o| format!("\"{}\"", o.value)).collect();
            format!("one of {}", values.join(", "))
        }
        FieldType::Int { min, max } => match (min, max) {
            (Some(lo), Some(hi)) => format!("a whole number from {lo} to {hi}"),
            _ => "a whole number".into(),
        },
        FieldType::Bool => "true or false".into(),
        FieldType::StringList => "a list of strings".into(),
        other => format!("a {}", other.name()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{Constraint, FieldDef};
    use crate::{Form, SecretEdit};

    fn contract() -> Contract {
        let mut c = Contract::new(
            "test",
            vec![
                FieldDef::string("nick").constraint(Constraint::NonEmpty),
                FieldDef::bool("tls", true),
                FieldDef::int("port", Some(1), Some(65535)),
                FieldDef::enumeration("login", &[("none", "None"), ("sasl", "SASL")]),
                FieldDef::secret("password"),
                FieldDef::string_list("alts"),
                FieldDef::records(
                    "servers",
                    vec![FieldDef::string("host"), FieldDef::bool("tls", true)],
                ),
            ],
        );
        c.actions.push("test.run");
        c
    }

    const GOOD: &str = r#"
        id = "test"
        [[fieldset]]
        [[fieldset.item]]
        row = [{ field = "nick" }, { field = "alts" }]
        [[fieldset.item]]
        field = "tls"
        widget = "toggle"
        [[fieldset.item]]
        field = "port"
        widget = "slider"
        [[fieldset.item]]
        field = "login"
        widget = "radio"
        [[fieldset.item]]
        field = "password"
        visible_if = { field = "login", equals = "sasl" }
        [[fieldset.item]]
        repeat = "servers"
        columns = [{ field = "host" }, { field = "tls", hidden = true, value = true }]
        [[fieldset.item]]
        action = "test.run"
        visible_if = { all = [{ field = "tls", equals = true }, { field = "port", in = [6697, 7000] }] }
    "#;

    fn errors(layout: &str) -> Vec<String> {
        match Form::load(contract(), layout) {
            Ok(form) => form.findings.iter().map(|f| f.to_string()).collect(),
            Err(findings) => findings.iter().map(|f| f.to_string()).collect(),
        }
    }

    /// Replace one line of `GOOD`.
    fn with(from: &str, to: &str) -> String {
        assert!(GOOD.contains(from), "{from}");
        GOOD.replacen(from, to, 1)
    }

    #[test]
    fn good_layout_loads() {
        let form = Form::load(contract(), GOOD).unwrap();
        assert!(form.findings.is_empty(), "{:?}", form.findings);
    }

    #[test]
    fn missing_field() {
        let e = errors(&with(
            "field = \"tls\"\n        widget = \"toggle\"",
            "note = \"x\"",
        ));
        assert!(
            e.iter().any(|m| m.contains("field `tls` is missing")),
            "{e:?}"
        );
    }

    #[test]
    fn field_placed_twice() {
        let e = errors(&with("field = \"tls\"", "field = \"nick\""));
        assert!(e.iter().any(|m| m.contains("placed twice")), "{e:?}");
    }

    #[test]
    fn widget_type_mismatch_and_unknown() {
        let e = errors(&with("widget = \"toggle\"", "widget = \"select\""));
        assert!(
            e.iter()
                .any(|m| m.contains("can't edit field `tls` (bool)")),
            "{e:?}"
        );
        let e = errors(&with("widget = \"toggle\"", "widget = \"chekbox\""));
        assert!(
            e.iter().any(|m| m.contains("did you mean `checkbox`")),
            "{e:?}"
        );
    }

    #[test]
    fn hidden_values() {
        let e = errors(&with(
            "{ field = \"tls\", hidden = true, value = true }",
            "{ field = \"tls\", hidden = true, value = \"yes\" }",
        ));
        assert!(
            e.iter().any(|m| m.contains("doesn't fit field `tls`")),
            "{e:?}"
        );
        let e = errors(&with(
            "field = \"password\"",
            "field = \"password\"\n        hidden = true\n        value = \"x\"",
        ));
        assert!(
            e.iter()
                .any(|m| m.contains("secret field `password` can't have a value")),
            "{e:?}"
        );
        let e = errors(&with(
            "field = \"tls\"",
            "field = \"tls\"\n        value = false",
        ));
        assert!(
            e.iter()
                .any(|m| m.starts_with("warning") && m.contains("only applies to hidden")),
            "{e:?}"
        );
    }

    #[test]
    fn repeat_rules() {
        let e = errors(&with("repeat = \"servers\"", "repeat = \"nick\""));
        assert!(
            e.iter().any(|m| m.contains("needs a list<record> field")),
            "{e:?}"
        );
        let e = errors(&with("{ field = \"host\" }, ", "{ field = \"port\" }, "));
        assert!(
            e.iter()
                .any(|m| m.contains("`port` is not a field of `servers`")),
            "{e:?}"
        );
        assert!(e.iter().any(|m| m.contains("record field `host`")), "{e:?}");
        let e = errors(&with(
            "row = [{ field = \"nick\" }, { field = \"alts\" }]",
            "row = [{ field = \"servers\" }, { field = \"nick\" }, { field = \"alts\" }]",
        ));
        assert!(
            e.iter().any(|m| m.contains("place it with `repeat`")),
            "{e:?}"
        );
    }

    #[test]
    fn actions_must_be_allowed() {
        let e = errors(&with("action = \"test.run\"", "action = \"other\""));
        assert!(e.iter().any(|m| m.contains("action `other`")), "{e:?}");
    }

    #[test]
    fn condition_checks() {
        let e = errors(&with("equals = \"sasl\"", "equals = \"oauth\""));
        assert!(
            e.iter()
                .any(|m| m.contains("expected one of \"none\", \"sasl\"")),
            "{e:?}"
        );
        let e = errors(&with(
            "field = \"login\", equals",
            "field = \"logn\", equals",
        ));
        assert!(
            e.iter().any(|m| m.contains("unknown field `logn`")),
            "{e:?}"
        );
        let e = errors(&with(
            "{ field = \"tls\", equals = true }",
            "{ field = \"password\", equals = \"x\" }",
        ));
        assert!(
            e.iter()
                .any(|m| m.contains("can't compare field `password`")),
            "{e:?}"
        );
    }

    #[test]
    fn unknown_field_is_a_warning() {
        let e = errors(&with(
            "field = \"tls\"\n        widget = \"toggle\"",
            "field = \"tls\"\n        widget = \"toggle\"\n        [[fieldset.item]]\n        field = \"nik\"",
        ));
        assert!(
            e.iter()
                .any(|m| m.starts_with("warning") && m.contains("did you mean `nick`")),
            "{e:?}"
        );
        assert!(
            Form::load(
                contract(),
                &with(
                    "field = \"tls\"\n        widget = \"toggle\"",
                    "field = \"tls\"\n        [[fieldset.item]]\n        field = \"zzz\""
                )
            )
            .is_ok()
        );
    }

    #[test]
    fn wrong_id() {
        let e = errors(&with("id = \"test\"", "id = \"other\""));
        assert!(e.iter().any(|m| m.contains("not `test`")), "{e:?}");
    }

    #[test]
    fn draft_errors_and_visibility() {
        let form = Form::load(contract(), GOOD).unwrap();
        let mut draft = form.draft([]);
        assert!(!draft.is_dirty());
        // nick is required; password is hidden while login = none.
        let errs = form.errors(&draft);
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert_eq!(
            (errs[0].field.as_str(), errs[0].message.as_str()),
            ("nick", "Required.")
        );

        draft.set("nick", Value::str("alice"));
        draft.set("port", Value::str("66x"));
        assert!(draft.is_dirty());
        let errs = form.errors(&draft);
        assert_eq!(errs[0].message, "Enter a whole number.");
        draft.set("port", Value::Int(70000));
        assert_eq!(
            form.errors(&draft)[0].message,
            "Must be between 1 and 65535."
        );
        draft.set("port", Value::Empty);
        assert!(form.errors(&draft).is_empty());

        assert!(!form.is_visible("password", &draft));
        draft.set("login", Value::str("sasl"));
        assert!(form.is_visible("password", &draft));
        draft.set("password", Value::Secret(SecretEdit::Set("pw".into())));
        assert_eq!(format!("{:?}", draft.get("password")), "Secret(Set(****))");

        draft.revert();
        assert_eq!(draft.get("nick"), &Value::str(""));
        assert!(!draft.is_dirty());
    }

    #[test]
    fn records_editing_and_cell_errors() {
        let mut c = contract();
        c.fields[6] = FieldDef::records(
            "servers",
            vec![
                FieldDef::string("host").constraint(Constraint::NonEmpty),
                FieldDef::bool("tls", true),
            ],
        )
        .constraint(Constraint::NonEmpty);
        let form = Form::load(c, GOOD).unwrap();
        let mut draft = form.draft([("nick".into(), Value::str("a"))]);
        assert_eq!(form.errors(&draft)[0].field, "servers");

        let def = form.contract.field("servers").unwrap();
        draft.add_record(def);
        draft.add_record(def);
        draft.set_cell("servers", 0, "host", Value::str("one"));
        let errs = form.errors(&draft);
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert_eq!(
            (errs[0].row, errs[0].column.as_deref()),
            (Some(1), Some("host"))
        );

        draft.set_cell("servers", 1, "host", Value::str("two"));
        draft.move_record("servers", 1, -1);
        assert_eq!(draft.cell("servers", 0, "host"), &Value::str("two"));
        draft.move_record("servers", 0, -1);
        draft.remove_record("servers", 0);
        assert_eq!(draft.cell("servers", 0, "host"), &Value::str("one"));
        assert_eq!(draft.cell("servers", 0, "tls"), &Value::Bool(true));
    }

    #[test]
    fn hidden_values_are_applied() {
        let layout = with(
            "field = \"tls\"\n        widget = \"toggle\"",
            "field = \"tls\"\n        hidden = true\n        value = false",
        );
        let form = Form::load(contract(), &layout).unwrap();
        let mut draft = form.draft([]);
        assert_eq!(draft.get("tls"), &Value::Bool(true));
        form.apply_hidden_values(&mut draft);
        assert_eq!(draft.get("tls"), &Value::Bool(false));
        assert!(!form.is_visible("tls", &draft));
    }

    #[test]
    fn conditional_and_custom_constraints() {
        let c = Contract::new(
            "c",
            vec![
                FieldDef::enumeration("login", &[("none", "None"), ("sasl", "SASL")]),
                FieldDef::secret("password")
                    .constraint(Constraint::NonEmptyWhen(Condition::equals("login", "sasl"))),
                FieldDef::string("enc").constraint(Constraint::Custom(|v| {
                    if v.as_str() == "bad" {
                        Err("Unknown encoding.".into())
                    } else {
                        Ok(())
                    }
                })),
                FieldDef::string("short").constraint(Constraint::MaxLen(3)),
            ],
        );
        let mut d = crate::Draft::new(&c, []);
        assert!(d.errors(&c).is_empty());
        d.set("login", Value::str("sasl"));
        d.set("enc", Value::str("bad"));
        d.set("short", Value::str("toolong"));
        let msgs: Vec<_> = d.errors(&c).into_iter().map(|e| e.message).collect();
        assert_eq!(
            msgs,
            ["Required.", "Unknown encoding.", "At most 3 characters."]
        );
        d.set(
            "password",
            Value::Secret(SecretEdit::Unchanged { stored: true }),
        );
        assert_eq!(d.errors(&c).len(), 2);
    }
}
