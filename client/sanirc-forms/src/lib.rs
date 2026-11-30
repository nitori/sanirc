//! The form engine (`docs/client/configuration/forms.md`).
//!
//! A form has a **contract** defined in code ([`Contract`]: its fields, their
//! types and constraints) and a **layout** in TOML ([`Layout`]: grouping,
//! labels, widgets, conditions). [`Form::load`] parses a layout and checks it
//! against the contract; a [`Draft`] holds the values being edited.
//!
//! Nothing here knows about IRC, files or a UI toolkit.

mod condition;
mod contract;
mod layout;
mod suggest;
mod validate;
mod value;

pub use condition::Condition;
pub use contract::{Constraint, Contract, EnumOption, FieldDef, FieldType};
pub use layout::{
    ActionItem, FieldItem, Fieldset, FormKind, Item, Layout, Page, RepeatItem, RepeatStyle, Widget,
};
pub use validate::{Finding, Severity};
pub use value::{Draft, FieldError, Record, SecretEdit, Value};

/// A contract together with a layout that has been checked against it.
#[derive(Debug)]
pub struct Form {
    pub contract: Contract,
    pub layout: Layout,
    /// Warnings and notes found while loading (errors prevent loading).
    pub findings: Vec<Finding>,
}

impl Form {
    /// Parse `layout` and validate it against `contract`. Any error makes the
    /// form unusable; warnings are kept in [`Form::findings`].
    pub fn load(contract: Contract, layout: &str) -> Result<Self, Vec<Finding>> {
        let (layout, mut findings) = Layout::parse(layout)?;
        findings.extend(validate::validate(&contract, &layout));
        if findings.iter().any(|f| f.severity == Severity::Error) {
            return Err(findings);
        }
        Ok(Self {
            contract,
            layout,
            findings,
        })
    }

    /// A draft with the contract defaults, overridden by `values`.
    pub fn draft(&self, values: impl IntoIterator<Item = (String, Value)>) -> Draft {
        Draft::new(&self.contract, values)
    }

    /// Validation errors of `draft`, for fields that are currently visible
    /// (a hidden-by-condition field can't be fixed by the user).
    pub fn errors(&self, draft: &Draft) -> Vec<FieldError> {
        draft
            .errors(&self.contract)
            .into_iter()
            .filter(|e| self.is_visible(&e.field, draft))
            .collect()
    }

    /// Whether the user can see `field`, given the draft's values.
    pub fn is_visible(&self, field: &str, draft: &Draft) -> bool {
        self.layout.is_shown(field, draft)
    }

    /// Set the fields the layout forces with a hidden `value`. Call before
    /// saving a draft.
    pub fn apply_hidden_values(&self, draft: &mut Draft) {
        for item in self.layout.field_items() {
            if let (true, Some(value)) = (item.hidden, &item.value)
                && let Some(def) = self.contract.field(&item.field)
                && let Some(v) = Value::from_toml(&def.ty, value)
            {
                draft.set(&item.field, v);
            }
        }
    }
}
