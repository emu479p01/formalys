use super::tokens::{self, PREFIX};
use crate::{
    access,
    auth::{crypto, store},
    http::{
        error::{ApiError, ApiResult},
        guard,
    },
};
use axum::http::{HeaderMap, header};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeSet;

/// Who is calling a metadata tool: a token (`/mcp`, `/api/v1/ai`) or a chat conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Token(i64),
    Chat(i64),
}

pub(crate) struct Bearer {
    pub source: Source,
    pub account_id: i64,
    pub apps: BTreeSet<String>,
    pub scopes: BTreeSet<String>,
    pub owner: bool,
}

pub(crate) struct Credential {
    id: i64,
    account_id: i64,
    apps: String,
    scopes: String,
    expires_at: i64,
    revoked_at: Option<i64>,
}

pub(crate) fn lookup(db: &Connection, headers: &HeaderMap) -> ApiResult<Option<Credential>> {
    let Some((scheme, token)) =
        guard::single(headers, header::AUTHORIZATION).and_then(|value| value.split_once(' '))
    else {
        return Ok(None);
    };
    if !scheme.eq_ignore_ascii_case("bearer")
        || !token.strip_prefix(PREFIX).is_some_and(|suffix| {
            suffix.len() == 43
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
    {
        return Ok(None);
    }
    Ok(db
        .query_row(
            "SELECT id,account_id,apps_json,scopes_json,expires_at,revoked_at
         FROM FW_AiToken WHERE token_hash=?",
            [crypto::digest_token(token)],
            |row| {
                Ok(Credential {
                    id: row.get(0)?,
                    account_id: row.get(1)?,
                    apps: row.get(2)?,
                    scopes: row.get(3)?,
                    expires_at: row.get(4)?,
                    revoked_at: row.get(5)?,
                })
            },
        )
        .optional()?)
}

impl Credential {
    pub(crate) fn actor(&self) -> i64 {
        self.account_id
    }

    pub(crate) fn rate_key(&self) -> String {
        format!("ai:token:{}", self.id)
    }

    pub(crate) fn authorize(
        self,
        db: &Connection,
        exists: impl FnOnce() -> ApiResult<std::sync::Arc<crate::meta::Registry>>,
        scope: Option<&str>,
    ) -> ApiResult<Bearer> {
        if self.revoked_at.is_some()
            || self.expires_at <= crypto::now()
            || !access::account_enabled(db, self.account_id)
        {
            return Err(ApiError::unauthenticated());
        }
        let scopes = tokens::parse_set(&self.scopes)?;
        if scope.is_some_and(|scope| !scopes.contains(scope)) {
            return Err(ApiError::forbidden());
        }
        let owner = store::is_owner(db, self.account_id)?;
        let registry = exists()?;
        let mut apps = tokens::parse_set(&self.apps)?;
        apps.retain(|app| {
            app != "system"
                && registry.app(app).is_some()
                && access::app_grant(db, self.account_id, app, owner).customize
        });
        if apps.is_empty() {
            return Err(ApiError::forbidden());
        }
        Ok(Bearer {
            source: Source::Token(self.id),
            account_id: self.account_id,
            apps,
            scopes,
            owner,
        })
    }
}

impl Bearer {
    pub(crate) fn mark_used(&self, db: &Connection) -> ApiResult<()> {
        if let Source::Token(id) = self.source {
            db.execute(
                "UPDATE FW_AiToken SET last_used_at=? WHERE id=?",
                params![crypto::now(), id],
            )?;
        }
        Ok(())
    }
}
