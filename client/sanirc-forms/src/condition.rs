//! `visible_if` / `enabled_if`: a deliberately small, fixed condition language.

use serde::Deserialize;

use crate::value::Draft;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Condition {
    All {
        all: Vec<Condition>,
    },
    Any {
        any: Vec<Condition>,
    },
    Equals {
        field: String,
        equals: toml::Value,
    },
    NotEquals {
        field: String,
        not_equals: toml::Value,
    },
    In {
        field: String,
        #[serde(rename = "in")]
        values: Vec<toml::Value>,
    },
}

impl Condition {
    pub fn equals(field: &str, value: impl Into<toml::Value>) -> Self {
        Self::Equals {
            field: field.to_string(),
            equals: value.into(),
        }
    }

    pub fn eval(&self, draft: &Draft) -> bool {
        match self {
            Condition::All { all } => all.iter().all(|c| c.eval(draft)),
            Condition::Any { any } => any.iter().any(|c| c.eval(draft)),
            Condition::Equals { field, equals } => draft.get(field).matches_toml(equals),
            Condition::NotEquals { field, not_equals } => {
                !draft.get(field).matches_toml(not_equals)
            }
            Condition::In { field, values } => {
                values.iter().any(|v| draft.get(field).matches_toml(v))
            }
        }
    }

    /// Every comparison in the condition: the field and the values it is
    /// compared with.
    pub fn comparisons(&self) -> Vec<(&str, Vec<&toml::Value>)> {
        match self {
            Condition::All { all: list } | Condition::Any { any: list } => {
                list.iter().flat_map(Condition::comparisons).collect()
            }
            Condition::Equals { field, equals: v }
            | Condition::NotEquals {
                field,
                not_equals: v,
            } => {
                vec![(field.as_str(), vec![v])]
            }
            Condition::In { field, values } => vec![(field.as_str(), values.iter().collect())],
        }
    }
}
