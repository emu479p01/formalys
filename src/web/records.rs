use super::{
    csv_import::Import as CsvImport,
    db::{self, Error, Result},
    fields,
    form::Form,
    transfer::Import,
    validation,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Page {
    page: Option<u32>,
    q: Option<String>,
    sort: Option<String>,
    dir: Option<String>,
    field: Option<String>,
    value: Option<String>,
    blank: Option<String>,
}
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Search {
    q: Option<String>,
    sort: Option<String>,
    dir: Option<String>,
    field: Option<String>,
    value: Option<String>,
    blank: Option<String>,
}
/// The summary takes the search only, never a sort.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    q: Option<String>,
    field: Option<String>,
    value: Option<String>,
    blank: Option<String>,
}
/// A validated filter on one choice or checkbox field.
pub(super) struct Filter {
    pub(super) field: usize,
    /// The field's JSON path inside a record body.
    path: String,
    pub(super) by: Match,
}
pub(super) enum Match {
    Text(String),
    Bool(bool),
    Blank,
}
impl Filter {
    /// `field`, then exactly one of `value` or `blank=true`; none of them is optional.
    pub(super) fn parse(
        form: &Form,
        field: Option<&str>,
        value: Option<&str>,
        blank: Option<&str>,
    ) -> Result<Option<Self>> {
        let bad = Error(422, "invalid filter");
        let Some(t) = field else {
            return if value.is_none() && blank.is_none() {
                Ok(None)
            } else {
                Err(bad)
            };
        };
        let field = match t.parse::<usize>() {
            Ok(i)
                if !t.is_empty()
                    && t.len() <= 2
                    && t.bytes().all(|b| b.is_ascii_digit())
                    && (t == "0" || !t.starts_with('0'))
                    && i < form.fields.len() =>
            {
                i
            }
            _ => return Err(bad),
        };
        let f = &form.fields[field];
        let by = match (value, blank) {
            (None, Some("true")) if matches!(f.kind.as_str(), "choice" | "checkbox") => {
                Match::Blank
            }
            (Some(v), None) => match f.kind.as_str() {
                "choice"
                    if f.options
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .any(|o| o == v) =>
                {
                    Match::Text(v.to_string())
                }
                "checkbox" if v == "true" || v == "false" => Match::Bool(v == "true"),
                _ => return Err(bad),
            },
            _ => return Err(bad),
        };
        let path = fields::path(f);
        Ok(Some(Self { field, path, by }))
    }
    fn json(filter: Option<&Self>) -> Value {
        match filter {
            None => Value::Null,
            Some(Self { field, by, .. }) => match by {
                Match::Text(v) => json!({"field":field,"value":v}),
                Match::Bool(b) => json!({"field":field,"value":b}),
                Match::Blank => json!({"field":field,"blank":true}),
            },
        }
    }
    /// The extra WHERE condition; the JSON path is parameter `?{n}`, a choice
    /// value `?{n+1}`. Only fixed text is formatted into the SQL.
    fn sql(&self, n: usize) -> String {
        match &self.by {
            Match::Text(_) => format!(
                " AND json_type(body,?{n})='text' AND json_extract(body,?{n})=?{}",
                n + 1
            ),
            Match::Bool(b) => format!(" AND json_type(body,?{n})='{b}'"),
            Match::Blank => format!(" AND json_extract(body,?{n}) IS NULL"),
        }
    }
    fn args(&self) -> Vec<rusqlite::types::Value> {
        let mut args = vec![rusqlite::types::Value::from(self.path.clone())];
        if let Match::Text(v) = &self.by {
            args.push(v.clone().into());
        }
        args
    }
}
fn where_clause(filter: Option<&Filter>, n: usize) -> String {
    format!("{MATCHING}{}", filter.map_or(String::new(), |f| f.sql(n)))
}
/// A validated ordering: record id (`None`) or a field index, ascending or descending.
#[derive(Clone, Copy)]
pub(super) struct Sort {
    by: Option<usize>,
    desc: bool,
}
impl Sort {
    pub(super) fn parse(form: &Form, sort: Option<&str>, dir: Option<&str>) -> Result<Self> {
        let bad = Error(422, "invalid sort");
        let desc = match dir {
            None | Some("desc") => true,
            Some("asc") => false,
            Some(_) => return Err(bad),
        };
        let by = match sort {
            None | Some("id") => None,
            Some(t)
                if !t.is_empty()
                    && t.len() <= 2
                    && t.bytes().all(|b| b.is_ascii_digit())
                    && (t == "0" || !t.starts_with('0')) =>
            {
                match t.parse::<usize>() {
                    Ok(i) if i < form.fields.len() => Some(i),
                    _ => return Err(bad),
                }
            }
            Some(_) => return Err(bad),
        };
        Ok(Self { by, desc })
    }
    fn json(self) -> Value {
        json!({"by":self.by.map_or(json!("id"),|i| json!(i)),
            "dir":if self.desc {"desc"} else {"asc"}})
    }
    /// The ORDER BY list; the field's JSON path is bound as parameter `?{n}`
    /// (see `path`), and the direction is one of two literals.
    fn order(self, form: &Form, n: usize) -> String {
        let dir = if self.desc { "DESC" } else { "ASC" };
        let Some(i) = self.by else {
            return format!("id {dir}");
        };
        let v = format!("json_extract(body,?{n})");
        let key = match form.fields[i].kind.as_str() {
            "text" | "choice" => format!("lower({v}) {dir},{v} {dir}"),
            _ => format!("{v} {dir}"),
        };
        format!("({v} IS NULL),{key},id {dir}")
    }
    fn path(self, form: &Form) -> Option<String> {
        self.by.map(|i| fields::path(&form.fields[i]))
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "op", rename_all = "lowercase")]
enum Change {
    Create {
        revision: i64,
        values: Vec<Value>,
    },
    Update {
        id: i64,
        version: i64,
        revision: i64,
        values: Vec<Value>,
    },
    Delete {
        id: i64,
        version: i64,
        revision: i64,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    user: String,
    editor: bool,
}

pub enum Request {
    List(Page),
    /// `None` when the query string did not parse, so the refusal is audited.
    Report(Option<Search>),
    /// Same rules as `Report`; the reply is `{"filename","csv"}`.
    ReportCsv(Option<Search>),
    /// Same rules as `Report`; counts of choice and checkbox values.
    ReportSummary(Option<Summary>),
    Change(Vec<u8>),
    Members,
    Grant(Vec<u8>),
    Manage(Vec<u8>),
    Catalog,
    SaveCatalog(Vec<u8>),
    Export,
    Import(Vec<u8>),
    ImportCsv(Vec<u8>),
    Views,
    ChangeView(Vec<u8>),
}
pub struct Access<'a> {
    pub app: &'a str,
    pub user: &'a str,
    pub admin: bool,
    pub design: bool,
    pub dev: bool,
    pub write: bool,
}
pub(super) const FORBIDDEN: Error = Error(403, "permission denied");
const STALE: Error = Error(409, "record or form changed, refresh before retrying");
type Rows = (Sort, Option<Filter>, Vec<(i64, Vec<Value>)>);
const REPORT_ROWS: usize = 250;
const SUMMARY_ROWS: usize = 10_000;
const REPORT_BYTES: usize = 2 * 1024 * 1024;
/// Records of app ?1 holding the literal text ?2 in any value.
const MATCHING: &str = "FROM records WHERE app=?1 AND (?2='' OR EXISTS(
    SELECT 1 FROM json_each(records.body)
    WHERE instr(lower(CASE type WHEN 'true' THEN 'true' WHEN 'false' THEN 'false'
        ELSE CAST(value AS TEXT) END),lower(?2))>0))";
