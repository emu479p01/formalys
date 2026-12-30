//! A function call with an `Idempotency-Key`: the answer is kept for a day, so that
//! the same key does not run the function again. Only hashes of the key and of the
//! arguments are stored. Nothing here is written to a log.
use crate::http::error::{ApiError, ApiResult};
use crate::output::token::hash;
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

const HEADER: &str = "idempotency-key";
const MAX_KEY: usize = 200;
/// A larger answer is returned to its caller and not kept.
const MAX_ANSWER: usize = 256 << 10;
const KEPT_SECONDS: i64 = 24 * 60 * 60;

/// The key of one call by one token.
pub(crate) struct Repeat {
    pub token: i64,
    pub key: [u8; 32],
    /// Set from the arguments as the caller sent them.
    pub args: [u8; 32],
    /// The call has no place to run in: it may only get a stored answer.
    pub only_stored: bool,
}

/// The hash of the key the request carries, if it carries one.
pub(crate) fn key(headers: &HeaderMap) -> ApiResult<Option<[u8; 32]>> {
    let mut values = headers.get_all(HEADER).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    match value.to_str() {
        Ok(key)
            if values.next().is_none()
                && (1..=MAX_KEY).contains(&key.len())
                && key.bytes().all(|byte| byte.is_ascii_graphic()) =>
        {
            Ok(Some(hash(key)))
        }
        _ => Err(ApiError::invalid(
            "invalid_idempotency_key",
            format!("Idempotency-Key takes 1 to {MAX_KEY} visible ASCII characters"),
        )),
    }
}

/// JSON with the keys of every object in order.
fn ordered(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_unstable_by_key(|(name, _)| *name);
            out.push('{');
            for (name, value) in entries {
                out.push_str(&Value::from(name.as_str()).to_string());
                out.push(':');
                ordered(value, out);
                out.push(',');
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for item in items {
                ordered(item, out);
                out.push(',');
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

pub(crate) fn args_hash(args: &Value) -> [u8; 32] {
    let mut text = String::new();
    ordered(args, &mut text);
    hash(&text)
}

/// Removes the answers older than a day. A marker without an answer stays: nobody
/// knows how that call ended, so its key must never run again.
pub(crate) fn expire(db: &Connection) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM FW_FunctionCall WHERE createdAt <= unixepoch() - ?1 AND status IS NOT NULL",
        [KEPT_SECONDS],
    )?;
    Ok(())
}

/// Whether an answer or a marker is stored for the key.
pub(crate) fn known(
    db: &Connection,
    token: i64,
    function: &str,
    key: &[u8; 32],
) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM FW_FunctionCall
         WHERE tokenId=?1 AND functionName=?2 AND keyHash=?3)",
        params![token, function, key.as_slice()],
        |row| row.get(0),
    )
}

fn in_progress() -> ApiError {
    ApiError::conflict(
        "key_in_progress",
        "A call with this key has started and has no stored answer: it is still running, \
         or the server stopped during it. It is not run again. Check the outcome before \
         you call with another key",
    )
}

impl Repeat {
    /// What a call gets instead of running, if its key is stored.
    pub(crate) fn stored(&self, db: &Connection, function: &str) -> ApiResult<Option<Response>> {
        let found: Option<(Vec<u8>, Option<u16>, Option<String>)> = db
            .query_row(
                "SELECT argsHash, status, answer FROM FW_FunctionCall
                 WHERE tokenId=?1 AND functionName=?2 AND keyHash=?3",
                params![self.token, function, self.key.as_slice()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((args, status, answer)) = found else {
            return Ok(None);
        };
        if args != self.args {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "key_reused",
                "This Idempotency-Key was used with other arguments. Use a new key for another call",
            ));
        }
        let Some(status) = status else {
            return Err(in_progress());
        };
        let Some(answer) = answer else {
            return Err(ApiError::conflict(
                "answer_not_stored",
                "The call with this key ran, but its answer was too large to keep. It is not \
                 run again. Check the outcome before you call with another key",
            ));
        };
        let mut response = Body::from(answer).into_response();
        *response.status_mut() = StatusCode::from_u16(status).map_err(|_| ApiError::internal())?;
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        headers.insert("idempotent-replayed", HeaderValue::from_static("true"));
        Ok(Some(response))
    }

    /// The marker of a call whose work does not commit as one. It refuses a key
    /// that already has one.
    pub(crate) fn begin(&self, db: &Connection, function: &str) -> ApiResult<()> {
        let added = db.execute(
            "INSERT OR IGNORE INTO FW_FunctionCall(tokenId, functionName, keyHash, argsHash)
             VALUES(?1, ?2, ?3, ?4)",
            params![
                self.token,
                function,
                self.key.as_slice(),
                self.args.as_slice()
            ],
        )?;
        if added == 0 {
            return Err(in_progress());
        }
        Ok(())
    }

    /// Stores the answer, after [`Self::begin`] or on its own. The day it is kept
    /// for starts here.
    pub(crate) fn keep(
        &self,
        db: &Connection,
        function: &str,
        result: &ApiResult<Value>,
    ) -> ApiResult<()> {
        let (status, answer) = match result {
            Ok(value) => (StatusCode::OK, value.to_string()),
            Err(error) => (
                error.status,
                serde_json::json!({"error": error.message, "code": error.code}).to_string(),
            ),
        };
        db.execute(
            "INSERT INTO FW_FunctionCall(tokenId, functionName, keyHash, argsHash, status, answer)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT DO UPDATE SET status=excluded.status, answer=excluded.answer,
                 createdAt=excluded.createdAt",
            params![
                self.token,
                function,
                self.key.as_slice(),
                self.args.as_slice(),
                status.as_u16(),
                (answer.len() <= MAX_ANSWER).then_some(answer)
            ],
        )?;
        Ok(())
    }
}
