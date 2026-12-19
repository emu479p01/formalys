use super::{
    db::{Error, Result},
    records::{Access, FORBIDDEN},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MENU: [(&str, &str); 3] = [
    ("designer", "Designer"),
    ("records", "Records"),
    ("members", "App Admin"),
];

/// Editable app metadata. The app itself always comes from the session.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    revision: i64,
    name: String,
    description: String,
    menu: Vec<Item>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    id: String,
    label: String,
}

impl Catalog {
    fn starter(app: &str) -> Self {
        Self {
            revision: 1,
            name: app.to_owned(),
            description: String::new(),
            menu: MENU
                .iter()
                .map(|(id, label)| Item {
                    id: (*id).to_owned(),
                    label: (*label).to_owned(),
                })
                .collect(),
        }
    }

    fn valid(&self) -> bool {
        // Newlines are the only control characters a description may carry.
        let text = |value: &str, min: usize, max: usize, lines: bool| {
            value.trim() == value
                && (min..=max).contains(&value.chars().count())
                && !value
                    .chars()
                    .any(|c| c.is_control() && !(lines && c == '\n'))
        };
        let mut labels = std::collections::HashSet::new();
        text(&self.name, 1, 80, false)
            && text(&self.description, 0, 300, true)
            && self.menu.len() == MENU.len()
            && MENU
                .iter()
                .all(|(id, _)| self.menu.iter().any(|item| item.id == *id))
            && self.menu.iter().all(|item| {
                text(&item.label, 1, 40, false) && labels.insert(item.label.to_lowercase())
            })
    }
}

fn load(db: &Connection, app: &str) -> Result<Catalog> {
    let body: Option<String> = db
        .query_row("SELECT body FROM catalogs WHERE app=?", [app], |r| r.get(0))
        .optional()?;
    match body {
        Some(body) => serde_json::from_str(&body).map_err(|_| Error(500, "invalid stored catalog")),
        None => Ok(Catalog::starter(app)),
    }
}

impl Access<'_> {
    pub(super) fn catalog(&self, db: &Connection) -> Result<Value> {
        Ok(json!(load(db, self.app)?))
    }

    pub(super) fn save_catalog(&self, db: &Connection, bytes: &[u8]) -> Result<Value> {
        if !self.design {
            return Err(FORBIDDEN);
        }
        let mut next = serde_json::from_slice::<Catalog>(bytes)
            .ok()
            .filter(Catalog::valid)
            .ok_or(Error(422, "check app name, description and menu labels"))?;
        if next.revision != load(db, self.app)?.revision {
            return Err(Error(409, "app settings changed, reload before saving"));
        }
        next.revision += 1;
        let reply = json!(next);
        db.execute(
            "INSERT INTO catalogs VALUES(?1,?2) ON CONFLICT(app) DO UPDATE SET body=?2",
            params![self.app, reply.to_string()],
        )?;
        Ok(reply)
    }
}
