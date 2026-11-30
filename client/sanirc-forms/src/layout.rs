//! The layout: how a form looks, written in TOML.
//!
//! ```text
//! [[page]]                     optional; tabs in a form, steps in a wizard
//!   [[page.fieldset]]          titled group; may set columns = N
//!     [[page.fieldset.item]]   one of: field, row, repeat, action, note
//! ```
//!
//! A single-page form uses top-level `[[fieldset]]` / `[[fieldset.item]]`.
//! Items are one ordered array, and each item's kind follows from its key,
//! because TOML can't keep the order of different arrays of tables.

use serde::Deserialize;

use crate::condition::Condition;
use crate::contract::FieldType;
use crate::suggest::closest;
use crate::validate::{Finding, Severity};
use crate::value::Draft;

#[derive(Clone, Debug)]
pub struct Layout {
    pub id: String,
    pub version: u32,
    pub title: String,
    pub kind: FormKind,
    /// Always at least one; a layout without `[[page]]` has one untitled page.
    pub pages: Vec<Page>,
    /// The layout used top-level fieldsets (affects paths in messages).
    implicit_page: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormKind {
    Form,
    Wizard,
}

#[derive(Clone, Debug)]
pub struct Page {
    pub title: Option<String>,
    pub fieldsets: Vec<Fieldset>,
}

impl Page {
    /// The fields placed on this page (fields, row members and repeats).
    pub fn fields(&self) -> Vec<&str> {
        let mut out = Vec::new();
        for item in self.fieldsets.iter().flat_map(|s| &s.items) {
            match item {
                Item::Field(f) => out.push(f.field.as_str()),
                Item::Row(fields) => out.extend(fields.iter().map(|f| f.field.as_str())),
                Item::Repeat(r) => out.push(r.field.as_str()),
                Item::Action(_) | Item::Note(_) => {}
            }
        }
        out
    }
}

#[derive(Clone, Debug)]
pub struct Fieldset {
    pub label: Option<String>,
    /// Grid columns for the fields in this set (1 = one per line).
    pub columns: u32,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug)]
pub enum Item {
    Field(FieldItem),
    /// Several fields side by side.
    Row(Vec<FieldItem>),
    Repeat(RepeatItem),
    Action(ActionItem),
    Note(String),
}

#[derive(Clone, Debug, Default)]
pub struct FieldItem {
    pub field: String,
    pub label: Option<String>,
    pub placeholder: Option<String>,
    pub help: Option<String>,
    pub widget: Option<String>,
    /// Width in characters.
    pub width: Option<u32>,
    pub visible_if: Option<Condition>,
    pub enabled_if: Option<Condition>,
    /// Never shown; with `value`, the field is forced to it on save.
    pub hidden: bool,
    pub value: Option<toml::Value>,
}

/// An editable list over a list<record> field, e.g. servers.
#[derive(Clone, Debug)]
pub struct RepeatItem {
    pub field: String,
    pub label: Option<String>,
    pub help: Option<String>,
    pub style: RepeatStyle,
    pub add_label: Option<String>,
    pub columns: Vec<FieldItem>,
    pub min: Option<usize>,
    pub max: Option<usize>,
    pub visible_if: Option<Condition>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatStyle {
    Table,
    Stack,
}

#[derive(Clone, Debug)]
pub struct ActionItem {
    pub action: String,
    pub label: Option<String>,
    pub visible_if: Option<Condition>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Widget {
    Text,
    Multiline,
    Password,
    Checkbox,
    Toggle,
    Number,
    Slider,
    Select,
    Radio,
    List,
}

const WIDGETS: &[(&str, Widget)] = &[
    ("text", Widget::Text),
    ("multiline", Widget::Multiline),
    ("password", Widget::Password),
    ("checkbox", Widget::Checkbox),
    ("toggle", Widget::Toggle),
    ("number", Widget::Number),
    ("slider", Widget::Slider),
    ("select", Widget::Select),
    ("radio", Widget::Radio),
    ("list", Widget::List),
];

impl Widget {
    pub fn parse(name: &str) -> Option<Widget> {
        WIDGETS.iter().find(|(n, _)| *n == name).map(|&(_, w)| w)
    }

    pub fn names() -> Vec<&'static str> {
        WIDGETS.iter().map(|(n, _)| *n).collect()
    }

    /// The widget used when the layout doesn't name one.
    pub fn default_for(ty: &FieldType) -> Option<Widget> {
        Some(match ty {
            FieldType::String => Widget::Text,
            FieldType::Secret => Widget::Password,
            FieldType::Bool => Widget::Checkbox,
            FieldType::Int { .. } => Widget::Number,
            FieldType::Enum(_) => Widget::Select,
            FieldType::StringList => Widget::List,
            FieldType::Records(_) => return None,
        })
    }

