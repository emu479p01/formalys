//! DEV app-admin viewer lifecycle: create a viewer, rotate a viewer key, remove a viewer.
use super::{
    db::{Error, Result, digest, random},
    records::{Access, FORBIDDEN},
};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};

const CAP: i64 = 50;
const BAD: Error = Error(422, "invalid member management request");
const BAD_USER: Error = Error(422, "invalid user identifier");
const TAKEN: Error = Error(409, "user name is not available");
const FULL: Error = Error(409, "too many app members");

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Manage {
    Create { user: String, editor: bool },
    Rotate { user: String },
    Remove { user: String },
}
impl Manage {
    pub(super) fn action(&self) -> &'static str {
        match self {
            Self::Create { .. } => "member.create",
            Self::Rotate { .. } => "member.rotate_key",
            Self::Remove { .. } => "member.remove",
        }
    }
    pub(super) fn user(&self) -> &str {
        match self {
            Self::Create { user, .. } | Self::Rotate { user } | Self::Remove { user } => user,
        }
    }
}

impl Access<'_> {
    /// Create, rotate or remove a same-app viewer. Issued keys are returned once and never stored.
    pub(super) fn manage(&self, db: &Connection, bytes: &[u8]) -> Result<Value> {
        if !self.admin || !self.dev {
            return Err(FORBIDDEN);
        }
        let request = serde_json::from_slice::<Manage>(bytes).map_err(|_| BAD)?;
        if formalys::validate_identifier(request.user()).is_err() {
            return Err(BAD_USER);
        }
        match request {
            Manage::Create { user, editor } => self.create_viewer(db, user, editor),
            Manage::Rotate { user } => self.rotate_viewer(db, user),
            Manage::Remove { user } => self.remove_viewer(db, user),
        }
    }
    fn create_viewer(&self, db: &Connection, user: String, editor: bool) -> Result<Value> {
        if user == self.user {
            return Err(FORBIDDEN);
        }
        let n: i64 = db.query_row(
            "SELECT COUNT(*) FROM principals WHERE app=?",
            [self.app],
            |r| r.get(0),
        )?;
        if n >= CAP {
            return Err(FULL);
        }
        let taken: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM principals WHERE user=?)",
            [&user],
            |r| r.get(0),
        )?;
        if taken {
            return Err(TAKEN);
        }
        let key = random()?;
        db.execute(
            "INSERT INTO principals(user,role,app,digest,app_admin,editor)
            VALUES(?,'viewer',?,?,0,?)",
            params![user, self.app, digest(&key), editor],
        )?;
        Ok(json!({"ok":true,"user":user,"key":key}))
    }
    fn rotate_viewer(&self, db: &Connection, user: String) -> Result<Value> {
        if user == self.user {
            return Err(FORBIDDEN);
        }
        let key = random()?;
        let n = db.execute(
            "UPDATE principals SET digest=? WHERE user=? AND app=? AND role='viewer' AND app_admin=0",
            params![digest(&key), user, self.app],
        )?;
        if n != 1 {
            return Err(FORBIDDEN);
        }
        db.execute("DELETE FROM sessions WHERE user=?", [&user])?;
        Ok(json!({"ok":true,"user":user,"key":key}))
    }
    fn remove_viewer(&self, db: &Connection, user: String) -> Result<Value> {
        if user == self.user {
            return Err(FORBIDDEN);
        }
        let found: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM principals
            WHERE user=? AND app=? AND role='viewer' AND app_admin=0)",
            params![user, self.app],
            |r| r.get(0),
        )?;
        if !found {
            return Err(FORBIDDEN);
        }
        db.execute("DELETE FROM sessions WHERE user=?", [&user])?;
        db.execute("DELETE FROM import_previews WHERE user=?", [&user])?;
        let n = db.execute(
            "DELETE FROM principals WHERE user=? AND app=? AND role='viewer' AND app_admin=0",
            params![user, self.app],
        )?;
        if n != 1 {
            // The existence check above ran in this IMMEDIATE transaction, so
            // this is unreachable; a 500 rolls back the session/preview deletes.
            return Err(Error(500, "member removal failed"));
        }
        Ok(json!({"ok":true,"user":user}))
    }
}
