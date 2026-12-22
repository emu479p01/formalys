use crate::{
    auth::{
        self, Caller,
        access::AccessIdentity,
        cookie, crypto,
        store::{self, ClaimError, Mode},
    },
    http::{
        error::{ApiError, ApiResult},
        state::AppState,
    },
};
use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/context", get(context))
        .route("/api/health", get(|| async { Json(json!({"ok": true})) }))
        .route("/api/setup/status", get(setup_status))
        .route("/api/setup/complete", post(setup_complete))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/me", get(me))
        .route("/api/me/locale", axum::routing::patch(set_locale))
        .route("/api/auth/access/session", post(access_session))
        .route("/api/auth/oidc/start", get(oidc_start))
        .route("/api/auth/oidc/callback", get(oidc_callback))
        .route("/api/invites", get(list_invites).post(create_invite))
        .route("/api/metadata", get(metadata))
        .route("/api/account/change-password", post(change_password))
        .route("/api/invites/accept", post(accept_invite))
        .route("/api/owner/transfer", post(transfer_owner))
}

async fn context(State(state): State<AppState>) -> Json<Value> {
    let i = &state.instance;
    Json(json!({"instance": i.name, "env": i.environment.as_str(), "origin": i.origin}))
}

async fn load_config(state: &AppState) -> ApiResult<store::AuthConfig> {
    state
        .db(|db| {
            store::load_config(db)?.ok_or_else(|| {
                ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "not_ready",
                    "Identity is not configured",
                )
            })
        })
        .await
}

