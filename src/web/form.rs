use serde::{Deserialize, Serialize};

/// A form definition editable in the web interface.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Form {
    pub revision: i64,
    pub title: String,
    pub fields: Vec<Field>,
}

/// One user supplied form field.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Field {
    /// Immutable server-issued identity. Absent only in requests from older
    /// clients and in the portable record package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub label: String,
    pub kind: String,
    pub required: bool,
    /// Allowed values, present on "choice" fields only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
}

impl Form {
    pub fn valid(&self) -> bool {
        self.valid_shape() && self.unique_labels()
    }

    /// Shape, limits and field kinds without checking cross-field label uniqueness.
    pub fn valid_shape(&self) -> bool {
        let title = self.title.trim();
        if self.revision < 1
            || title != self.title
            || title.is_empty()
            || has_controls(title)
            || char_count(title) > 80
        {
            return false;
        }
        if !(1..=32).contains(&self.fields.len()) {
            return false;
        }
        self.fields.iter().all(|field| {
            let label = field.label.trim();
            label == field.label
                && !label.is_empty()
                && !has_controls(label)
                && char_count(label) <= 80
                && match field.kind.as_str() {
                    "choice" => field.options.as_deref().is_some_and(valid_options),
                    "text" | "number" | "date" | "checkbox" | "reference" => {
                        field.options.is_none()
                    }
                    _ => false,
                }
        })
    }

    pub fn unique_labels(&self) -> bool {
        let mut labels = std::collections::HashSet::new();
        self.fields
            .iter()
            .all(|field| labels.insert(field.label.to_lowercase()))
    }

    /// Shape and label uniqueness, allowing a duplicate label group only when
    /// at most one field in the group is outside `inherit_labels` (so a
    /// validated revert collision can reach layer composition and return 409).
    pub fn valid_with_inherit_labels(&self, inherit_labels: &[String]) -> bool {
        if !self.valid_shape() {
            return false;
        }
        if inherit_labels.is_empty() {
            return self.unique_labels();
        }
        let inherit: std::collections::HashSet<&str> =
            inherit_labels.iter().map(String::as_str).collect();
        let mut non_inherit_labels = std::collections::HashSet::new();
        self.fields.iter().all(|field| {
            let is_inherited = field.id.as_deref().is_some_and(|id| inherit.contains(id));
            is_inherited || non_inherit_labels.insert(field.label.to_lowercase())
        })
    }

    /// Positions of the fields whose values are record IDs.
    pub fn references(&self) -> impl Iterator<Item = usize> + '_ {
        self.fields
            .iter()
            .enumerate()
            .filter(|(_, field)| field.kind == "reference")
            .map(|(i, _)| i)
    }

    pub fn starter(app: &str) -> Self {
        Self {
            revision: 1,
            title: app.to_owned(),
            fields: vec![Field {
                id: None,
                label: "Item".to_owned(),
                kind: "text".to_owned(),
                required: true,
                options: None,
            }],
        }
    }
}

fn valid_options(options: &[String]) -> bool {
    let mut seen = std::collections::HashSet::new();
    (2..=30).contains(&options.len())
        && options.iter().all(|option| {
            option.trim() == option
                && !has_controls(option)
                && (1..=80).contains(&char_count(option))
                && seen.insert(option)
        })
}

fn has_controls(value: &str) -> bool {
    value.chars().any(char::is_control)
}

fn char_count(value: &str) -> usize {
    value.chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_is_valid() {
        let form = Form::starter("inventory");
        assert!(form.valid());
        assert_eq!(form.revision, 1);
        assert_eq!(form.fields[0].label, "Item");
    }

    #[test]
    fn validates_form_rules() {
        let mut form = Form::starter("inventory");
        form.fields.push(form.fields[0].clone());
        assert!(!form.valid());
        form.fields[1].label = "Count".to_owned();
        form.fields[1].kind = "bogus".to_owned();
        assert!(!form.valid());
        form.fields[1].kind = "number".to_owned();
        assert!(form.valid());
    }

    #[test]
    fn choice_options_are_bounded_and_exclusive_to_choice() {
        let mut form = Form::starter("inventory");
        let check = |form: &mut Form, kind: &str, options: Option<Vec<String>>| {
            form.fields[0].kind = kind.to_owned();
            form.fields[0].options = options;
            form.valid()
        };
        let list = |n: usize| Some((0..n).map(|i| format!("o{i}")).collect::<Vec<_>>());
        let pair = |a: &str, b: &str| Some(vec![a.to_owned(), b.to_owned()]);
        assert!(check(&mut form, "choice", list(2)));
        assert!(check(&mut form, "choice", list(30)));
        assert!(check(&mut form, "choice", pair("a", &"x".repeat(80))));
        for options in [
            None,
            list(1),
            list(31),
            pair("a", "a"),
            pair("a", ""),
            pair("a", " b"),
            pair("a", "b\nc"),
            pair("a", &"x".repeat(81)),
        ] {
            assert!(!check(&mut form, "choice", options));
        }
        assert!(check(&mut form, "reference", None));
        assert!(!check(&mut form, "reference", list(2)));
        assert!(!check(&mut form, "text", Some(Vec::new())));
    }

    #[test]
    fn old_field_shape_is_preserved() {
        let body = serde_json::to_string(&Form::starter("inventory")).unwrap();
        assert!(!body.contains("options"));
    }

    #[test]
    fn serde_rejects_unknown_fields() {
        assert!(serde_json::from_str::<Form>(
            r#"{"revision":1,"title":"Inventory","fields":[{"label":"Item","kind":"text","required":true,"extra":1}]}"#
        )
        .is_err());
    }
}
