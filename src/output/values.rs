//! Field values as the text a report prints, in the reader's language.
use crate::data::decimal::Decimal;
use crate::data::view::{date_parts, utc_datetime};
use serde_json::Value;
use std::sync::LazyLock;

static ENGLISH: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("locales/en.json")).unwrap_or_default());
static THAI: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("locales/th.json")).unwrap_or_default());

/// The reader's language as far as formatting goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Language {
    thai: bool,
}

impl Language {
    pub fn of(locale: &str) -> Self {
        Self {
            thai: locale.split(['-', '_']).next() == Some("th"),
        }
    }

    pub fn word(self, key: &str) -> &'static str {
        let table = if self.thai { &THAI } else { &ENGLISH };
        table.get(key).and_then(Value::as_str).unwrap_or("")
    }

    /// A stored date or datetime without a format. Thai readers get the
    /// Buddhist year; others get the stored ISO text.
    pub fn date(self, text: &str) -> String {
        if !self.thai {
            return text.to_string();
        }
        if let Some((year, month, day)) = date_parts(text) {
            return format!("{day:02}/{month:02}/{}", year + 543);
        }
        match utc_datetime(text).as_deref().and_then(split_datetime) {
            Some(((year, month, day), clock)) => {
                format!("{day:02}/{month:02}/{} {clock}", year + 543)
            }
            None => text.to_string(),
        }
    }
}

/// Date parts and `HH:MM` of a normalized UTC datetime.
fn split_datetime(text: &str) -> Option<((i64, u32, u32), &str)> {
    Some((date_parts(text.get(..10)?)?, text.get(11..16)?))
}

/// Number text of a JSON number, without binary noise.
pub fn number_text(value: &Value) -> Option<String> {
    let number = value.as_number()?;
    if let Some(whole) = number.as_i64() {
        return Some(whole.to_string());
    }
    Some(Decimal::from_f64(number.as_f64()?)?.to_string())
}

/// Applies the report format tokens `#,##0(.00)` and `dd/MM/yyyy( HH:mm)`.
/// `None` when the token or the value does not fit.
pub fn apply_format(value: &Value, format: &str) -> Option<String> {
    if let Some(rest) = format.strip_prefix("#,##0") {
        let digits = match rest {
            "" => 0,
            _ => {
                let zeros = rest.strip_prefix('.')?;
                if zeros.is_empty() || zeros.len() > 10 || !zeros.bytes().all(|b| b == b'0') {
                    return None;
                }
                zeros.len() as u32
            }
        };
        let text = match value {
            Value::String(text) => text.clone(),
            other => number_text(other)?,
        };
        return Decimal::parse(&text)?.grouped(digits);
    }
    if format == "dd/MM/yyyy" || format == "dd/MM/yyyy HH:mm" {
        let text = value.as_str()?;
        let ((year, month, day), clock) = match date_parts(text) {
            Some(parts) => (parts, "00:00".to_string()),
            None => {
                let normalized = utc_datetime(text)?;
                let (parts, clock) = split_datetime(&normalized)?;
                (parts, clock.to_string())
            }
        };
        let date = format!("{day:02}/{month:02}/{year}");
        return Some(if format.ends_with("HH:mm") {
            format!("{date} {clock}")
        } else {
            date
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Emu `reports.test.ts`: supported number and date tokens.
    #[test]
    fn formats_supported_number_and_date_tokens() {
        let format = |value, token| apply_format(&value, token);
        assert_eq!(
            format(json!(1234.5), "#,##0.00").as_deref(),
            Some("1,234.50")
        );
        assert_eq!(
            format(json!("2026-08-15T13:45:00Z"), "dd/MM/yyyy HH:mm").as_deref(),
            Some("15/08/2026 13:45")
        );
        assert_eq!(
            format(json!("2026-08-15"), "dd/MM/yyyy").as_deref(),
            Some("15/08/2026")
        );
        assert_eq!(format(json!("soon"), "dd/MM/yyyy"), None);
        assert_eq!(format(json!(1), "0.00"), None);
    }

    #[test]
    fn dates_and_words_follow_the_reader() {
        let thai = Language::of("th-TH");
        assert_eq!(thai.date("2026-08-15"), "15/08/2569");
        assert_eq!(thai.date("2026-08-15T13:45:00.000Z"), "15/08/2569 13:45");
        assert_eq!(Language::of("en").date("2026-08-15"), "2026-08-15");
        for key in ["yes", "no", "cut", "linesCut"] {
            assert!(!thai.word(key).is_empty() && !Language::of("en").word(key).is_empty());
        }
    }
}