fn search_text(search: Option<Search>, form: &Form) -> Result<(String, Sort, Option<Filter>)> {
    let search = search.ok_or(Error(422, "invalid query"))?;
    let q = search.q.unwrap_or_default();
    if !searchable(&q) {
        return Err(Error(422, "invalid search"));
    }
    let sort = Sort::parse(form, search.sort.as_deref(), search.dir.as_deref())?;
    let filter = Filter::parse(
        form,
        search.field.as_deref(),
        search.value.as_deref(),
        search.blank.as_deref(),
    )?;
    Ok((q, sort, filter))
}
pub(super) fn searchable(q: &str) -> bool {
    q.chars().count() <= 100 && !q.chars().any(char::is_control)
}

impl Access<'_> {
    pub fn run(&self, db: &Connection, form: &Form, request: Request) -> Result<Value> {
        let mut action = "record.change";
        let mut target = None;
        let result = match request {
            Request::List(page) => return self.list(db, form, page),
            Request::Report(search) => {
                action = "report.read";
                self.report(db, form, search)
            }
            Request::ReportCsv(search) => {
                action = "report.export";
                self.report_csv(db, form, search)
            }
            Request::ReportSummary(search) => {
                action = "report.summary";
                self.report_summary(db, form, search)
            }
            Request::Views => return self.views(db, form),
            Request::ChangeView(bytes) => {
                action = "view.change";
                self.change_view(db, form, &bytes, &mut action, &mut target)
            }
            Request::Catalog => return self.catalog(db),
            Request::Export => return self.export(db, form),
            Request::SaveCatalog(bytes) => {
                action = "catalog.save";
                self.save_catalog(db, &bytes)
            }
            Request::Import(bytes) => {
                let import = serde_json::from_slice::<Import>(&bytes);
                action = match &import {
                    Ok(i) if i.token.is_none() => "import.preview",
                    _ => "record.import",
                };
                match import {
                    _ if !self.write => Err(FORBIDDEN),
                    Ok(import) => self.import(db, form, import),
                    Err(_) => Err(Error(422, "invalid import request")),
                }
            }
            Request::ImportCsv(bytes) => {
                let import = serde_json::from_slice::<CsvImport>(&bytes);
                action = match &import {
                    Ok(i) if i.token.is_none() => "record.import_csv.preview",
                    _ => "record.import_csv.apply",
                };
                match import {
                    _ if !self.write => Err(FORBIDDEN),
                    Ok(import) => self.import_csv(db, form, import),
                    Err(_) => Err(Error(422, "invalid csv import request")),
                }
            }
            Request::Members if self.admin => return self.members(db),
            Request::Members => {
                action = "members.read";
                Err(FORBIDDEN)
            }
            Request::Grant(bytes) => {
                action = "member.change";
                let grant = serde_json::from_slice::<Grant>(&bytes);
                if let Ok(g) = &grant
                    && formalys::validate_identifier(&g.user).is_ok()
                {
                    target = Some(g.user.clone());
                    action = if g.editor {
                        "member.grant"
                    } else {
                        "member.revoke"
                    };
                }
                match grant {
                    _ if !self.admin || !self.dev => Err(FORBIDDEN),
                    Ok(g) if target.is_some() && g.user != self.user => {
                        let count = db.execute(
                            "UPDATE principals SET editor=? WHERE user=? AND app=?
                            AND role='viewer' AND app_admin=0",
                            params![g.editor, g.user, self.app],
                        )?;
                        if count == 1 {
                            let role = if g.editor { "editor" } else { "viewer" };
                            db::drop_stale_link(db, &g.user, &self.app, role)?;
                            Ok(json!({"ok":true}))
                        } else {
                            Err(FORBIDDEN)
                        }
                    }
                    Ok(_) => Err(FORBIDDEN),
                    Err(_) => Err(Error(422, "expected user and editor flag")),
                }
            }
            Request::Manage(bytes) => {
                action = "member.manage";
                let parsed = serde_json::from_slice::<super::members::Manage>(&bytes);
                if let Ok(m) = &parsed {
                    action = m.action();
                    if formalys::validate_identifier(m.user()).is_ok() {
                        target = Some(m.user().to_string());
                    }
                }
                match parsed {
                    _ if !self.admin || !self.dev => Err(FORBIDDEN),
                    Ok(_) => self.manage(db, &bytes),
                    Err(_) => Err(Error(422, "invalid member management request")),
                }
            }
            Request::Change(bytes) => {
                if !self.write {
                    Err(FORBIDDEN)
                } else {
                    match serde_json::from_slice::<Change>(&bytes) {
                        Err(_) => Err(Error(422, "invalid record request")),
                        Ok(change) => {
                            match &change {
                                Change::Create { .. } => action = "record.create",
                                Change::Update { id, .. } => {
                                    action = "record.update";
                                    target = Some(id.to_string())
                                }
                                Change::Delete { id, .. } => {
                                    action = "record.delete";
                                    target = Some(id.to_string())
                                }
                            }
                            let outcome = self.change(db, form, change);
                            if let Ok(v) = &outcome {
                                target = Some(v["id"].to_string())
                            }
                            outcome
                        }
                    }
                }
            }
        };
        // The caller commits domain denials, but rolls back storage and audit failures.
        if matches!(&result, Err(Error(500.., _))) {
            return result;
        }
        db.execute(
            "INSERT INTO events(app,user,action,revision,ok,target) VALUES(?,?,?,?,?,?)",
            params![
                self.app,
                self.user,
                action,
                form.revision,
                result.is_ok(),
                target
            ],
        )?;
        result
    }
    fn change(&self, db: &Connection, form: &Form, change: Change) -> Result<Value> {
        let (revision, existing, values) = match change {
            Change::Create { revision, values } => (revision, None, Some(values)),
            Change::Update {
                id,
                version,
                revision,
                values,
            } => (revision, Some((id, version)), Some(values)),
            Change::Delete {
                id,
                version,
                revision,
            } => (revision, Some((id, version)), None),
        };
        if revision != form.revision {
            return Err(STALE);
        }
        if let Some((id, version)) = existing {
            let current: i64 = db
                .query_row(
                    "SELECT version FROM records WHERE app=? AND id=?",
                    params![self.app, id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(Error(404, "record not found"))?;
            if version != current {
                return Err(STALE);
            }
        }
        let (id, version) = if let Some(values) = values {
            if !validation::valid(form, &values) {
                return Err(Error(422, "check field types, lengths and required values"));
            }
            for i in form.references() {
                if let Some(target) = values[i].as_i64()
                    && !db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM records WHERE app=? AND id=?)",
                        params![self.app, target],
                        |r| r.get::<_, bool>(0),
                    )?
                {
                    return Err(Error(422, "referenced record not found"));
                }
            }
            let body = fields::keyed(form, &values);
            if let Some((id, version)) = existing {
                db.execute("UPDATE records SET body=?,version=version+1,form_revision=? WHERE app=? AND id=?",params![body,revision,self.app,id])?;
                (id, version + 1)
            } else {
                db.execute(
                    "INSERT INTO records(app,version,form_revision,body) VALUES(?,1,?,?)",
                    params![self.app, revision, body],
                )?;
                (db.last_insert_rowid(), 1)
            }
        } else {
            let (id, version) = existing.ok_or(Error(422, "missing record"))?;
            // A record may go while it only references itself.
            for i in form.references() {
                if db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM records
                    WHERE app=?1 AND id<>?2 AND json_extract(body,?3)=?2)",
                    params![self.app, id, fields::path(&form.fields[i])],
                    |r| r.get::<_, bool>(0),
                )? {
                    return Err(Error(409, "record is referenced by another record"));
                }
            }
            db.execute(
                "DELETE FROM records WHERE app=? AND id=?",
                params![self.app, id],
            )?;
            (id, version)
        };
        Ok(json!({"ok":true,"id":id,"version":version}))
    }
    fn list(&self, db: &Connection, form: &Form, p: Page) -> Result<Value> {
        let page = p.page.unwrap_or(1);
        let q = p.q.unwrap_or_default();
        if page == 0 || !searchable(&q) {
            return Err(Error(422, "invalid page or search"));
        }
        let sort = Sort::parse(form, p.sort.as_deref(), p.dir.as_deref())?;
        let filter = Filter::parse(
            form,
            p.field.as_deref(),
            p.value.as_deref(),
            p.blank.as_deref(),
        )?;
        let fargs = filter.as_ref().map(Filter::args).unwrap_or_default();
        let total: i64 = db.query_row(
            &format!("SELECT count(*) {}", where_clause(filter.as_ref(), 3)),
            rusqlite::params_from_iter(
                [
                    rusqlite::types::Value::from(self.app.to_string()),
                    q.clone().into(),
                ]
                .into_iter()
                .chain(fargs.iter().cloned()),
            ),
            |r| r.get(0),
        )?;
        let next = 4 + usize::from(sort.by.is_some());
        let mut stmt = db.prepare(&format!(
            "SELECT id,version,body {} ORDER BY {} LIMIT 20 OFFSET ?3",
            where_clause(filter.as_ref(), next),
            sort.order(form, 4)
        ))?;
        let mut args = vec![
            rusqlite::types::Value::from(self.app.to_string()),
            q.into(),
            (i64::from(page - 1) * 20).into(),
        ];
        args.extend(sort.path(form).map(rusqlite::types::Value::from));
        args.extend(fargs);
        let mut rows = stmt.query(rusqlite::params_from_iter(args))?;
        let mut records = Vec::new();
        while let Some(row) = rows.next()? {
            let values = fields::project(form, &row.get::<_, String>(2)?)?;
            records.push(
                json!({"id":row.get::<_,i64>(0)?,"version":row.get::<_,i64>(1)?,"values":values}),
            );
        }
        Ok(
            json!({"records":records,"page":page,"total":total,"revision":form.revision,"sort":sort.json(),"filter":Filter::json(filter.as_ref()),"can_write":self.write}),
        )
    }
    /// Newest first unless sorted; refuses instead of truncating past `REPORT_ROWS`.
    fn report_rows(&self, db: &Connection, form: &Form, search: Option<Search>) -> Result<Rows> {
        let (q, sort, filter) = search_text(search, form)?;
        let next = 3 + usize::from(sort.by.is_some());
        let mut stmt = db.prepare(&format!(
            "SELECT id,body {} ORDER BY {}",
            where_clause(filter.as_ref(), next),
            sort.order(form, 3)
        ))?;
        let mut args = vec![rusqlite::types::Value::from(self.app.to_string()), q.into()];
        args.extend(sort.path(form).map(rusqlite::types::Value::from));
        args.extend(filter.as_ref().map(Filter::args).unwrap_or_default());
        let mut rows = stmt.query(rusqlite::params_from_iter(args))?;
        let mut matches = Vec::new();
        while let Some(row) = rows.next()? {
            if matches.len() == REPORT_ROWS {
                return Err(Error(413, "report exceeds 250 records, narrow the search"));
            }
            let values = fields::project(form, &row.get::<_, String>(1)?)?;
            matches.push((row.get::<_, i64>(0)?, values));
        }
        Ok((sort, filter, matches))
    }
    /// Counts per choice and checkbox field over all matches, refusing past `SUMMARY_ROWS`.
    fn report_summary(
        &self,
        db: &Connection,
        form: &Form,
        search: Option<Summary>,
    ) -> Result<Value> {
        let search = search.ok_or(Error(422, "invalid query"))?;
        let q = search.q.unwrap_or_default();
        if !searchable(&q) {
            return Err(Error(422, "invalid search"));
        }
        let filter = Filter::parse(
            form,
            search.field.as_deref(),
            search.value.as_deref(),
            search.blank.as_deref(),
        )?;
        // (field index, option labels for choice or None for checkbox)
        let fields: Vec<(usize, Option<&[String]>)> = form
            .fields
            .iter()
            .enumerate()
            .filter_map(|(i, f)| match f.kind.as_str() {
                "choice" => Some((i, Some(f.options.as_deref().unwrap_or_default()))),
                "checkbox" => Some((i, None)),
                _ => None,
            })
            .collect();
        // Per field: one slot per option (or true,false), then other, then blank.
        let mut tally: Vec<Vec<u64>> = fields
            .iter()
            .map(|(_, o)| vec![0; o.map_or(2, <[String]>::len) + 2])
            .collect();
        let mut stmt = db.prepare(&format!("SELECT body {}", where_clause(filter.as_ref(), 3)))?;
        let mut args = vec![rusqlite::types::Value::from(self.app.to_string()), q.into()];
        args.extend(filter.as_ref().map(Filter::args).unwrap_or_default());
        let mut rows = stmt.query(rusqlite::params_from_iter(args))?;
        let mut total = 0usize;
        while let Some(row) = rows.next()? {
            if total == SUMMARY_ROWS {
                return Err(Error(
                    413,
                    "summary exceeds 10000 records, narrow the search",
                ));
            }
            total += 1;
            let values = fields::project(form, &row.get::<_, String>(0)?)?;
            for ((i, options), counts) in fields.iter().zip(tally.iter_mut()) {
                let n = counts.len();
                let slot = match (values.get(*i), options) {
                    (None | Some(Value::Null), _) => n - 1,
                    (Some(Value::String(t)), Some(o)) => {
                        o.iter().position(|x| x == t).unwrap_or(n - 2)
                    }
                    (Some(Value::Bool(b)), None) => usize::from(!*b),
                    _ => n - 2,
                };
                counts[slot] += 1;
            }
        }
        let fields: Vec<Value> = fields
            .iter()
            .zip(tally)
            .map(|((i, options), counts)| {
                let n = counts.len();
                let mut list: Vec<Value> = match options {
                    Some(o) => o
                        .iter()
                        .zip(&counts)
                        .map(|(t, c)| json!({"value":t,"count":c}))
                        .collect(),
                    None => vec![
                        json!({"value":true,"count":counts[0]}),
                        json!({"value":false,"count":counts[1]}),
                    ],
                };
                if counts[n - 2] > 0 {
                    list.push(json!({"value":"(other)","count":counts[n - 2]}));
                }
                if counts[n - 1] > 0 {
                    list.push(json!({"value":null,"count":counts[n - 1]}));
                }
                let f = &form.fields[*i];
                json!({"index":i,"label":f.label,"kind":f.kind,"counts":list})
            })
            .collect();
        Ok(
            json!({"app":self.app,"title":form.title,"revision":form.revision,
            "total":total,"filter":Filter::json(filter.as_ref()),"fields":fields}),
        )
    }
    fn report(&self, db: &Connection, form: &Form, search: Option<Search>) -> Result<Value> {
        let (sort, filter, rows) = self.report_rows(db, form, search)?;
        let matches: Vec<Value> = rows
            .into_iter()
            .map(|(id, values)| json!({"id":id,"values":values}))
            .collect();
        let report = json!({"app":self.app,"title":form.title,"revision":form.revision,
            "fields":fields::public(&form.fields),"sort":sort.json(),"filter":Filter::json(filter.as_ref()),"rows":matches});
        // The same compact encoding the response body uses.
        if report.to_string().len() > REPORT_BYTES {
            return Err(Error(413, "report exceeds 2 MiB, narrow the search"));
        }
        Ok(report)
    }
    fn report_csv(&self, db: &Connection, form: &Form, search: Option<Search>) -> Result<Value> {
        let (_, _, rows) = self.report_rows(db, form, search)?;
        let mut csv = String::from("\u{feff}");
        let header = std::iter::once("ID".to_string())
            .chain(form.fields.iter().map(|f| f.label.clone()))
            .map(|cell| (cell, false))
            .collect::<Vec<_>>();
        csv_line(&mut csv, &header);
        for (id, values) in rows {
            let cells = std::iter::once((id.to_string(), false))
                .chain(
                    form.fields
                        .iter()
                        .zip(values.iter().map(Some).chain(std::iter::repeat(None)))
                        .map(|(field, v)| (csv_cell(&field.kind, v), numeric(&field.kind, v))),
                )
                .collect::<Vec<_>>();
            csv_line(&mut csv, &cells);
        }
        if csv.len() > REPORT_BYTES {
            return Err(Error(413, "report exceeds 2 MiB, narrow the search"));
        }
        // Stored app names may hold `_`; filenames keep to [a-z0-9-].
        let app = self.app.replace('_', "-");
        Ok(json!({"filename":format!("{app}-records-r{}.csv",form.revision),"csv":csv}))
    }
    fn members(&self, db: &Connection) -> Result<Value> {
        let mut stmt=db.prepare("SELECT user,CASE WHEN app_admin THEN 'app-admin' ELSE role END,editor FROM principals WHERE app=? ORDER BY user")?;
        let members=stmt.query_map([self.app],|r| Ok(json!({"user":r.get::<_,String>(0)?,"role":r.get::<_,String>(1)?,"editor":r.get::<_,bool>(2)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({"members":members,"manageable":self.dev}))
    }
}
/// The 0.8 report rendering, with empty for null.
fn csv_cell(kind: &str, value: Option<&Value>) -> String {
    match (kind, value) {
        (_, None | Some(Value::Null)) => String::new(),
        ("reference", Some(v)) => format!("#{v}"),
        ("checkbox", Some(v)) => if v.as_bool() == Some(true) {
            "Yes"
        } else {
            "No"
        }
        .into(),
        (_, Some(Value::String(t))) => t.clone(),
        (_, Some(v)) => v.to_string(),
    }
}
/// Stored JSON numbers of number fields stay unguarded so they remain numeric.
fn numeric(kind: &str, value: Option<&Value>) -> bool {
    kind == "number" && value.and_then(Value::as_f64).is_some_and(f64::is_finite)
}
/// One RFC 4180 row: every cell quoted, CRLF, spreadsheet formulas defused
/// unless the cell is flagged as a genuine number.
fn csv_line(out: &mut String, cells: &[(String, bool)]) {
    for (i, (cell, number)) in cells.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('"');
        if !number && cell.starts_with(['=', '+', '-', '@', '\t', '\r']) {
            out.push('\'');
        }
        out.push_str(&cell.replace('"', "\"\""));
        out.push('"');
    }
    out.push_str("\r\n");
}
