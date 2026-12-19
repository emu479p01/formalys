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
    pub label: String,
    pub kind: String,
    pub required: bool,
}

impl Form {
    pub fn valid(&self) -> bool {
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
        let mut labels = std::collections::HashSet::new();
        self.fields.iter().all(|field| {
            let label = field.label.trim();
            label == field.label
                && !label.is_empty()
                && !has_controls(label)
                && char_count(label) <= 80
                && labels.insert(label.to_lowercase())
                && matches!(field.kind.as_str(), "text" | "number" | "date" | "checkbox")
        })
    }

    pub fn starter(app: &str) -> Self {
        Self {
            revision: 1,
            title: app.to_owned(),
            fields: vec![Field {
                label: "Item".to_owned(),
                kind: "text".to_owned(),
                required: true,
            }],
        }
    }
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
    fn serde_rejects_unknown_fields() {
        assert!(serde_json::from_str::<Form>(
            r#"{"revision":1,"title":"Inventory","fields":[{"label":"Item","kind":"text","required":true,"extra":1}]}"#
        )
        .is_err());
    }
}
