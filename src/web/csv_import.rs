use super::{
    db::{Error, Result, digest, random},
    fields,
    form::Form,
    records::{Access, FORBIDDEN},
    validation,
};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Number, Value, json};

const MAX_ROWS: usize = 100;
/// Leaves room for the request envelope inside the 32 KiB body limit.
const MAX_BYTES: usize = 24_000;
const PREVIEW_SECONDS: i64 = 600;
const SYNTAX: Error = Error(422, "invalid csv syntax");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    pub csv: String,
    pub token: Option<String>,
}

/// RFC 4180 rows: optional BOM, CRLF or LF, quoted `""` escapes.
fn parse(csv: &str) -> Result<Vec<Vec<String>>> {
    let csv = csv.strip_prefix('\u{feff}').unwrap_or(csv);
    if csv.is_empty() {
        return Ok(Vec::new());
    }
    let b = csv.as_bytes();
    let mut i = 0;
    let mut rows = Vec::new();
    while i < b.len() {
        let mut row = Vec::new();
        loop {
            let (field, next) = parse_field(csv, i)?;
            row.push(field);
            i = next;
            if i == b.len() {
                rows.push(row);
                return Ok(rows);
            }
            match b[i] {
                b',' => {
                    i += 1;
                    if i == b.len() {
                        row.push(String::new());
                        rows.push(row);
                        return Ok(rows);
                    }
                }
                b'\n' => {
                    i += 1;
                    rows.push(row);
                    break;
                }
                b'\r' if b.get(i + 1) == Some(&b'\n') => {
                    i += 2;
                    rows.push(row);
                    break;
                }
                _ => return Err(SYNTAX),
            }
        }
    }
    Ok(rows)
}

fn parse_field(csv: &str, start: usize) -> Result<(String, usize)> {
    let b = csv.as_bytes();
    if start >= b.len() {
        return Ok((String::new(), start));
    }
    if b[start] == b'"' {
        let mut i = start + 1;
        let mut out = String::new();
        let mut chunk = i;
        while i < b.len() {
            let ch = csv[i..].chars().next().ok_or(SYNTAX)?;
            if ch == '"' {
                out.push_str(&csv[chunk..i]);
                let after = i + 1;
                if b.get(after) == Some(&b'"') {
                    out.push('"');
                    i = after + 1;
                    chunk = i;
                    continue;
                }
                return Ok((out, after));
            }
            i += ch.len_utf8();
        }
        return Err(SYNTAX);
    }
    let mut i = start;
    while i < b.len() && !matches!(b[i], b',' | b'\n' | b'\r') {
        if b[i] == b'"' {
            return Err(SYNTAX);
        }
        i += 1;
    }
    Ok((csv[start..i].to_owned(), i))
}

/// `true` when a leading `ID` column is present and ignored.
fn headers(header: &[String], form: &Form) -> Result<bool> {
    let labels = || form.fields.iter().map(|f| f.label.as_str());
    if header.iter().map(String::as_str).eq(labels()) {
        return Ok(false);
    }
    if header.first().map(String::as_str) == Some("ID")
        && header[1..].iter().map(String::as_str).eq(labels())
    {
        return Ok(true);
    }
    Err(Error(422, "csv headers do not match form fields"))
}

fn convert(kind: &str, cell: &str) -> Result<Value> {
    if cell.is_empty() {
        return Ok(Value::Null);
    }
    match kind {
        "number" => {
            let n: f64 = cell
                .trim()
                .parse()
                .ok()
                .filter(|n: &f64| n.is_finite())
                .ok_or(Error(422, "invalid number in csv"))?;
            Number::from_f64(n)
                .map(Value::Number)
                .ok_or(Error(422, "invalid number in csv"))
        }
        "checkbox" => match cell.trim().to_ascii_lowercase().as_str() {
            "yes" | "true" | "1" => Ok(Value::Bool(true)),
            "no" | "false" | "0" => Ok(Value::Bool(false)),
            _ => Err(Error(422, "invalid checkbox in csv")),
        },
        "reference" => {
            let digits = cell.strip_prefix('#').unwrap_or(cell);
            let id = (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
                .then(|| digits.parse::<i64>().ok())
                .flatten()
                .filter(|id| *id > 0)
                .ok_or(Error(422, "invalid reference in csv"))?;
            Ok(json!(id))
        }
        _ => Ok(Value::String(cell.to_owned())),
    }
}

fn rows(form: &Form, csv: &str) -> Result<(Vec<Vec<Value>>, bool)> {
    if csv.len() > MAX_BYTES {
        return Err(Error(413, "csv import is larger than 24000 bytes"));
    }
    let table = parse(csv)?;
    let Some(header) = table.first() else {
        return Err(Error(422, "csv headers do not match form fields"));
    };
    let ignored = headers(header, form)?;
    let data = &table[1..];
    if data.is_empty() {
        return Err(Error(422, "csv has no records"));
    }
    if data.len() > MAX_ROWS {
        return Err(Error(422, "csv import is limited to 100 rows"));
    }
    let width = header.len();
    let skip = usize::from(ignored);
    let mut converted = Vec::with_capacity(data.len());
    for row in data {
        if row.len() != width {
            return Err(Error(422, "csv row column count mismatch"));
        }
        let cells = &row[skip..];
        if cells.len() != form.fields.len() {
            return Err(Error(422, "csv row column count mismatch"));
        }
        let values = form
            .fields
            .iter()
            .zip(cells)
            .map(|(field, cell)| convert(&field.kind, cell))
            .collect::<Result<Vec<_>>>()?;
        converted.push(values);
    }
    Ok((converted, ignored))
}

fn canonical(rows: &[Vec<Value>]) -> Result<String> {
    serde_json::to_string(rows).map_err(|_| Error(500, "could not encode csv rows"))
}

fn package_digest(canonical: &str) -> Vec<u8> {
    digest(&format!("csv:{canonical}"))
}

fn checked(form: &Form, rows: &[Vec<Value>]) -> Result<()> {
    if rows.iter().all(|values| validation::valid(form, values)) {
        Ok(())
    } else {
        Err(Error(422, "csv row failed form validation"))
    }
}

fn references_exist(db: &Connection, app: &str, form: &Form, rows: &[Vec<Value>]) -> Result<()> {
    for values in rows {
        for i in form.references() {
            if let Some(id) = values[i].as_i64()
                && !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM records WHERE app=? AND id=?)",
                    params![app, id],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Err(Error(422, "referenced record does not exist"));
            }
        }
    }
    Ok(())
}

