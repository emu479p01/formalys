//! Portable cores: a core family's immutable published versions, carried between
//! instances in a strict v2 JSON envelope under one lineage identity. Only core
//! definitions travel: never app state, grants, records, keys, overlays or history.
use super::{
    Context,
    db::{Error, Result, random},
    layers::{self, Core},
    operator,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const FORMAT: &str = "formalys.core.v2";
/// The whole envelope.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_VERSIONS: usize = 128;
const INVALID: Error = Error(422, "invalid core package");
const TOO_LARGE: Error = Error(413, "core lineage exceeds the package limit");

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    format: String,
    lineage: String,
    core: String,
    /// Published versions, oldest first, through the exported one.
    versions: Vec<Core>,
}

impl Package {
    fn check(&self) -> Result<()> {
        let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        if self.format != FORMAT
            || self.lineage.len() != 64
            || !self.lineage.bytes().all(hex)
            || self.versions.is_empty()
        {
            return Err(INVALID);
        }
        if self.versions.len() > MAX_VERSIONS {
            return Err(TOO_LARGE);
        }
        let each = self.versions.iter().all(|v| {
            v.core == self.core && v.valid() && json!(v).to_string().len() <= layers::MAX_CORE_BYTES
        });
        let ordered = self
            .versions
            .windows(2)
            .all(|w| w[1].version > w[0].version && w[1].extends(&w[0]));
        if each && ordered {
            Ok(())
        } else {
            Err(INVALID)
        }
    }

    fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_BYTES {
            return Err(TOO_LARGE);
        }
        let package: Self = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        // Strict shape: no arrays standing in for objects and no explicit nulls.
        // The typed parse above already refused duplicate and unknown keys.
        if serde_json::from_slice::<Value>(bytes).map_err(|_| INVALID)? != json!(package) {
            return Err(INVALID);
        }
        package.check()?;
        Ok(package)
    }
}

fn lineage_of(db: &Connection, name: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT lineage FROM core_lineages WHERE name=?",
            [name],
            |r| r.get(0),
        )
        .optional()?)
}

/// The family's lineage identity, issued on first need. The caller owns the
/// transaction.
pub fn reserve(db: &Connection, name: &str) -> Result<String> {
    if let Some(lineage) = lineage_of(db, name)? {
        return Ok(lineage);
    }
    let lineage = random()?;
    db.execute(
        "INSERT INTO core_lineages(name,lineage) VALUES(?,?)",
        [name, &lineage],
    )?;
    Ok(lineage)
}

/// Published versions of a family, oldest first.
fn installed(db: &Connection, name: &str) -> Result<Vec<Core>> {
    let bodies = db
        .prepare("SELECT body FROM cores WHERE name=? ORDER BY version")?
        .query_map([name], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    bodies
        .iter()
        .map(|body| serde_json::from_str(body).map_err(|_| Error(500, "invalid stored core")))
        .collect()
}

/// The envelope of `name` through `version`.
pub fn export(db: &mut Connection, c: &Context, name: &str, version: i64) -> Result<String> {
    operator::dev(c)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut versions = installed(&tx, name)?;
    versions.retain(|v| v.version <= version);
    if versions.last().is_none_or(|v| v.version != version) {
        return Err(Error(404, "unknown core version"));
    }
    // Before 0.19 a compact file could store a version whose canonical form
    // is over the per-version limit; name that instead of a generic refusal.
    if versions
        .iter()
        .any(|v| json!(v).to_string().len() > layers::MAX_CORE_BYTES)
    {
        return Err(Error(
            413,
            "a stored core version exceeds 32 KiB in canonical form and cannot be exported",
        ));
    }
    let package = Package {
        format: FORMAT.into(),
        lineage: reserve(&tx, name)?,
        core: name.into(),
        versions,
    };
    // Whatever is exported must be importable.
    package.check()?;
    let text = json!(package).to_string();
    if text.len() > MAX_BYTES {
        return Err(TOO_LARGE);
    }
    operator::audit(
        &tx,
        "system",
        "core.export",
        0,
        &format!("{name}@{version}"),
    )?;
    tx.commit()?;
    Ok(text)
}

/// Install the versions this instance does not have yet. An exact retry, or an
/// older package of the same lineage, adds nothing.
pub fn import(db: &mut Connection, c: &Context, bytes: &[u8]) -> Result<Value> {
    operator::dev(c)?;
    let package = Package::parse(bytes)?;
    let name = &package.core;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let owner: Option<String> = tx
        .query_row(
            "SELECT name FROM core_lineages WHERE lineage=?",
            [&package.lineage],
            |r| r.get(0),
        )
        .optional()?;
    if owner.is_some_and(|owner| owner != *name) {
        return Err(Error(409, "lineage already belongs to another core"));
    }
    let lineage = lineage_of(&tx, name)?;
    let local = installed(&tx, name)?;
    let independent = match &lineage {
        Some(lineage) => *lineage != package.lineage,
        None => !local.is_empty(),
    };
    if independent {
        return Err(Error(409, "an independent core with this name exists"));
    }
    // One history must be a prefix of the other.
    for (here, there) in local.iter().zip(&package.versions) {
        if here.version != there.version {
            return Err(Error(409, "core lineage has diverged"));
        }
        if json!(here) != json!(there) {
            return Err(Error(409, "core version conflicts with the installed one"));
        }
    }
    if lineage.is_none() {
        tx.execute(
            "INSERT INTO core_lineages(name,lineage) VALUES(?,?)",
            [name, &package.lineage],
        )?;
    }
    let mut added = Vec::new();
    for core in package.versions.iter().skip(local.len()) {
        tx.execute(
            "INSERT INTO cores(name,version,body) VALUES(?,?,?)",
            params![core.core, core.version, json!(core).to_string()],
        )?;
        added.push(core.version);
    }
    let version = package.versions.last().map_or(0, |v| v.version);
    if !added.is_empty() {
        operator::audit(
            &tx,
            "system",
            "core.import",
            0,
            &format!("{name}@{version}"),
        )?;
    }
    tx.commit()?;
    Ok(json!({"ok":true,"core":name,"version":version,"lineage":package.lineage,"added":added}))
}