    pub fn accepts(self, ty: &FieldType) -> bool {
        matches!(
            (self, ty),
            (Widget::Text, FieldType::String)
                | (Widget::Multiline, FieldType::String | FieldType::StringList)
                | (Widget::Password, FieldType::Secret)
                | (Widget::Checkbox | Widget::Toggle, FieldType::Bool)
                | (Widget::Number | Widget::Slider, FieldType::Int { .. })
                | (Widget::Select | Widget::Radio, FieldType::Enum(_))
                | (Widget::List, FieldType::StringList)
        )
    }
}

impl FieldItem {
    /// The widget to render: the layout's choice, else the type's default.
    pub fn widget_for(&self, ty: &FieldType) -> Option<Widget> {
        match &self.widget {
            Some(name) => Widget::parse(name),
            None => Widget::default_for(ty),
        }
    }
}

impl Layout {
    /// Parse a layout. Structural problems are errors; unknown properties are
    /// warnings with a suggestion.
    pub fn parse(text: &str) -> Result<(Layout, Vec<Finding>), Vec<Finding>> {
        let error = |message: String| vec![Finding::new(Severity::Error, "", message)];
        let de = toml::Deserializer::parse(text).map_err(|e| error(e.to_string()))?;
        let mut unknown = Vec::new();
        let raw: RawLayout = serde_ignored::deserialize(de, |p| unknown.push(p.to_string()))
            .map_err(|e: toml::de::Error| {
                let mut e = e;
                e.set_input(Some(text));
                error(e.to_string())
            })?;

        let mut findings: Vec<Finding> = unknown
            .into_iter()
            .map(|path| {
                let key = path.rsplit('.').next().unwrap_or(&path).to_string();
                let hint = closest(&key, KNOWN_KEYS)
                    .map(|k| format!(" (did you mean `{k}`?)"))
                    .unwrap_or_default();
                Finding::new(
                    Severity::Warning,
                    &path,
                    format!("unknown property `{key}`, ignored{hint}"),
                )
            })
            .collect();

        let kind = match raw.kind.as_deref() {
            None | Some("form") => FormKind::Form,
            Some("wizard") => FormKind::Wizard,
            Some(other) => {
                findings.push(Finding::new(
                    Severity::Error,
                    "kind",
                    format!("unknown kind `{other}` (form or wizard)"),
                ));
                FormKind::Form
            }
        };
        let implicit_page = raw.page.is_empty();
        if !implicit_page && !raw.fieldset.is_empty() {
            findings.push(Finding::new(
                Severity::Error,
                "",
                "use either [[page]] or top-level [[fieldset]], not both".into(),
            ));
        }
        let raw_pages = if implicit_page {
            vec![RawPage {
                title: None,
                fieldset: raw.fieldset,
            }]
        } else {
            raw.page
        };
        let pages = raw_pages
            .into_iter()
            .enumerate()
            .map(|(p, page)| {
                let prefix = if implicit_page {
                    String::new()
                } else {
                    format!("page[{p}].")
                };
                Page {
                    title: page.title,
                    fieldsets: page
                        .fieldset
                        .into_iter()
                        .enumerate()
                        .map(|(s, set)| Fieldset {
                            label: set.label,
                            columns: set.columns.unwrap_or(1).max(1),
                            items: set
                                .item
                                .into_iter()
                                .enumerate()
                                .filter_map(|(i, item)| {
                                    let path = format!("{prefix}fieldset[{s}].item[{i}]");
                                    classify(item, &path, &mut findings)
                                })
                                .collect(),
                        })
                        .collect(),
                }
            })
            .collect();

        let layout = Layout {
            id: raw.id,
            version: raw.version,
            title: raw.title,
            kind,
            pages,
            implicit_page,
        };
        if findings.iter().any(|f| f.severity == Severity::Error) {
            return Err(findings);
        }
        Ok((layout, findings))
    }

    /// Every item with its path for messages, e.g. `fieldset[1].item[0]`.
    pub fn items(&self) -> Vec<(String, &Item)> {
        let mut out = Vec::new();
        for (p, page) in self.pages.iter().enumerate() {
            let prefix = if self.implicit_page {
                String::new()
            } else {
                format!("page[{p}].")
            };
            for (s, set) in page.fieldsets.iter().enumerate() {
                for (i, item) in set.items.iter().enumerate() {
                    out.push((format!("{prefix}fieldset[{s}].item[{i}]"), item));
                }
            }
        }
        out
    }

    /// The top-level field items (also those inside rows; not repeat columns).
    pub fn field_items(&self) -> Vec<&FieldItem> {
        let mut out = Vec::new();
        for (_, item) in self.items() {
            match item {
                Item::Field(f) => out.push(f),
                Item::Row(fields) => out.extend(fields),
                _ => {}
            }
        }
        out
    }

