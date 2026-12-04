//! Field values and the draft a form edits.

use std::collections::BTreeMap;
use std::fmt;

use crate::contract::{Constraint, Contract, FieldDef, FieldType};

/// One row of a list<record> field, keyed by the record's field names.
pub type Record = BTreeMap<String, Value>;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// No value: an optional number left blank ("use the default").
    Empty,
    /// Strings and enum values. In an int field: text that isn't a number yet.
    Str(String),
    Bool(bool),
    Int(i64),
    List(Vec<String>),
    Records(Vec<Record>),
    Secret(SecretEdit),
}

/// A secret field never holds the stored secret, only what the user wants to
/// do with it.
#[derive(Clone, PartialEq, Eq)]
pub enum SecretEdit {
    /// Leave it as it is; `stored` says whether one exists.
    Unchanged { stored: bool },
    /// Replace it with this.
    Set(String),
    /// Delete the stored one.
    Clear,
}

impl SecretEdit {
    /// Whether a secret will exist after saving.
    pub fn will_exist(&self) -> bool {
        match self {
            SecretEdit::Unchanged { stored } => *stored,
            SecretEdit::Set(s) => !s.is_empty(),
            SecretEdit::Clear => false,
        }
    }
}

// Never print a secret, not even in debug output.
impl fmt::Debug for SecretEdit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecretEdit::Unchanged { stored } => write!(f, "Unchanged {{ stored: {stored} }}"),
            SecretEdit::Set(_) => f.write_str("Set(****)"),
            SecretEdit::Clear => f.write_str("Clear"),
        }
    }
}

static EMPTY: Value = Value::Empty;

impl Value {
    pub fn str(s: impl Into<String>) -> Self {
        Value::Str(s.into())
    }

    /// The text of a string or enum value; empty for anything else.
    pub fn as_str(&self) -> &str {
        match self {
            Value::Str(s) => s,
            _ => "",
        }
    }

    pub fn as_bool(&self) -> bool {
        matches!(self, Value::Bool(true))
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_list(&self) -> &[String] {
        match self {
            Value::List(l) => l,
            _ => &[],
        }
    }

    pub fn as_records(&self) -> &[Record] {
        match self {
            Value::Records(r) => r,
            _ => &[],
        }
    }

    pub fn as_secret(&self) -> Option<&SecretEdit> {
        match self {
            Value::Secret(s) => Some(s),
            _ => None,
        }
    }

    /// Empty for the purpose of "required": blank text, no items, no secret.
    pub fn is_empty(&self) -> bool {
        match self {
            Value::Empty => true,
            Value::Str(s) => s.trim().is_empty(),
            Value::Bool(_) | Value::Int(_) => false,
            Value::List(l) => l.is_empty(),
            Value::Records(r) => r.is_empty(),
            Value::Secret(s) => !s.will_exist(),
        }
    }

    /// A layout value (hidden `value`) as a field value, if it fits the type.
    pub fn from_toml(ty: &FieldType, v: &toml::Value) -> Option<Value> {
        match (ty, v) {
            (FieldType::String, toml::Value::String(s)) => Some(Value::Str(s.clone())),
            (FieldType::Bool, toml::Value::Boolean(b)) => Some(Value::Bool(*b)),
            (FieldType::Int { min, max }, toml::Value::Integer(n)) => {
                let ok = min.is_none_or(|m| *n >= m) && max.is_none_or(|m| *n <= m);
                ok.then_some(Value::Int(*n))
            }
            (FieldType::Enum(options), toml::Value::String(s)) => options
                .iter()
                .any(|o| o.value == *s)
                .then(|| Value::Str(s.clone())),
            (FieldType::StringList, toml::Value::Array(items)) => items
                .iter()
                .map(|i| i.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()
                .map(Value::List),
            _ => None,
        }
    }

    /// Condition comparison with a layout value.
    pub fn matches_toml(&self, v: &toml::Value) -> bool {
        match (self, v) {
            (Value::Str(s), toml::Value::String(t)) => s == t,
            (Value::Empty, toml::Value::String(t)) => t.is_empty(),
            (Value::Bool(b), toml::Value::Boolean(c)) => b == c,
            (Value::Int(n), toml::Value::Integer(m)) => n == m,
            _ => false,
        }
    }
}

/// A validation problem, for display next to the field (or table cell).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldError {
    pub field: String,
    /// Row and column for a cell of a list<record> field.
    pub row: Option<usize>,
    pub column: Option<String>,
    pub message: String,
}

/// The values being edited, plus the values they started from.
#[derive(Clone, Debug)]
pub struct Draft {
    values: BTreeMap<String, Value>,
    initial: BTreeMap<String, Value>,
}

impl Draft {
    /// The contract defaults, overridden by `values`.
    pub fn new(contract: &Contract, values: impl IntoIterator<Item = (String, Value)>) -> Self {
        let mut map: BTreeMap<String, Value> = contract
            .fields
            .iter()
            .map(|f| (f.name.to_string(), f.default.clone()))
            .collect();
        map.extend(values);
        Self {
            initial: map.clone(),
            values: map,
        }
    }

