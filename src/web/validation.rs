use super::form::Form;

/// Validate typed record values against the saved form definition.
pub fn valid(form: &Form, values: &[serde_json::Value]) -> bool {
    if !form.valid() || values.len() != form.fields.len() {
        return false;
    }

    form.fields.iter().zip(values).all(|(field, value)| {
        if value.is_null() {
            return !field.required;
        }
        match field.kind.as_str() {
            "text" => value.as_str().is_some_and(|text| {
                !text.trim().is_empty()
                    && !text.chars().any(char::is_control)
                    && text.chars().count() <= 500
            }),
            "number" => value
                .as_number()
                .is_some_and(|number| number.as_f64().is_some_and(f64::is_finite)),
            "date" => value.as_str().is_some_and(valid_date),
            "checkbox" => value
                .as_bool()
                .is_some_and(|checked| !field.required || checked),
            _ => false,
        }
    })
}

fn valid_date(date: &str) -> bool {
    let bytes = date.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if !bytes
        .iter()
        .enumerate()
        .all(|(i, byte)| i == 4 || i == 7 || byte.is_ascii_digit())
    {
        return false;
    }
    let year = date[0..4].parse::<u32>().unwrap();
    let month = date[5..7].parse::<u32>().unwrap();
    let day = date[8..10].parse::<u32>().unwrap();
    if year == 0 || !(1..=12).contains(&month) {
        return false;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    (1..=days).contains(&day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn date_form() -> Form {
        Form {
            revision: 1,
            title: "Dates".into(),
            fields: vec![super::super::form::Field {
                label: "Date".into(),
                kind: "date".into(),
                required: true,
            }],
        }
    }

    #[test]
    fn validates_gregorian_boundaries() {
        let form = date_form();
        for date in ["0001-01-01", "9999-12-31", "2000-02-29", "2024-02-29"] {
            assert!(valid(&form, &[json!(date)]), "{date}");
        }
        for date in [
            "0000-01-01",
            "1900-02-29",
            "2023-02-29",
            "2024-04-31",
            "2024-13-01",
            "2024-1-01",
            "2024-02-00",
        ] {
            assert!(!valid(&form, &[json!(date)]), "{date}");
        }
    }
}