    /// Whether the user can see the field: placed, not hidden, and its
    /// `visible_if` holds.
    pub fn is_shown(&self, field: &str, draft: &Draft) -> bool {
        for (_, item) in self.items() {
            match item {
                Item::Repeat(r) if r.field == field => {
                    return r.visible_if.as_ref().is_none_or(|c| c.eval(draft));
                }
                _ => {}
            }
        }
        self.field_items()
            .into_iter()
            .find(|f| f.field == field)
            .is_some_and(|f| !f.hidden && f.visible_if.as_ref().is_none_or(|c| c.eval(draft)))
    }
}

/// Every property any item, fieldset, page or layout may have.
const KNOWN_KEYS: &[&str] = &[
    "id",
    "version",
    "title",
    "kind",
    "page",
    "fieldset",
    "item",
    "columns",
    "field",
    "row",
    "repeat",
    "action",
    "note",
    "label",
    "placeholder",
    "help",
    "widget",
    "width",
    "visible_if",
    "enabled_if",
    "hidden",
    "value",
    "style",
    "add_label",
    "min",
    "max",
];

fn one() -> u32 {
    1
}

#[derive(Deserialize)]
struct RawLayout {
    id: String,
    #[serde(default = "one")]
    version: u32,
    #[serde(default)]
    title: String,
    kind: Option<String>,
    #[serde(default)]
    page: Vec<RawPage>,
    #[serde(default)]
    fieldset: Vec<RawFieldset>,
}

#[derive(Deserialize)]
struct RawPage {
    title: Option<String>,
    #[serde(default)]
    fieldset: Vec<RawFieldset>,
}

#[derive(Deserialize)]
struct RawFieldset {
    label: Option<String>,
    columns: Option<u32>,
    #[serde(default)]
    item: Vec<RawItem>,
}

/// An item with every possible key; its kind is decided by [`classify`].
#[derive(Default, Deserialize)]
struct RawItem {
    field: Option<String>,
    row: Option<Vec<RawItem>>,
    repeat: Option<String>,
    action: Option<String>,
    note: Option<String>,
    label: Option<String>,
    placeholder: Option<String>,
    help: Option<String>,
    widget: Option<String>,
    width: Option<u32>,
    visible_if: Option<Condition>,
    enabled_if: Option<Condition>,
    hidden: Option<bool>,
    value: Option<toml::Value>,
    style: Option<String>,
    add_label: Option<String>,
    columns: Option<Vec<RawItem>>,
    min: Option<usize>,
    max: Option<usize>,
}

impl RawItem {
    fn kinds(&self) -> Vec<&'static str> {
        [
            ("field", self.field.is_some()),
            ("row", self.row.is_some()),
            ("repeat", self.repeat.is_some()),
            ("action", self.action.is_some()),
            ("note", self.note.is_some()),
        ]
        .into_iter()
        .filter(|&(_, present)| present)
        .map(|(k, _)| k)
        .collect()
    }

    fn into_field(self) -> FieldItem {
        FieldItem {
            field: self.field.unwrap_or_default(),
            label: self.label,
            placeholder: self.placeholder,
            help: self.help,
            widget: self.widget,
            width: self.width,
            visible_if: self.visible_if,
            enabled_if: self.enabled_if,
            hidden: self.hidden.unwrap_or(false),
            value: self.value,
        }
    }
}

/// Decide what an item is; report items that are none or several things.
fn classify(item: RawItem, path: &str, findings: &mut Vec<Finding>) -> Option<Item> {
    let kinds = item.kinds();
    match kinds.as_slice() {
        [] => {
            findings.push(Finding::new(
                Severity::Error,
                path,
                "item needs one of `field`, `row`, `repeat`, `action` or `note`".into(),
            ));
            None
        }
        [_, _, ..] => {
            findings.push(Finding::new(
                Severity::Error,
                path,
                format!("item mixes {}; use one per item", kinds.join(" and ")),
            ));
            None
        }
        ["field"] => Some(Item::Field(item.into_field())),
        ["row"] => {
            let fields = item.row.unwrap_or_default();
            Some(Item::Row(fields_only(
                fields,
                &format!("{path}.row"),
                findings,
            )))
        }
        ["repeat"] => {
            let style = match item.style.as_deref() {
                None | Some("table") => RepeatStyle::Table,
                Some("stack") => RepeatStyle::Stack,
                Some(other) => {
                    findings.push(Finding::new(
                        Severity::Error,
                        path,
                        format!("unknown repeat style `{other}` (table or stack)"),
                    ));
                    RepeatStyle::Table
                }
            };
            let columns = item.columns.unwrap_or_default();
            Some(Item::Repeat(RepeatItem {
                field: item.repeat.unwrap_or_default(),
                label: item.label,
                help: item.help,
                style,
                add_label: item.add_label,
                columns: fields_only(columns, &format!("{path}.columns"), findings),
                min: item.min,
                max: item.max,
                visible_if: item.visible_if,
            }))
        }
        ["action"] => Some(Item::Action(ActionItem {
            action: item.action.unwrap_or_default(),
            label: item.label,
            visible_if: item.visible_if,
        })),
        _ => Some(Item::Note(item.note.unwrap_or_default())),
    }
}

