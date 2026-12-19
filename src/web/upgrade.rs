//! Schema 7: give every field a durable ID, key record bodies by it and point
//! saved views at it. The caller owns the transaction.
use super::{
    db::{Error, Result},
    fields,
    form::Form,
    views,
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::HashMap;

/// Lifted only while the snapshots gain IDs; recreated exactly as schema 5 made it.
const UNLOCK_HISTORY: &str = "DROP TRIGGER form_history_keep_update;";
const LOCK_HISTORY: &str = "CREATE TRIGGER form_history_keep_update BEFORE UPDATE ON form_history
BEGIN SELECT RAISE(ABORT,'form history is immutable'); END;";

fn parse(body: &str) -> Result<Form> {
    serde_json::from_str(body).map_err(|_| Error(500, "invalid stored form"))
}

pub fn to_7(db: &Connection) -> Result<()> {
    let forms = db
        .prepare("SELECT app,body FROM forms")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    db.execute_batch(UNLOCK_HISTORY)?;
    for (app, body) in forms {
        let snapshots = history(db, &app)?;
        let current = current(&snapshots, parse(&body)?)?;
        db.execute(
            "UPDATE forms SET body=? WHERE app=?",
            params![json!(current).to_string(), app],
        )?;
        records(db, &app, &current)?;
        saved_views(db, &app, &snapshots, &current)?;
    }
    db.execute_batch(LOCK_HISTORY)?;
    db.execute_batch("PRAGMA user_version=7")?;
    Ok(())
}

/// Walk snapshots oldest first. Retain identities from known restores and
/// compatible positional edits. Changes schema 6 permitted only without
/// records can retain same-label, same-kind identities.
fn history(db: &Connection, app: &str) -> Result<HashMap<i64, Form>> {
    let rows = db
        .prepare(
            "SELECT revision,body,restored_from FROM form_history WHERE app=? ORDER BY revision",
        )?
        .query_map([app], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<Vec<(i64, String, Option<i64>)>>>()?;
    let mut done: HashMap<i64, Form> = HashMap::new();
    for (revision, body, restored_from) in rows {
        let mut form = parse(&body)?;
        let source = restored_from
            .and_then(|source| done.get(&source))
            .filter(|source| fields::same_definitions(&source.fields, &form.fields));
        let previous = done.get(&(revision - 1));
        if let Some(from) = source.or(previous.filter(|from| fields::positional(from, &form))) {
            fields::inherit(&from.fields, &mut form.fields);
        } else if let Some(from) = previous.filter(|from| !fields::legacy_compatible(from, &form)) {
            fields::inherit_by_label(&from.fields, &mut form.fields);
        }
        fields::fill(&mut form.fields)?;
        db.execute(
            "UPDATE form_history SET body=? WHERE app=? AND revision=?",
            params![json!(form).to_string(), app, revision],
        )?;
        done.insert(revision, form);
    }
    Ok(done)
}

/// The current form takes the IDs of its own snapshot.
fn current(snapshots: &HashMap<i64, Form>, mut form: Form) -> Result<Form> {
    if let Some(snapshot) = snapshots
        .get(&form.revision)
        .filter(|s| fields::same_definitions(&s.fields, &form.fields))
    {
        fields::inherit(&snapshot.fields, &mut form.fields);
    }
    fields::fill(&mut form.fields)?;
    Ok(form)
}

/// Positional arrays become ID-keyed objects; ids, versions and revisions stay.
/// Records only ever survived compatible edits, so they follow the current form.
fn records(db: &Connection, app: &str, form: &Form) -> Result<()> {
    let ids = db
        .prepare("SELECT id FROM records WHERE app=?")?
        .query_map([app], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    for id in ids {
        let body: String =
            db.query_row("SELECT body FROM records WHERE id=?", [id], |r| r.get(0))?;
        let mut values: Vec<Value> =
            serde_json::from_str(&body).map_err(|_| Error(500, "invalid stored record"))?;
        if values.len() > form.fields.len() {
            return Err(Error(500, "invalid stored record"));
        }
        values.resize(form.fields.len(), Value::Null);
        db.execute(
            "UPDATE records SET body=? WHERE id=?",
            params![fields::keyed(form, &values), id],
        )?;
    }
    Ok(())
}

/// Old positions mean the fields of the revision the view was saved against, not
/// whatever sits there now. A view whose revision is unknown loses its references.
fn saved_views(
    db: &Connection,
    app: &str,
    snapshots: &HashMap<i64, Form>,
    current: &Form,
) -> Result<()> {
    let rows = db
        .prepare("SELECT id,query,revision FROM saved_views WHERE app=?")?
        .query_map([app], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<Vec<(i64, String, i64)>>>()?;
    for (id, query, revision) in rows {
        let saved_against = snapshots
            .get(&revision)
            .or_else(|| (current.revision == revision).then_some(current));
        if let Some(upgraded) = views::upgrade(&query, saved_against) {
            db.execute(
                "UPDATE saved_views SET query=? WHERE id=?",
                params![upgraded, id],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::records::Access;

    fn text(label: &str) -> Value {
        json!({"label":label,"kind":"text","required":false})
    }
    fn number(label: &str) -> Value {
        json!({"label":label,"kind":"number","required":false})
    }
    fn colour(options: &[&str]) -> Value {
        json!({"label":"Colour","kind":"choice","required":false,"options":options})
    }
    /// A schema 6 database: no field has an ID yet.
    fn six() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        for step in [
            include_str!("schema.sql"),
            include_str!("migration_003.sql"),
            include_str!("migration_004.sql"),
            include_str!("migration_005.sql"),
            include_str!("migration_006.sql"),
        ] {
            db.execute_batch(step).unwrap();
        }
        db
    }
    /// Snapshots from revision 1; the last one is the current form.
    fn app(db: &Connection, app: &str, history: &[(Vec<Value>, Option<i64>)]) {
        let body =
            |i: usize| json!({"revision":i + 1,"title":app,"fields":history[i].0}).to_string();
        db.execute(
            "INSERT INTO forms VALUES(?,?)",
            params![app, body(history.len() - 1)],
        )
        .unwrap();
        for (i, (_, restored_from)) in history.iter().enumerate() {
            db.execute(
                "INSERT INTO form_history(app,revision,body,user,at,restored_from)
                VALUES(?,?,?,'alice',1000,?)",
                params![app, i as i64 + 1, body(i), restored_from],
            )
            .unwrap();
        }
    }
    fn view(db: &Connection, app: &str, name: &str, revision: i64, query: Value) {
        db.execute(
            "INSERT INTO saved_views(app,name,query,revision) VALUES(?,?,?,?)",
            params![app, name, query.to_string(), revision],
        )
        .unwrap();
    }
    fn query(by: Value, filter: Value) -> Value {
        json!({"q":"","sort":{"by":by,"dir":"asc"},"filter":filter})
    }
    fn snapshot(db: &Connection, app: &str, revision: i64) -> Form {
        let body: String = db
            .query_row(
                "SELECT body FROM form_history WHERE app=? AND revision=?",
                params![app, revision],
                |r| r.get(0),
            )
            .unwrap();
        parse(&body).unwrap()
    }
    fn ids(form: &Form) -> Vec<String> {
        form.fields.iter().map(|f| f.id.clone().unwrap()).collect()
    }
    fn listed(db: &Connection, app: &str) -> Vec<Value> {
        let body: String = db
            .query_row("SELECT body FROM forms WHERE app=?", [app], |r| r.get(0))
            .unwrap();
        let access = Access {
            app,
            user: "alice",
            admin: false,
            design: true,
            dev: true,
            write: true,
        };
        access.views(db, &parse(&body).unwrap()).unwrap()["views"]
            .as_array()
            .unwrap()
            .clone()
    }

    #[test]
    fn lineage_follows_compatible_edits_and_restores_and_breaks_elsewhere() {
        let db = six();
        let wide = vec![text("Name"), colour(&["R", "B", "G"]), number("Qty")];
        app(
            &db,
            "inventory",
            &[
                (vec![text("Item")], None),
                (vec![text("Item"), colour(&["R", "B"])], None),
                (wide.clone(), None),
                (vec![text("Name"), number("Qty")], None),
                (
                    vec![text("Name"), number("Qty"), colour(&["R", "B", "G"])],
                    None,
                ),
                (wide.clone(), Some(3)),
                (wide, None),
            ],
        );
        for body in [r#"["a","R",1]"#, r#"["b",null]"#] {
            db.execute(
                "INSERT INTO records(app,version,form_revision,body) VALUES('inventory',3,5,?)",
                [body],
            )
            .unwrap();
        }
        view(
            &db,
            "inventory",
            "kept",
            2,
            query(json!(0), json!({"field":1,"value":"R"})),
        );
        view(
            &db,
            "inventory",
            "re-added",
            5,
            query(json!("id"), json!({"field":2,"blank":true})),
        );
        view(
            &db,
            "inventory",
            "after break",
            4,
            query(json!(1), Value::Null),
        );
        view(
            &db,
            "inventory",
            "no revision",
            99,
            query(json!(0), Value::Null),
        );
        view(&db, "inventory", "unreadable", 1, json!({"x":1}));
        // A swap of two like fields looks like two renames: ambiguous.
        app(
            &db,
            "orders",
            &[
                (vec![text("A"), text("B")], None),
                (vec![text("B"), text("A")], None),
            ],
        );
        view(&db, "orders", "old first", 1, query(json!(0), Value::Null));

        to_7(&db).unwrap();

        let r: Vec<Vec<String>> = (1..=7)
            .map(|n| ids(&snapshot(&db, "inventory", n)))
            .collect();
        assert!(r.iter().flatten().all(|id| id.starts_with("isv.")));
        assert_eq!(r[1][0], r[0][0]);
        assert_eq!(r[2][..2], r[1][..]);
        assert_eq!(
            r[3],
            [r[2][0].clone(), r[2][2].clone()],
            "removal keeps unaffected IDs"
        );
        assert!(
            fields::compatible(
                &snapshot(&db, "inventory", 4),
                &snapshot(&db, "inventory", 3),
            ),
            "restoring the optional field keeps the remaining identities"
        );
        assert_eq!(r[4][..2], r[3][..]);
        assert!(!r[2].contains(&r[4][2]));
        assert_eq!(r[5], r[2], "a restore reuses its source");
        assert_eq!(r[6], r[5]);
        let swapped = ids(&snapshot(&db, "orders", 2));
        assert!(
            swapped
                .iter()
                .all(|id| !ids(&snapshot(&db, "orders", 1)).contains(id))
        );

        let current: String = db
            .query_row("SELECT body FROM forms WHERE app='inventory'", [], |r| {
                r.get(0)
            })
            .unwrap();
        let current = parse(&current).unwrap();
        assert_eq!(ids(&current), r[6]);
        let rows: Vec<(i64, i64, i64, Vec<Value>)> = db
            .prepare("SELECT id,version,form_revision,body FROM records ORDER BY id")
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .unwrap()
            .map(|row| {
                let (id, version, revision, body) = row.unwrap();
                (
                    id,
                    version,
                    revision,
                    fields::project(&current, &body).unwrap(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (1, 3, 5, vec![json!("a"), json!("R"), json!(1)]),
                (2, 3, 5, vec![json!("b"), Value::Null, Value::Null]),
            ]
        );

        let views: HashMap<String, Value> = listed(&db, "inventory")
            .into_iter()
            .map(|v| (v["name"].as_str().unwrap().to_string(), v))
            .collect();
        assert_eq!(views["kept"]["valid"], true);
        assert_eq!(views["kept"]["sort"]["by"], 0);
        assert_eq!(views["kept"]["filter"], json!({"field":1,"value":"R"}));
        assert_eq!(views["re-added"]["valid"], false);
        assert_eq!(views["re-added"]["filter"]["field"], -1);
        assert_eq!(views["after break"]["valid"], true);
        assert_eq!(views["after break"]["sort"]["by"], 2);
        assert_eq!(views["no revision"]["valid"], false);
        assert_eq!(views["no revision"]["sort"]["by"], -1);
        assert_eq!(views["unreadable"]["valid"], false);
        assert_eq!(listed(&db, "orders")[0]["valid"], false);

        let kept: i64 = db
            .query_row(
                "SELECT count(*) FROM form_history WHERE user='alice' AND at=1000",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, 9);
        for sql in [
            "UPDATE form_history SET user='x'",
            "DELETE FROM form_history",
        ] {
            assert!(db.execute(sql, []).is_err(), "{sql}");
        }
    }

    #[test]
    fn kind_change_keeps_other_fields_and_views() {
        let db = six();
        app(
            &db,
            "inventory",
            &[
                (vec![text("Name"), text("Qty")], None),
                (vec![text("Name"), number("Qty")], None),
            ],
        );
        view(
            &db,
            "inventory",
            "Name order",
            1,
            query(json!(0), Value::Null),
        );
        to_7(&db).unwrap();
        let before = ids(&snapshot(&db, "inventory", 1));
        let after = ids(&snapshot(&db, "inventory", 2));
        assert_eq!(before[0], after[0]);
        assert_ne!(before[1], after[1]);
        assert_eq!(listed(&db, "inventory")[0]["valid"], true);
    }
}