    pub fn get(&self, field: &str) -> &Value {
        self.values.get(field).unwrap_or(&EMPTY)
    }

    pub fn set(&mut self, field: &str, value: Value) {
        self.values.insert(field.to_string(), value);
    }

    /// A cell of a list<record> field.
    pub fn cell(&self, field: &str, row: usize, column: &str) -> &Value {
        self.get(field)
            .as_records()
            .get(row)
            .and_then(|r| r.get(column))
            .unwrap_or(&EMPTY)
    }

    pub fn set_cell(&mut self, field: &str, row: usize, column: &str, value: Value) {
        if let Some(Value::Records(rows)) = self.values.get_mut(field)
            && let Some(r) = rows.get_mut(row)
        {
            r.insert(column.to_string(), value);
        }
    }

    /// Append a record with the defaults of `def`'s record fields.
    pub fn add_record(&mut self, def: &FieldDef) {
        let Some(fields) = def.record_fields() else {
            return;
        };
        let record: Record = fields
            .iter()
            .map(|f| (f.name.to_string(), f.default.clone()))
            .collect();
        match self.values.get_mut(def.name) {
            Some(Value::Records(rows)) => rows.push(record),
            _ => self.set(def.name, Value::Records(vec![record])),
        }
    }

    pub fn remove_record(&mut self, field: &str, row: usize) {
        if let Some(Value::Records(rows)) = self.values.get_mut(field)
            && row < rows.len()
        {
            rows.remove(row);
        }
    }

    /// Move a record up (`-1`) or down (`+1`); out-of-range moves do nothing.
    pub fn move_record(&mut self, field: &str, row: usize, delta: isize) {
        if let Some(Value::Records(rows)) = self.values.get_mut(field)
            && let Some(to) = row.checked_add_signed(delta)
            && row < rows.len()
            && to < rows.len()
        {
            rows.swap(row, to);
        }
    }

    pub fn values(&self) -> &BTreeMap<String, Value> {
        &self.values
    }

    /// Something differs from the values the draft started with.
    pub fn is_dirty(&self) -> bool {
        self.values != self.initial
    }

    /// Back to the starting values.
    pub fn revert(&mut self) {
        self.values = self.initial.clone();
    }

    /// The current values were saved: they are the new starting point.
    pub fn mark_saved(&mut self) {
        self.initial = self.values.clone();
    }

    /// Everything that keeps the draft from being saved.
    pub fn errors(&self, contract: &Contract) -> Vec<FieldError> {
        let mut errors = Vec::new();
        for def in &contract.fields {
            let value = self.get(def.name);
            if let Some(message) = self.check(def, value) {
                errors.push(FieldError {
                    field: def.name.to_string(),
                    row: None,
                    column: None,
                    message,
                });
            }
            if let Some(columns) = def.record_fields() {
                for (row, record) in value.as_records().iter().enumerate() {
                    for col in columns {
                        let cell = record.get(col.name).unwrap_or(&EMPTY);
                        if let Some(message) = self.check(col, cell) {
                            errors.push(FieldError {
                                field: def.name.to_string(),
                                row: Some(row),
                                column: Some(col.name.to_string()),
                                message,
                            });
                        }
                    }
                }
            }
        }
        errors
    }

    /// The first problem with one value.
    fn check(&self, def: &FieldDef, value: &Value) -> Option<String> {
        match (&def.ty, value) {
            (FieldType::Int { .. }, Value::Str(s)) if !s.trim().is_empty() => {
                return Some("Enter a whole number.".into());
            }
            (FieldType::Int { min, max }, Value::Int(n)) => {
                let message = match (min, max) {
                    (Some(lo), Some(hi)) if n < lo || n > hi => {
                        Some(format!("Must be between {lo} and {hi}."))
                    }
                    (Some(lo), None) if n < lo => Some(format!("Must be at least {lo}.")),
                    (None, Some(hi)) if n > hi => Some(format!("Must be at most {hi}.")),
                    _ => None,
                };
                if message.is_some() {
                    return message;
                }
            }
            (FieldType::Enum(options), Value::Str(s)) if !options.iter().any(|o| o.value == *s) => {
                return Some("Choose one of the options.".into());
            }
            _ => {}
        }
        for c in &def.constraints {
            let problem = match c {
                Constraint::NonEmpty => value.is_empty().then(|| "Required.".to_string()),
                Constraint::NonEmptyWhen(cond) => {
                    (cond.eval(self) && value.is_empty()).then(|| "Required.".to_string())
                }
                Constraint::MaxLen(n) => (value.as_str().chars().count() > *n)
                    .then(|| format!("At most {n} characters.")),
                Constraint::Custom(check) => check(value).err(),
            };
            if problem.is_some() {
                return problem;
            }
        }
        None
    }
}