impl Access<'_> {
    /// Without a token this previews the batch, with one it applies that preview once.
    pub(super) fn import_csv(&self, db: &Connection, form: &Form, import: Import) -> Result<Value> {
        if !self.write {
            return Err(FORBIDDEN);
        }
        let Import { csv, token } = import;
        let (converted, ignored) = rows(form, &csv)?;
        let body = canonical(&converted)?;
        let package = package_digest(&body);
        if let Some(token) = &token {
            let consumed = db.execute(
                "DELETE FROM import_previews WHERE user=? AND token=? AND app=? AND package=?
                AND revision=? AND expires>unixepoch()",
                params![self.user, digest(token), self.app, package, form.revision],
            )?;
            if consumed != 1 {
                return Err(Error(409, "preview expired or changed, preview again"));
            }
        }
        checked(form, &converted)?;
        references_exist(db, self.app, form, &converted)?;
        let count = converted.len();
        if token.is_none() {
            db.execute(
                "DELETE FROM import_previews WHERE user=? AND app=? AND expires<=unixepoch()",
                params![self.user, self.app],
            )?;
            let token = random()?;
            db.execute(
                "INSERT OR REPLACE INTO import_previews VALUES(?,?,?,?,?,unixepoch()+?)",
                params![
                    self.user,
                    digest(&token),
                    self.app,
                    package,
                    form.revision,
                    PREVIEW_SECONDS
                ],
            )?;
            return Ok(json!({
                "token": token,
                "count": count,
                "revision": form.revision,
                "ignored_id_column": ignored
            }));
        }
        for values in converted {
            db.execute(
                "INSERT INTO records(app,version,form_revision,body) VALUES(?,1,?,?)",
                params![self.app, form.revision, fields::keyed(form, &values)],
            )?;
        }
        Ok(json!({"ok":true,"imported":count,"revision":form.revision}))
    }
}

#[cfg(test)]
mod tests {
    use super::super::form::Field;
    use super::*;

    fn text_form() -> Form {
        Form {
            revision: 1,
            title: "T".into(),
            fields: vec![Field {
                id: None,
                label: "Item".into(),
                kind: "text".into(),
                required: true,
                options: None,
            }],
        }
    }

    #[test]
    fn parser_reads_bom_quotes_and_newlines() {
        let csv = "\u{feff}\"Item\"\r\n\"say \"\"hi\"\",\nbye\"\r\n";
        let table = parse(csv).unwrap();
        assert_eq!(table, vec![vec!["Item"], vec!["say \"hi\",\nbye"]]);
        assert_eq!(
            parse("Item\na,b").unwrap(),
            vec![vec!["Item"], vec!["a", "b"]]
        );
        assert_eq!(parse("\"Item").unwrap_err().1, "invalid csv syntax");
        assert_eq!(parse("\"Item\"x\n").unwrap_err().1, "invalid csv syntax");
        assert_eq!(parse("It\"em\n").unwrap_err().1, "invalid csv syntax");
    }

    #[test]
    fn conversion_never_echoes_cells() {
        let form = text_form();
        let err = rows(&form, "Item\n").unwrap_err();
        assert_eq!(err.1, "csv has no records");
        let err = rows(&form, "Name\nx\n").unwrap_err();
        assert_eq!(err.1, "csv headers do not match form fields");
        assert!(!err.1.contains("Name") && !err.1.contains('x'));
    }
}