async fn setup_status(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let config = load_config(&state).await?;
    let required = state
        .db(|db| Ok(store::pending_email(db)?.is_some()))
        .await?;
    Ok(Json(json!({
        "mode": config.mode.as_str(),
        "required": required,
        "branding": {"title": config.branding_title}
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetupComplete {
    code: String,
    email: String,
    password: String,
}

async fn setup_complete(
    State(state): State<AppState>,
    Json(body): Json<SetupComplete>,
) -> ApiResult<Response> {
    let config = load_config(&state).await?;
    auth::require_mode(&config, Mode::Local)?;
    let email = crypto::normalize_email(&body.email)
        .ok_or_else(|| ApiError::invalid("invalid_email", "Enter a valid email"))?;
    if !crypto::password_ok(&body.password) {
        return Err(ApiError::invalid(
            "password_short",
            "Password must be at least 12 characters",
        ));
    }
    let password_hash = crypto::hash_password(&body.password).map_err(|_| ApiError::internal())?;
    let code_hash = crypto::hash_setup_code(&body.code);
    let token = state
        .db(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(pending) = store::pending_setup(&tx)? else {
                return Err(ApiError::conflict(
                    "setup_closed",
                    "Setup is already complete",
                ));
            };
            let Some(setup_hash) = pending.setup_hash else {
                return Err(ApiError::conflict(
                    "setup_closed",
                    "Setup is already complete",
                ));
            };
            if pending.failures >= crypto::SETUP_MAX_FAILURES
                || pending.expires_at.is_none_or(|t| t <= crypto::now())
            {
                store::audit(&tx, None, "setup.complete", "denied");
                tx.commit()?;
                return Err(ApiError::new(
                    StatusCode::GONE,
                    "setup_expired",
                    "The setup code is no longer valid",
                ));
            }
            if pending.email != email || !crypto::constant_eq(&setup_hash, &code_hash) {
                store::bump_setup_failure(&tx)?;
                store::audit(&tx, None, "setup.complete", "denied");
                tx.commit()?;
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "invalid_code",
                    "The setup code is not valid",
                ));
            }
            tx.execute(
                "INSERT INTO FW_Credential(account_id, password_hash) VALUES(?,?)",
                params![
                    store::claim_owner(&tx, &email, None).map_err(claim_api)?,
                    password_hash
                ],
            )?;
            let account_id = store::owner_account_id(&tx)?.ok_or_else(ApiError::internal)?;
            let token = store::create_session(&tx, account_id, None, None)?;
            tx.commit()?;
            Ok(token)
        })
        .await?;
    Ok(session_ok(&token))
}

#[derive(Deserialize)]
struct LoginBody {
    email: Option<String>,
    password: Option<String>,
    username: Option<String>,
    key: Option<String>,
}

async fn login(State(state): State<AppState>, Json(body): Json<LoginBody>) -> ApiResult<Response> {
    let config = load_config(&state).await?;
    auth::require_mode(&config, Mode::Local)?;
    if body.key.is_some() || body.username.is_some() {
        return Err(ApiError::unauthenticated());
    }
    let email = body
        .email
        .as_deref()
        .and_then(crypto::normalize_email)
        .ok_or_else(ApiError::unauthenticated)?;
    let password = body.password.clone().unwrap_or_default();
    if password.is_empty() {
        return Err(ApiError::unauthenticated());
    }
    let token = state
        .db(move |db| {
            if store::pending_email(db)?.is_some() {
                return Err(ApiError::conflict(
                    "setup_required",
                    "Administrator setup is required",
                ));
            }
            if store::login_locked(db, &email)? {
                crypto::dummy_verify(&password);
                store::audit(db, None, "login", "denied");
                return Err(ApiError::unauthenticated());
            }
            let Some(account) = store::account_by_email(db, &email)? else {
                crypto::dummy_verify(&password);
                store::record_login_failure(db, &email)?;
                store::audit(db, None, "login", "denied");
                return Err(ApiError::unauthenticated());
            };
            if !account.enabled {
                crypto::dummy_verify(&password);
                store::record_login_failure(db, &email)?;
                store::audit(db, Some(account.id), "login", "denied");
                return Err(ApiError::unauthenticated());
            }
            let Some(stored) = store::credential_hash(db, account.id)? else {
                crypto::dummy_verify(&password);
                store::record_login_failure(db, &email)?;
                return Err(ApiError::unauthenticated());
            };
            if !crypto::verify_password(&password, &stored) {
                store::record_login_failure(db, &email)?;
                store::audit(db, Some(account.id), "login", "denied");
                return Err(ApiError::unauthenticated());
            }
            store::clear_login_failures(db, &email)?;
            store::delete_account_sessions(db, account.id)?;
            let token = store::create_session(db, account.id, None, None)?;
            store::audit(db, Some(account.id), "login", "success");
            Ok(token)
        })
        .await?;
    Ok(session_ok(&token))
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(token) = cookie::read_cookie(&headers, cookie::SESSION_COOKIE).map(str::to_string) {
        state
            .db(move |db| {
                store::delete_session(db, &token)?;
                store::audit(db, None, "logout", "success");
                Ok(())
            })
            .await?;
    }
    let mut response = Json(json!({"ok": true})).into_response();
    response
        .headers_mut()
        .append(header::SET_COOKIE, cookie::clear_session());
    Ok(response)
}

async fn me(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let account_id = caller.account_id;
    let environment = state.instance.environment;
    state
        .db(move |db| {
            let account =
                store::account_by_id(db, account_id)?.ok_or_else(ApiError::unauthenticated)?;
            if !account.enabled {
                return Err(ApiError::unauthenticated());
            }
            let owner = store::is_owner(db, account.id)?;
            let roles = crate::access::roles_of(db, account.id).unwrap_or_default();
            let designer = crate::access::has_any_customize(db, account.id, owner)
                && environment == crate::access::Environment::Dev;
            Ok(Json(json!({
                "id": account.id,
                "email": account.email,
                "username": account.email,
                "displayName": account.display_name,
                "locale": account.locale,
                "roles": roles,
                "isMasterAdmin": owner,
                "ssoLinked": crate::access::sso_linked(db, account.id),
                "capabilities": {
                    "invite": owner,
                    "transferOwner": owner,
                    "designer": designer,
                    "securityAdmin": owner,
                    "changePassword": true
                }
            })))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocaleBody {
    locale: String,
}

async fn set_locale(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<LocaleBody>,
) -> ApiResult<Json<Value>> {
    let locale = body.locale.trim().to_string();
    if locale.is_empty()
        || locale.len() > 16
        || !locale
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err(ApiError::invalid("invalid_locale", "Enter a valid locale"));
    }
    let account_id = caller.account_id;
    state
        .db(move |db| {
            if !crate::access::account_enabled(db, account_id) {
                return Err(ApiError::forbidden());
            }
            db.execute(
                "UPDATE FW_Account SET locale=? WHERE id=?",
                params![locale, account_id],
            )?;
            Ok(Json(json!({"ok": true, "locale": locale})))
        })
        .await
}

async fn access_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(_body): Json<Value>,
) -> ApiResult<Response> {
    let config = load_config(&state).await?;
    auth::require_mode(&config, Mode::Access)?;
    let identity = {
        let Some(assertion) = crate::http::guard::single(
            &headers,
            axum::http::HeaderName::from_static("cf-access-jwt-assertion"),
        ) else {
            return Err(ApiError::unauthenticated());
        };
        let assertion = assertion.to_string();
        let http = crate::auth::http::client_for(&state.instance.state_dir);
        tokio::task::spawn_blocking(move || {
            crate::auth::access::verify_assertion(http.as_ref(), &config, &assertion)
        })
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::unauthenticated())?
    };
    let token = state
        .db(move |db| bind_sso_account(db, &identity.issuer, &identity.subject, &identity.email))
        .await?;
    Ok(session_ok(&token))
}

#[derive(Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn oidc_start(State(state): State<AppState>) -> ApiResult<Response> {
    let config = load_config(&state).await?;
    auth::require_mode(&config, Mode::Oidc)?;
    let state_token = crypto::random_token().map_err(|_| ApiError::internal())?;
    let nonce = crypto::random_token().map_err(|_| ApiError::internal())?;
    let verifier = crypto::random_token().map_err(|_| ApiError::internal())?;
    let origin = state.instance.origin.clone();
    let http = crate::auth::http::client_for(&state.instance.state_dir);
    let config_clone = config.clone();
    let state_for_url = state_token.clone();
    let nonce_for_url = nonce.clone();
    let verifier_for_url = verifier.clone();
    let url = tokio::task::spawn_blocking(move || {
        crate::auth::oidc::authorization_url(
            http.as_ref(),
            &config_clone,
            &origin,
            &state_for_url,
            &nonce_for_url,
            &verifier_for_url,
        )
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "issuer_unavailable",
            "The identity provider is unavailable",
        )
    })?;
    let expires = crypto::now() + crypto::OIDC_TTL_SECS;
    let stored_state = state_token.clone();
    state
        .db(move |db| {
            db.execute(
                "INSERT INTO FW_OidcLogin(state, nonce, verifier, expires_at) VALUES(?,?,?,?)",
                params![stored_state, nonce, verifier, expires],
            )?;
            Ok(())
        })
        .await?;
    let mut response = Redirect::temporary(&url).into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        cookie::oidc_header(&state_token, crypto::OIDC_TTL_SECS),
    );
    Ok(response)
}

