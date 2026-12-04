//! The contract: what a form must provide, defined in code.

use std::borrow::Cow;

use crate::condition::Condition;
use crate::value::{SecretEdit, Value};

#[derive(Debug)]
pub struct Contract {
    pub id: &'static str,
    pub fields: Vec<FieldDef>,
    /// Named actions a layout may place as buttons.
    pub actions: Vec<&'static str>,
}

impl Contract {
    pub fn new(id: &'static str, fields: Vec<FieldDef>) -> Self {
        Self {
            id,
            fields,
            actions: Vec::new(),
        }
    }

    pub fn field(&self, name: &str) -> Option<&FieldDef> {
        self.fields.iter().find(|f| f.name == name)
    }
}

#[derive(Debug)]
pub struct FieldDef {
    pub name: &'static str,
    pub ty: FieldType,
    pub default: Value,
    /// One line of help; the default help text in layouts.
    pub description: &'static str,
    pub constraints: Vec<Constraint>,
}

impl FieldDef {
    fn new(name: &'static str, ty: FieldType, default: Value) -> Self {
        Self {
            name,
            ty,
            default,
            description: "",
            constraints: Vec::new(),
        }
    }

    pub fn string(name: &'static str) -> Self {
        Self::new(name, FieldType::String, Value::Str(String::new()))
    }

    /// Kept in the keyring; never loaded into the form, never in TOML.
    pub fn secret(name: &'static str) -> Self {
        let none = SecretEdit::Unchanged { stored: false };
        Self::new(name, FieldType::Secret, Value::Secret(none))
    }

    pub fn bool(name: &'static str, default: bool) -> Self {
        Self::new(name, FieldType::Bool, Value::Bool(default))
    }

    /// An optional whole number: empty means "use the default".
    pub fn int(name: &'static str, min: Option<i64>, max: Option<i64>) -> Self {
        Self::new(name, FieldType::Int { min, max }, Value::Empty)
    }

    /// One of `options`; the first is the default.
    pub fn enumeration(name: &'static str, options: &[(&'static str, &'static str)]) -> Self {
        let options = options
            .iter()
            .map(|&(value, label)| EnumOption {
                value: Cow::Borrowed(value),
                label: Cow::Borrowed(label),
            })
            .collect();
        Self::choice(name, options)
    }

    /// One of `options`, known only at runtime (e.g. the user's
    /// certificates); the first is the default.
    pub fn choice(name: &'static str, options: Vec<EnumOption>) -> Self {
        let default = Value::Str(options.first().map_or("", |o| &o.value).to_string());
        Self::new(name, FieldType::Enum(options), default)
    }

    pub fn string_list(name: &'static str) -> Self {
        Self::new(name, FieldType::StringList, Value::List(Vec::new()))
    }

    /// A list of records with the given fields, e.g. servers.
    pub fn records(name: &'static str, fields: Vec<FieldDef>) -> Self {
        Self::new(name, FieldType::Records(fields), Value::Records(Vec::new()))
    }

    pub fn describe(mut self, text: &'static str) -> Self {
        self.description = text;
        self
    }

    pub fn default_value(mut self, value: Value) -> Self {
        self.default = value;
        self
    }

    pub fn constraint(mut self, c: Constraint) -> Self {
        self.constraints.push(c);
        self
    }

    /// The fields of a record type.
    pub fn record_fields(&self) -> Option<&[FieldDef]> {
        match &self.ty {
            FieldType::Records(fields) => Some(fields),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum FieldType {
    String,
    Secret,
    Bool,
    Int { min: Option<i64>, max: Option<i64> },
    Enum(Vec<EnumOption>),
    StringList,
    Records(Vec<FieldDef>),
}

impl FieldType {
    /// For messages: `string`, `enum`, `list<record>`, …
    pub fn name(&self) -> &'static str {
        match self {
            FieldType::String => "string",
            FieldType::Secret => "secret",
            FieldType::Bool => "bool",
            FieldType::Int { .. } => "int",
            FieldType::Enum(_) => "enum",
            FieldType::StringList => "list<string>",
            FieldType::Records(_) => "list<record>",
        }
    }

    pub fn enum_options(&self) -> Option<&[EnumOption]> {
        match self {
            FieldType::Enum(o) => Some(o),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnumOption {
    pub value: Cow<'static, str>,
    pub label: Cow<'static, str>,
}

impl EnumOption {
    pub fn new(value: impl Into<Cow<'static, str>>, label: impl Into<Cow<'static, str>>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }
}

#[derive(Debug)]
pub enum Constraint {
    /// Must not be empty (strings, lists, records, secrets: one must be stored or set).
    NonEmpty,
    /// Must not be empty while the condition holds.
    NonEmptyWhen(Condition),
    /// At most this many characters.
    MaxLen(usize),
    /// A check in code; the error is shown to the user.
    Custom(fn(&Value) -> Result<(), String>),
}