/// Rows and repeat columns may only hold fields.
fn fields_only(items: Vec<RawItem>, path: &str, findings: &mut Vec<Finding>) -> Vec<FieldItem> {
    items
        .into_iter()
        .enumerate()
        .filter_map(|(i, item)| {
            if item.kinds() == ["field"] {
                Some(item.into_field())
            } else {
                findings.push(Finding::new(
                    Severity::Error,
                    &format!("{path}[{i}]"),
                    "only fields can go here".into(),
                ));
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_page_layout() {
        let (layout, findings) = Layout::parse(
            r#"
            id = "x"
            title = "X"
            [[fieldset]]
            label = "One"
            columns = 2
            [[fieldset.item]]
            field = "a"
            [[fieldset.item]]
            row = [{ field = "b" }, { field = "c", label = "C" }]
            [[fieldset.item]]
            note = "hello"
            [[fieldset.item]]
            repeat = "servers"
            style = "stack"
            columns = [{ field = "host" }]
            min = 1
            "#,
        )
        .unwrap();
        assert!(findings.is_empty(), "{findings:?}");
        assert_eq!(layout.pages.len(), 1);
        let set = &layout.pages[0].fieldsets[0];
        assert_eq!((set.label.as_deref(), set.columns), (Some("One"), 2));
        assert!(matches!(&set.items[0], Item::Field(f) if f.field == "a"));
        assert!(matches!(&set.items[1], Item::Row(r) if r.len() == 2));
        assert!(matches!(&set.items[2], Item::Note(n) if n == "hello"));
        assert!(matches!(
            &set.items[3],
            Item::Repeat(r) if r.style == RepeatStyle::Stack && r.min == Some(1)
        ));
        let names: Vec<_> = layout
            .field_items()
            .iter()
            .map(|f| f.field.clone())
            .collect();
        assert_eq!(names, ["a", "b", "c"]);
    }

    #[test]
    fn pages_and_paths() {
        let (layout, _) = Layout::parse(
            r#"
            id = "w"
            kind = "wizard"
            [[page]]
            title = "Step"
            [[page.fieldset]]
            [[page.fieldset.item]]
            field = "a"
            "#,
        )
        .unwrap();
        assert_eq!(layout.kind, FormKind::Wizard);
        assert_eq!(layout.items()[0].0, "page[0].fieldset[0].item[0]");
        assert_eq!(layout.pages[0].fields(), ["a"]);
    }

    #[test]
    fn structural_errors() {
        let errs = Layout::parse(
            r#"
            id = "x"
            [[fieldset]]
            [[fieldset.item]]
            label = "nothing"
            [[fieldset.item]]
            field = "a"
            note = "and a note"
            [[fieldset.item]]
            row = [{ note = "no" }]
            "#,
        )
        .unwrap_err();
        let messages: Vec<_> = errs.iter().map(|f| f.to_string()).collect();
        assert_eq!(errs.len(), 3, "{messages:#?}");
        assert!(
            messages[0].contains("fieldset[0].item[0]") && messages[0].contains("needs one of")
        );
        assert!(messages[1].contains("mixes field and note"));
        assert!(messages[2].contains("item[2].row[0]"));
    }

    #[test]
    fn unknown_properties_suggest() {
        let (_, findings) = Layout::parse(
            "id = \"x\"\n[[fieldset]]\n[[fieldset.item]]\nfield = \"a\"\nlable = \"A\"\n",
        )
        .unwrap();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Warning);
        assert!(
            findings[0].message.contains("did you mean `label`"),
            "{}",
            findings[0]
        );
    }

    #[test]
    fn syntax_errors_have_a_location() {
        let errs = Layout::parse("id = \"x\"\n[[fieldset]\n").unwrap_err();
        assert!(errs[0].message.contains("line 2"), "{}", errs[0]);
    }

    #[test]
    fn widgets() {
        assert_eq!(Widget::parse("checkbox"), Some(Widget::Checkbox));
        assert!(Widget::Checkbox.accepts(&FieldType::Bool));
        assert!(!Widget::Checkbox.accepts(&FieldType::String));
        assert_eq!(
            Widget::default_for(&FieldType::Secret),
            Some(Widget::Password)
        );
    }
}