async fn oidc_callback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CallbackQuery>,
) -> ApiResult<Response> {
    let config = load_config(&state).await?;
    auth::require_mode(&config, Mode::Oidc)?;
    if query.error.is_some() {
        return Err(ApiError::unauthenticated());
    }
    let code = query.code.ok_or_else(ApiError::unauthenticated)?;
    let state_q = query.state.ok_or_else(ApiError::unauthenticated)?;
    let cookie_state = cookie::read_cookie(&headers, cookie::OIDC_COOKIE)
        .ok_or_else(ApiError::unauthenticated)?
        .to_string();
    if cookie_state != state_q {
        return Err(ApiError::unauthenticated());
    }
    let stored = state
        .db({
            let state_q = state_q.clone();
            move |db| {
                let row: Option<(String, String, i64)> = db
                    .query_row(
                        "SELECT nonce, verifier, expires_at FROM FW_OidcLogin WHERE state=?",
                        [&state_q],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                db.execute("DELETE FROM FW_OidcLogin WHERE state=?", [&state_q])?;
                Ok(row)
            }
        })
        .await?;
    let Some((nonce, verifier, expires)) = stored else {
        return Err(ApiError::unauthenticated());
    };
    if expires <= crypto::now() {
        return Err(ApiError::unauthenticated());
    }
    let origin = state.instance.origin.clone();
    let http = crate::auth::http::client_for(&state.instance.state_dir);
    let identity = tokio::task::spawn_blocking(move || {
        crate::auth::oidc::exchange_code(http.as_ref(), &config, &origin, &code, &verifier, &nonce)
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::unauthenticated())?;
    let token = state
        .db(move |db| bind_sso_account(db, &identity.issuer, &identity.subject, &identity.email))
        .await?;
    let mut response = Html(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Signed in</title></head><body><p>Signed in.</p><p><a href=\"/\">Continue</a></p><script>location.replace('/');</script></body></html>",
    )
    .into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        cookie::session_header(&token, crypto::SESSION_TTL_SECS),
    );
    response
        .headers_mut()
        .append(header::SET_COOKIE, cookie::clear_oidc());
    Ok(response)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InviteBody {
    email: String,
}

async fn list_invites(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    if !caller.is_owner {
        let account_id = caller.account_id;
        let _ = state
            .db(move |db| {
                crate::access::record_audit(
                    db,
                    Some(account_id),
                    crate::access::ActorVia::Session,
                    "system",
                    "invites.list",
                    "denied",
                )
                .map_err(|_| ApiError::internal())
            })
            .await;
        return Err(ApiError::forbidden());
    }
    state
        .db(move |db| {
            let data = crate::access::users::list_invites(db).map_err(|_| ApiError::internal())?;
            crate::access::record_audit(
                db,
                Some(caller.account_id),
                crate::access::ActorVia::Session,
                "system",
                "invites.list",
                "success",
            )
            .map_err(|_| ApiError::internal())?;
            Ok(Json(json!({ "data": data })))
        })
        .await
}

async fn metadata(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    let account_id = caller.account_id;
    let owner = caller.is_owner;
    let design_allowed = state.instance.environment == crate::access::Environment::Dev;
    state
        .db(move |db| {
            let tx = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|_| ApiError::internal())?;
            let owner =
                owner && store::is_owner(&tx, account_id).map_err(|_| ApiError::internal())?;
            let body = crate::access::metadata::runtime_metadata_in(
                &tx,
                &db_state.instance.state_dir,
                account_id,
                owner,
                design_allowed,
            )
            .map_err(|_| ApiError::internal())?;
            crate::access::record_audit(
                &tx,
                Some(account_id),
                crate::access::ActorVia::Session,
                "system",
                "metadata.read",
                "success",
            )
            .map_err(|_| ApiError::internal())?;
            tx.commit().map_err(|_| ApiError::internal())?;
            Ok(Json(body))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangePassword {
    current_password: Option<String>,
    #[serde(rename = "currentPassword")]
    current_password_camel: Option<String>,
    new_password: Option<String>,
    #[serde(rename = "newPassword")]
    new_password_camel: Option<String>,
}

async fn change_password(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    Json(body): Json<ChangePassword>,
) -> ApiResult<Json<Value>> {
    let current = body
        .current_password_camel
        .or(body.current_password)
        .unwrap_or_default();
    let next = body
        .new_password_camel
        .or(body.new_password)
        .unwrap_or_default();
    let token = cookie::read_cookie(&headers, cookie::SESSION_COOKIE).map(str::to_string);
    let account_id = caller.account_id;
    state
        .db(move |db| {
            crate::access::users::change_password(
                db,
                account_id,
                &current,
                &next,
                token.as_deref(),
            )
            .map_err(|error| {
                ApiError::new(
                    StatusCode::from_u16(error.status).unwrap_or(StatusCode::BAD_REQUEST),
                    error.code,
                    error.message,
                )
            })?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

async fn create_invite(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<InviteBody>,
) -> ApiResult<Json<Value>> {
    if !caller.is_owner {
        return Err(ApiError::forbidden());
    }
    let email = crypto::normalize_email(&body.email)
        .ok_or_else(|| ApiError::invalid("invalid_email", "Enter a valid email"))?;
    let token = crypto::random_token().map_err(|_| ApiError::internal())?;
    let token_hash = crypto::digest_token(&token);
    let owner_id = caller.account_id;
    let local = state
        .db({
            let email = email.clone();
            move |db| {
                if store::account_by_email(db, &email)?.is_some() {
                    return Err(ApiError::conflict(
                        "invite_exists",
                        "That person already has an account",
                    ));
                }
                if store::invite_valid(db, &email)? {
                    return Err(ApiError::conflict(
                        "invite_pending",
                        "An invite is already pending",
                    ));
                }
                db.execute(
                    "INSERT INTO FW_Invite(email, token_hash, created_by, expires_at) VALUES(?,?,?,?)",
                    params![email, token_hash, owner_id, crypto::now() + crypto::INVITE_TTL_SECS],
                )?;
                store::audit(db, Some(owner_id), "invite.create", "success");
                let mode = store::load_config(db)?.map(|c| c.mode);
                Ok(mode == Some(Mode::Local))
            }
        })
        .await?;
    if local {
        Ok(Json(json!({"ok": true, "email": email, "token": token})))
    } else {
        Ok(Json(json!({"ok": true, "email": email})))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AcceptInvite {
    token: String,
    email: String,
    password: String,
}

async fn accept_invite(
    State(state): State<AppState>,
    Json(body): Json<AcceptInvite>,
) -> ApiResult<Response> {
    let config = load_config(&state).await?;
    auth::require_mode(&config, Mode::Local)?;
    let email = crypto::normalize_email(&body.email)
        .ok_or_else(|| ApiError::invalid("invalid_email", "Enter a valid email"))?;
    if !crypto::password_ok(&body.password) {
        return Err(ApiError::invalid(
            "password_short",
            "Password must be at least 12 characters",
        ));
    }
    let password_hash = crypto::hash_password(&body.password).map_err(|_| ApiError::internal())?;
    let token_hash = crypto::digest_token(&body.token);
    let session = state
        .db(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let row: Option<(i64, String, i64, Option<i64>)> = tx
                .query_row(
                    "SELECT id, email, expires_at, accepted_at FROM FW_Invite WHERE token_hash=?",
                    [&token_hash],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((id, invite_email, expires, accepted)) = row else {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "invalid_invite",
                    "The invite is not valid",
                ));
            };
            if accepted.is_some() || expires <= crypto::now() || invite_email != email {
                store::audit(&tx, None, "invite.accept", "denied");
                tx.commit()?;
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "invalid_invite",
                    "The invite is not valid",
                ));
            }
            if store::account_by_email(&tx, &email)?.is_some() {
                return Err(ApiError::conflict(
                    "invite_exists",
                    "That person already has an account",
                ));
            }
            let display = email.split('@').next().unwrap_or(&email);
            let account_id = store::insert_account(&tx, &email, display)?;
            tx.execute(
                "INSERT INTO FW_Credential(account_id, password_hash) VALUES(?,?)",
                params![account_id, password_hash],
            )?;
            tx.execute(
                "UPDATE FW_Invite SET accepted_at=?, accepted_account_id=? WHERE id=?",
                params![crypto::now(), account_id, id],
            )?;
            let token = store::create_session(&tx, account_id, None, None)?;
            store::audit(&tx, Some(account_id), "invite.accept", "success");
            tx.commit()?;
            Ok(token)
        })
        .await?;
    Ok(session_ok(&session))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TransferBody {
    email: String,
}

async fn transfer_owner(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<TransferBody>,
) -> ApiResult<Json<Value>> {
    if !caller.is_owner {
        return Err(ApiError::forbidden());
    }
    auth::fresh_sign_in(&caller)?;
    let email = crypto::normalize_email(&body.email)
        .ok_or_else(|| ApiError::invalid("invalid_email", "Enter a valid email"))?;
    let owner_id = caller.account_id;
    state
        .db(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(target) = store::account_by_email(&tx, &email)? else {
                return Err(ApiError::invalid(
                    "unverified_recipient",
                    "The recipient must already have a verified account",
                ));
            };
            if !target.enabled || target.id == owner_id {
                return Err(ApiError::invalid(
                    "unverified_recipient",
                    "The recipient must already have a verified account",
                ));
            }
            tx.execute(
                "UPDATE FW_InstanceOwner SET account_id=? WHERE id=1 AND account_id=?",
                params![target.id, owner_id],
            )?;
            tx.execute(
                "UPDATE FW_AuthConfig SET owner_email=? WHERE id=1",
                [&email],
            )?;
            store::delete_account_sessions(&tx, owner_id)?;
            store::delete_account_sessions(&tx, target.id)?;
            store::audit(&tx, Some(owner_id), "owner.transfer", "success");
            tx.commit()?;
            Ok(Json(json!({"ok": true})))
        })
        .await
}

fn bind_sso_account(
    db: &mut rusqlite::Connection,
    issuer: &str,
    subject: &str,
    email: &str,
) -> ApiResult<String> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(account_id) = store::identity_account(&tx, issuer, subject)? {
        let account =
            store::account_by_id(&tx, account_id)?.ok_or_else(ApiError::unauthenticated)?;
        if !account.enabled {
            return Err(ApiError::forbidden());
        }
        let token = store::create_session(&tx, account_id, Some(issuer), Some(subject))?;
        tx.commit()?;
        return Ok(token);
    }
    if store::owner_account_id(&tx)?.is_none() {
        match store::claim_owner(&tx, email, Some((issuer, subject))) {
            Ok(account_id) => {
                let token = store::create_session(&tx, account_id, Some(issuer), Some(subject))?;
                tx.commit()?;
                return Ok(token);
            }
            Err(ClaimError::WrongEmail) => {
                store::audit(&tx, None, "owner.claim", "denied");
                tx.commit()?;
                return Err(ApiError::forbidden());
            }
            Err(ClaimError::Closed) => {
                // Another request claimed first; fall through to identity lookup.
            }
            Err(ClaimError::Storage) => return Err(ApiError::internal()),
        }
        if let Some(account_id) = store::identity_account(&tx, issuer, subject)? {
            let token = store::create_session(&tx, account_id, Some(issuer), Some(subject))?;
            tx.commit()?;
            return Ok(token);
        }
    }
    if store::invite_valid(&tx, email)? {
        let display = email.split('@').next().unwrap_or(email);
        let account_id = if let Some(existing) = store::account_by_email(&tx, email)? {
            existing.id
        } else {
            store::insert_account(&tx, email, display)?
        };
        store::bind_identity(&tx, account_id, issuer, subject, email)?;
        store::mark_invite_accepted(&tx, email, account_id)?;
        let token = store::create_session(&tx, account_id, Some(issuer), Some(subject))?;
        store::audit(&tx, Some(account_id), "invite.accept", "success");
        tx.commit()?;
        return Ok(token);
    }
    store::audit(&tx, None, "sso.bind", "denied");
    tx.commit()?;
    Err(ApiError::forbidden())
}

fn claim_api(err: ClaimError) -> ApiError {
    match err {
        ClaimError::WrongEmail => ApiError::forbidden(),
        ClaimError::Closed => ApiError::conflict("setup_closed", "Setup is already complete"),
        ClaimError::Storage => ApiError::internal(),
    }
}

fn session_ok(token: &str) -> Response {
    let mut response = Json(json!({"ok": true})).into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        cookie::session_header(token, crypto::SESSION_TTL_SECS),
    );
    response
}

// Silence unused import if AccessIdentity is only used through extensions.
#[allow(dead_code)]
fn _identity_type(_: AccessIdentity) {}
