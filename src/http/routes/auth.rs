use crate::{
    auth::{
        self, Caller, SessionBinding,
        access::AccessIdentity,
        client_address::ClientAddress,
        cookie,
        crypto::{self, HashClient},
        gate::GateKey,
        oidc,
        recheck::{self, Need},
        store::{self, SessionVia},
    },
    http::{
        error::{ApiError, ApiResult},
        state::AppState,
    },
};
use axum::{
    Extension, Json, Router,
    extract::{FromRequestParts, Path, Query, State},
    http::{HeaderMap, StatusCode, header, request::Parts},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{delete, get, post},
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
        .route("/api/account/change-password", post(change_password))
        .route("/api/auth/access/session", post(access_session))
        .route("/api/auth/oidc/start", get(oidc_start))
        .route("/api/auth/oidc/callback", get(oidc_callback))
        .route("/api/invites", get(list_invites).post(create_invite))
        .route("/api/metadata", get(metadata))
        .route("/api/invites/accept", post(accept_invite))
        .route("/api/owner/transfer", post(transfer_owner))
        .route("/api/invites/{id}", delete(cancel_invite))
        .route(
            "/api/system/master-admins/{accountId}",
            axum::routing::put(add_master_admin).delete(remove_master_admin),
        )
        .route(
            "/api/system/sign-in-policy",
            get(get_sign_in_policy).put(put_sign_in_policy),
        )
        .route("/api/system/sign-in-policy/test", post(test_sign_in_policy))
        .route("/api/account/identities", get(list_identities))
        .route("/api/account/identities/link", post(start_link))
        .route("/api/account/identities/{id}", delete(unlink_own_identity))
        .route(
            "/api/system/security/users/{id}/allow-sso-link",
            post(allow_sso_link),
        )
        .route(
            "/api/system/security/users/{id}/identities/{identityId}",
            delete(admin_unlink_identity),
        )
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

struct MaybeCaller(Option<Caller>);
impl<S: Send + Sync> FromRequestParts<S> for MaybeCaller {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(parts.extensions.get::<Caller>().cloned()))
    }
}

struct MaybeAccess(Option<AccessIdentity>);
impl<S: Send + Sync> FromRequestParts<S> for MaybeAccess {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(parts.extensions.get::<AccessIdentity>().cloned()))
    }
}

struct RequestVia(store::SessionVia);
impl<S: Send + Sync> FromRequestParts<S> for RequestVia {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        auth::request_via(parts.extensions.get::<store::SessionVia>()).map(Self)
    }
}

fn unlinked() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "sso_unlinked",
        "Sign in with a password and link this identity",
    )
}

async fn setup_status(
    State(state): State<AppState>,
    MaybeAccess(identity): MaybeAccess,
) -> ApiResult<Json<Value>> {
    let config = load_config(&state).await?;
    let required = state
        .db(|db| Ok(store::pending_email(db)?.is_some()))
        .await?;
    // `identify` already verified the assertion for this request.
    let access_ready = config.access_enabled && identity.is_some();
    Ok(Json(json!({
        "required": required,
        "branding": {"title": config.branding_title},
        "signIn": {
            "password": true,
            "access": access_ready,
            "oidc": config.oidc_enabled
        }
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetupComplete {
    code: String,
    email: String,
    password: String,
}

/// Hashing is saturated or failed: nothing was checked or recorded.
fn busy(_: crypto::CryptoError) -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "busy",
        "The server is busy. Try again shortly",
    )
}

fn setup_expired() -> ApiError {
    ApiError::new(
        StatusCode::GONE,
        "setup_expired",
        "The setup code is no longer valid",
    )
}

/// Checks a setup attempt and counts a wrong one. The caller runs it in an
/// immediate transaction and commits before it answers with a refusal.
fn setup_refusal(
    tx: &rusqlite::Connection,
    email: &str,
    code_hash: &[u8],
    source: &str,
) -> ApiResult<Option<ApiError>> {
    let closed = || ApiError::conflict("setup_closed", "Setup is already complete");
    let pending = store::pending_setup(tx)?.ok_or_else(closed)?;
    let setup_hash = pending.setup_hash.ok_or_else(closed)?;
    let refusal = if pending.expires_at.is_none_or(|t| t <= crypto::now()) {
        setup_expired()
    } else if store::setup_blocked(tx, source)? {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "setup_blocked",
            "Too many wrong setup attempts from this address. Try again in 15 minutes",
        )
    } else if pending.email != email || !crypto::constant_eq(&setup_hash, code_hash) {
        store::record_setup_failure(tx, source)?;
        ApiError::new(
            StatusCode::FORBIDDEN,
            "invalid_code",
            "The setup code is not valid",
        )
    } else {
        return Ok(None);
    };
    store::audit(tx, None, "setup.complete", "denied", Some(source));
    Ok(Some(refusal))
}

async fn setup_complete(
    State(state): State<AppState>,
    headers: HeaderMap,
    ClientAddress(source): ClientAddress,
    Json(body): Json<SetupComplete>,
) -> ApiResult<Response> {
    let email = crypto::normalize_email(&body.email)
        .ok_or_else(|| ApiError::invalid("invalid_email", "Enter a valid email"))?;
    if !crypto::password_ok(&body.password) {
        return Err(ApiError::invalid(
            "password_short",
            "Password must be at least 12 characters",
        ));
    }
    let pending = state.db(|db| Ok(store::pending_setup(db)?)).await?;
    let Some(pending) = pending else {
        return Err(ApiError::conflict(
            "setup_closed",
            "Setup is already complete",
        ));
    };
    if pending.setup_hash.is_none() {
        return Err(ApiError::conflict(
            "setup_closed",
            "Setup is already complete",
        ));
    }
    if pending.expires_at.is_none_or(|t| t <= crypto::now()) {
        return Err(setup_expired());
    }
    let code_hash = crypto::hash_setup_code(&body.code);
    let audit_source = source.clone();
    let accepted = state
        .db({
            let email = email.clone();
            let code_hash = code_hash.clone();
            move |db| {
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                if let Some(refusal) = setup_refusal(&tx, &email, &code_hash, &audit_source)? {
                    tx.commit()?;
                    return Err(refusal);
                }
                tx.commit()?;
                Ok(())
            }
        })
        .await;
    accepted?;
    let password_hash = crypto::hash_password_async(HashClient::source(&source), body.password)
        .await
        .map_err(busy)?;
    let incoming = cookie::read_cookie(&headers, cookie::SESSION_COOKIE).map(str::to_string);
    let token = state
        .db(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(refusal) = setup_refusal(&tx, &email, &code_hash, &source)? {
                tx.commit()?;
                return Err(refusal);
            }
            if let Some(old) = incoming.as_deref() {
                store::delete_session(&tx, old)?;
            }
            let display = email.split('@').next().unwrap_or(&email);
            let account_id = store::insert_account(&tx, &email, display)?;
            tx.execute(
                "INSERT INTO FW_Credential(account_id, password_hash) VALUES(?,?)",
                params![account_id, password_hash],
            )?;
            tx.execute(
                "INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,?)",
                [account_id],
            )?;
            tx.execute("DELETE FROM FW_PendingSetup WHERE id=1", [])?;
            store::clear_setup_failures(&tx)?;
            store::audit(
                &tx,
                Some(account_id),
                "owner.claim",
                "success",
                Some(source.as_str()),
            );
            let token = store::create_session(
                &tx,
                account_id,
                SessionVia::Password,
                None,
                None,
                Some(source.as_str()),
            )?;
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

async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    ClientAddress(source): ClientAddress,
    Json(body): Json<LoginBody>,
) -> ApiResult<Response> {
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
    // Held until the failure is recorded or the session exists.
    let _turn = state
        .gates
        .enter(GateKey::SignIn {
            email: email.clone(),
            source: source.clone(),
        })
        .await
        .map_err(busy)?;
    let lookup = state
        .db({
            let email = email.clone();
            let source = source.clone();
            move |db| {
                if store::pending_email(db)?.is_some() {
                    return Err(ApiError::conflict(
                        "setup_required",
                        "Administrator setup is required",
                    ));
                }
                store::prune_expired(db)?;
                let locked = store::login_locked(db, &email, &source)?;
                let source_wait = store::source_delay_secs(db, &source)? > 0;
                let slow = store::account_slow(db, &email)?;
                let account = store::account_by_email(db, &email)?;
                let hash = match &account {
                    Some(account) if account.enabled => store::credential_hash(db, account.id)?,
                    _ => None,
                };
                Ok((locked, source_wait, slow, account, hash))
            }
        })
        .await?;
    let (locked, source_wait, slow, account, hash) = lookup;
    // No hashing: a refused source must not take capacity from anybody else.
    if locked || source_wait {
        state
            .db({
                let email = email.clone();
                move |db| {
                    store::audit(db, None, "login", "denied", Some(source.as_str()));
                    let _ = email;
                    Ok(())
                }
            })
            .await?;
        return Err(ApiError::unauthenticated());
    }
    if slow {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    let client = HashClient::source(&source);
    let verified_hash = hash.clone();
    let verified = if let Some(stored) = hash {
        crypto::verify_password_async(client, password.clone(), stored)
            .await
            .map_err(busy)?
    } else {
        crypto::dummy_verify_async(client, password.clone())
            .await
            .map_err(busy)?;
        false
    };
    let incoming = cookie::read_cookie(&headers, cookie::SESSION_COOKIE).map(str::to_string);
    if !verified {
        state
            .db(move |db| {
                store::record_login_failure(db, &email, &source)?;
                store::audit(
                    db,
                    account.as_ref().map(|a| a.id),
                    "login",
                    "denied",
                    Some(source.as_str()),
                );
                Ok(())
            })
            .await?;
        return Err(ApiError::unauthenticated());
    }
    let account = account.ok_or_else(ApiError::unauthenticated)?;
    let state_dir = state.instance.state_dir.clone();
    let token = state
        .db(move |db| {
            let tx = recheck::write_tx(
                &state_dir,
                "login",
                db,
                Need {
                    account_id: account.id,
                    ..Need::default()
                },
            )?;
            // The lock and the password may have changed during the hashing.
            if store::login_locked(&tx, &email, &source)?
                || store::credential_hash(&tx, account.id)? != verified_hash
            {
                store::audit(
                    &tx,
                    Some(account.id),
                    "login",
                    "denied",
                    Some(source.as_str()),
                );
                tx.commit()?;
                return Err(ApiError::unauthenticated());
            }
            store::clear_login_failures(&tx, &email, &source)?;
            if let Some(old) = incoming.as_deref() {
                store::delete_session(&tx, old)?;
            }
            let token = store::create_session(
                &tx,
                account.id,
                SessionVia::Password,
                None,
                None,
                Some(source.as_str()),
            )?;
            store::audit_via(
                &tx,
                Some(account.id),
                Some("password"),
                "login",
                "success",
                Some(source.as_str()),
            );
            tx.commit()?;
            Ok(token)
        })
        .await?;
    Ok(session_ok(&token))
}

async fn logout(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    if let Some(token) = cookie::read_cookie(&headers, cookie::SESSION_COOKIE).map(str::to_string) {
        let runs = crate::ai::chat::runs::store_for(&state.instance.state_dir);
        state
            .db(move |db| {
                let account_id = store::lookup_session(db, &token)?.map(|s| s.account.id);
                store::delete_session(db, &token)?;
                if let Some(account_id) = account_id {
                    store::clear_pending_auth(db, account_id)?;
                }
                store::audit(db, account_id, "logout", "success", Some(source.as_str()));
                Ok(())
            })
            .await?;
        runs.recheck(None);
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
            let primary = store::is_primary_owner(db, account.id)?;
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
                "isPrimaryOwner": primary,
                "ssoLinked": crate::access::sso_linked(db, account.id),
                "capabilities": {
                    "invite": owner,
                    "transferOwner": primary,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

async fn access_session(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    headers: HeaderMap,
    MaybeCaller(caller): MaybeCaller,
    MaybeAccess(identity): MaybeAccess,
    Json(_body): Json<Empty>,
) -> ApiResult<Response> {
    let config = load_config(&state).await?;
    auth::require_sso(config.access_enabled)?;
    let identity = if let Some(identity) = identity {
        identity
    } else {
        match verified_access(&state, &config, &headers).await? {
            Some(identity) => identity,
            None => return Ok(auth::issuer_unavailable()),
        }
    };
    let incoming = cookie::read_cookie(&headers, cookie::SESSION_COOKIE).map(str::to_string);
    let linking = if let Some(caller) = caller.as_ref() {
        let account_id = caller.account_id;
        state
            .db(move |db| Ok(store::link_intent(db, account_id)?.as_deref() == Some("access")))
            .await?
    } else {
        false
    };
    // Verified with other settings than this request saw: start again.
    auth::require_sso(config.access_issuer.as_deref() == Some(identity.issuer.as_str()))?;
    let source_key = source.clone();
    let state_dir = state.instance.state_dir.clone();
    let token = state
        .db(move |db| {
            recheck::seam::run(&state_dir, "sso", db);
            bind_sso(
                &source_key,
                db,
                &config,
                Sso {
                    caller: caller.as_ref(),
                    session: caller.as_ref().and(incoming.as_deref()),
                    binding: caller
                        .as_ref()
                        .and(incoming.as_deref())
                        .map(crypto::digest_token),
                    identity: &identity,
                    provider: "access",
                    incoming: incoming.as_deref(),
                    linking,
                },
            )
        })
        .await?;
    Ok(session_ok(&token))
}

async fn verified_access(
    state: &AppState,
    config: &store::AuthConfig,
    headers: &HeaderMap,
) -> ApiResult<Option<AccessIdentity>> {
    let Some(assertion) = crate::http::guard::single(
        headers,
        axum::http::HeaderName::from_static("cf-access-jwt-assertion"),
    ) else {
        return Err(ApiError::unauthenticated());
    };
    let assertion = assertion.to_string();
    let http = crate::auth::http::client_for(&state.instance.state_dir);
    let loopback = crate::auth::http::loopback_allowed(&state.instance.state_dir);
    let config = config.clone();
    let verified = tokio::task::spawn_blocking(move || {
        crate::auth::access::verify_assertion(http.as_ref(), &config, &assertion, loopback)
    })
    .await
    .map_err(|_| ApiError::internal())?;
    match verified {
        Ok(identity) => Ok(Some(identity)),
        Err(crate::auth::jwks::JwksError::Unavailable) => Ok(None),
        Err(crate::auth::jwks::JwksError::Invalid) => Err(ApiError::unauthenticated()),
    }
}

#[derive(Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct StartQuery {
    link: Option<String>,
}

async fn oidc_start(
    State(state): State<AppState>,
    MaybeCaller(caller): MaybeCaller,
    headers: HeaderMap,
    Query(query): Query<StartQuery>,
) -> ApiResult<Response> {
    let config = load_config(&state).await?;
    auth::require_sso(config.oidc_enabled)?;
    let linking = query.link.as_deref() == Some("1");
    let session = cookie::read_cookie(&headers, cookie::SESSION_COOKIE).map(str::to_string);
    let session_digest = crypto::digest_token(session.as_deref().unwrap_or_default());
    if linking {
        let Some(caller) = caller.as_ref() else {
            return Err(ApiError::unauthenticated());
        };
        let account_id = caller.account_id;
        let digest = session_digest.clone();
        let allowed = state
            .db(move |db| {
                Ok(
                    store::link_intent(db, account_id)?.as_deref() == Some("oidc")
                        && store::link_intent_bound(db, account_id, &digest)?,
                )
            })
            .await?;
        if !allowed {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "reauth_required",
                "Sign in again to continue",
            ));
        }
    }
    let state_token = crypto::random_token().map_err(|_| ApiError::internal())?;
    let nonce = crypto::random_token().map_err(|_| ApiError::internal())?;
    let verifier = crypto::random_token().map_err(|_| ApiError::internal())?;
    let origin = state.instance.origin.clone();
    let http = crate::auth::http::client_for(&state.instance.state_dir);
    let loopback = crate::auth::http::loopback_allowed(&state.instance.state_dir);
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
            loopback,
            linking,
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
    let purpose = if linking { "link" } else { "login" };
    let account_id = caller.as_ref().map(|c| c.account_id);
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            // The provider was asked in between: read everything again.
            let tx = match account_id {
                Some(account_id) => recheck::write_tx(
                    &state_dir,
                    "oidc_start",
                    db,
                    Need {
                        account_id,
                        owner: false,
                        session: Some(session.as_deref().unwrap_or_default()),
                    },
                )?,
                None => {
                    recheck::seam::run(&state_dir, "oidc_start", db);
                    db.transaction_with_behavior(TransactionBehavior::Immediate)?
                }
            };
            recheck::provider_unchanged(&tx, &config, "oidc")?;
            if linking
                && let Some(account_id) = account_id
                && (store::link_intent(&tx, account_id)?.as_deref() != Some("oidc")
                    || !store::link_intent_bound(&tx, account_id, &session_digest)?)
            {
                return Err(ApiError::unauthenticated());
            }
            tx.execute(
                "INSERT INTO FW_OidcLogin(state, nonce, verifier, expires_at, purpose, account_id) VALUES(?,?,?,?,?,?)",
                params![stored_state, nonce, verifier, expires, purpose, account_id],
            )?;
            if linking {
                tx.execute(
                    "INSERT INTO FW_OidcLinkBinding(state, session_digest) VALUES(?, ?)",
                    params![stored_state, session_digest],
                )?;
            }
            tx.commit()?;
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
    state: State<AppState>,
    headers: HeaderMap,
    query: Query<CallbackQuery>,
    ClientAddress(source): ClientAddress,
) -> Response {
    match oidc_sign_in(ClientAddress(source), state, headers, query).await {
        Ok(response) => response,
        Err(err) => {
            let mut response = err.into_response();
            response
                .headers_mut()
                .append(header::SET_COOKIE, cookie::clear_oidc());
            response
        }
    }
}

async fn oidc_sign_in(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CallbackQuery>,
) -> ApiResult<Response> {
    let config = load_config(&state).await?;
    auth::require_sso(config.oidc_enabled)?;
    if query.error.is_some() {
        return Err(ApiError::unauthenticated());
    }
    let Some(code) = query.code else {
        return Err(ApiError::unauthenticated());
    };
    let Some(state_q) = query.state else {
        return Err(ApiError::unauthenticated());
    };
    let Some(cookie_state) = cookie::read_cookie(&headers, cookie::OIDC_COOKIE).map(str::to_string)
    else {
        return Err(ApiError::unauthenticated());
    };
    if !crypto::constant_eq(cookie_state.as_bytes(), state_q.as_bytes()) {
        return Err(ApiError::unauthenticated());
    }
    let stored = state
        .db({
            let state_q = state_q.clone();
            move |db| {
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                // Read first: deleting the login takes its binding along.
                let bound: Option<Vec<u8>> = tx
                    .query_row(
                        "SELECT session_digest FROM FW_OidcLinkBinding WHERE state=?",
                        [&state_q],
                        |r| r.get(0),
                    )
                    .optional()?;
                let row: Option<(String, String, i64, String, Option<i64>)> = tx
                    .query_row(
                        "DELETE FROM FW_OidcLogin WHERE state=? RETURNING nonce, verifier, expires_at, purpose, account_id",
                        [&state_q],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    )
                    .optional()?;
                tx.commit()?;
                Ok(row.map(|row| (row, bound)))
            }
        })
        .await?;
    let Some(((nonce, verifier, expires, purpose, account_id), bound)) = stored else {
        return Err(ApiError::unauthenticated());
    };
    if expires <= crypto::now() {
        return Err(ApiError::unauthenticated());
    }
    let origin = state.instance.origin.clone();
    let http = crate::auth::http::client_for(&state.instance.state_dir);
    let loopback = crate::auth::http::loopback_allowed(&state.instance.state_dir);
    let secret = oidc::read_secret(&state.instance.state_dir).map_err(|_| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "issuer_unavailable",
            "The identity provider is unavailable",
        )
    })?;
    let started = config.clone();
    let identity = tokio::task::spawn_blocking(move || {
        crate::auth::oidc::exchange_code(
            http.as_ref(),
            &config,
            &secret,
            &origin,
            &code,
            &verifier,
            &nonce,
            loopback,
        )
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::unauthenticated())?;
    let incoming = cookie::read_cookie(&headers, cookie::SESSION_COOKIE).map(str::to_string);
    let access_identity = AccessIdentity {
        issuer: identity.issuer.clone(),
        subject: identity.subject.clone(),
        email: identity.email.clone(),
        iat: identity.auth_time,
    };
    let caller = if purpose == "link" {
        let Some(id) = account_id else {
            return Err(ApiError::unauthenticated());
        };
        let enabled = state
            .db(move |db| {
                Ok(store::account_by_id(db, id)?
                    .filter(|account| account.enabled)
                    .map(|account| Caller {
                        account_id: account.id,
                        email: account.email,
                        is_owner: false,
                        signed_in_at: crypto::now(),
                    }))
            })
            .await?;
        match enabled {
            Some(caller) => Some(caller),
            None => return Err(ApiError::unauthenticated()),
        }
    } else {
        None
    };
    let linking = purpose == "link";
    let source_key = source.clone();
    let state_dir = state.instance.state_dir.clone();
    let token = state
        .db(move |db| {
            recheck::seam::run(&state_dir, "sso", db);
            bind_sso(
                &source_key,
                db,
                &started,
                Sso {
                    caller: caller.as_ref(),
                    // The callback carries no session cookie: the session that
                    // started the round trip stands for it.
                    session: None,
                    binding: bound,
                    identity: &access_identity,
                    provider: "oidc",
                    incoming: incoming.as_deref(),
                    linking,
                },
            )
        })
        .await?;
    let mut response = Html(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"0;url=/\"><title>Signed in</title></head><body><p>Signed in.</p><p><a href=\"/\">Continue</a></p></body></html>",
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

struct Sso<'a> {
    caller: Option<&'a Caller>,
    session: Option<&'a str>,
    /// Digest of the session that asks to link.
    binding: Option<Vec<u8>>,
    identity: &'a AccessIdentity,
    provider: &'a str,
    incoming: Option<&'a str>,
    linking: bool,
}

fn bind_sso(
    source: &str,
    db: &mut rusqlite::Connection,
    started: &store::AuthConfig,
    request: Sso<'_>,
) -> ApiResult<String> {
    let Sso {
        caller,
        session,
        binding,
        identity,
        provider,
        incoming,
        linking,
    } = request;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // The provider may have been switched off or changed during the exchange.
    recheck::provider_unchanged(&tx, started, provider)?;
    store::prune_expired(&tx)?;
    if let (Some(caller), Some(token)) = (caller, session)
        && store::lookup_session(&tx, token)?.map(|session| session.account.id)
            != Some(caller.account_id)
    {
        return Err(ApiError::unauthenticated());
    }
    let via = if provider == "access" {
        SessionVia::Access
    } else {
        SessionVia::Oidc
    };
    let intent = match caller {
        Some(caller) => store::link_intent(&tx, caller.account_id)?,
        None => None,
    };
    if linking || intent.is_some() {
        let Some(caller) = caller else {
            store::audit(&tx, None, "sso.link", "denied", Some(source));
            tx.commit()?;
            return Err(ApiError::unauthenticated());
        };
        let confirmed = match binding {
            Some(digest) => store::link_intent_bound(&tx, caller.account_id, &digest)?,
            None => false,
        };
        if intent.as_deref() != Some(provider) || !confirmed {
            store::audit(
                &tx,
                Some(caller.account_id),
                "sso.link",
                "denied",
                Some(source),
            );
            tx.commit()?;
            return Err(ApiError::unauthenticated());
        }
        let account = store::account_by_id(&tx, caller.account_id)?
            .filter(|account| account.enabled)
            .ok_or_else(ApiError::unauthenticated)?;
        if store::identity_account(&tx, &identity.issuer, &identity.subject)?.is_some() {
            store::audit(&tx, Some(account.id), "sso.link", "denied", Some(source));
            tx.commit()?;
            return Err(ApiError::conflict(
                "identity_taken",
                "That identity is already linked",
            ));
        }
        attach_identity(source, &tx, account.id, identity, provider)?;
        tx.execute("DELETE FROM FW_LinkIntent WHERE account_id=?", [account.id])?;
        if let Some(old) = incoming {
            store::delete_session(&tx, old)?;
        }
        let token = store::create_session(
            &tx,
            account.id,
            via,
            Some(&identity.issuer),
            Some(&identity.subject),
            Some(source),
        )?;
        tx.commit()?;
        return Ok(token);
    }
    if let Some(account_id) = store::identity_account(&tx, &identity.issuer, &identity.subject)? {
        let account =
            store::account_by_id(&tx, account_id)?.ok_or_else(ApiError::unauthenticated)?;
        if !account.enabled {
            store::audit(&tx, Some(account_id), "sso.login", "denied", Some(source));
            tx.commit()?;
            return Err(ApiError::unauthenticated());
        }
        tx.execute(
            "UPDATE FW_Identity SET email=? WHERE issuer=? AND subject=?",
            params![identity.email, identity.issuer, identity.subject],
        )?;
        if let Some(old) = incoming {
            store::delete_session(&tx, old)?;
        }
        let token = store::create_session(
            &tx,
            account_id,
            via,
            Some(&identity.issuer),
            Some(&identity.subject),
            Some(source),
        )?;
        store::audit_via(
            &tx,
            Some(account_id),
            Some(provider),
            "sso.login",
            "success",
            Some(source),
        );
        tx.commit()?;
        return Ok(token);
    }
    if let Some(account_id) = store::link_allow_by_email(&tx, &identity.email)? {
        attach_identity(source, &tx, account_id, identity, provider)?;
        tx.execute(
            "UPDATE FW_SsoLinkAllow SET used_at=? WHERE account_id=?",
            params![crypto::now(), account_id],
        )?;
        if let Some(old) = incoming {
            store::delete_session(&tx, old)?;
        }
        let token = store::create_session(
            &tx,
            account_id,
            via,
            Some(&identity.issuer),
            Some(&identity.subject),
            Some(source),
        )?;
        tx.commit()?;
        return Ok(token);
    }
    store::audit(&tx, None, "sso.unlinked", "denied", Some(source));
    tx.commit()?;
    Err(unlinked())
}

fn attach_identity(
    source: &str,
    tx: &rusqlite::Transaction<'_>,
    account_id: i64,
    identity: &AccessIdentity,
    provider: &str,
) -> ApiResult<()> {
    if store::identity_account(tx, &identity.issuer, &identity.subject)?.is_some() {
        return Err(ApiError::conflict(
            "identity_taken",
            "That identity is already linked",
        ));
    }
    let existing: Option<i64> = tx
        .query_row(
            "SELECT id FROM FW_Identity WHERE account_id=? AND provider=?",
            params![account_id, provider],
            |r| r.get(0),
        )
        .optional()?;
    if existing.is_some() {
        return Err(ApiError::conflict(
            "identity_exists",
            "This account already has that sign-in method",
        ));
    }
    store::bind_identity(
        tx,
        account_id,
        &identity.issuer,
        &identity.subject,
        &identity.email,
        provider,
    )?;
    store::audit_via(
        tx,
        Some(account_id),
        Some(provider),
        "sso.link",
        "success",
        Some(source),
    );
    Ok(())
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
    let (mut body, registry, locale) = state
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
            let registry = crate::data::live_registry(&db_state.instance.state_dir, &tx)
                .map_err(|_| ApiError::internal())?;
            let locale: String = tx
                .query_row(
                    "SELECT locale FROM FW_Account WHERE id=?1",
                    [account_id],
                    |row| row.get(0),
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
            Ok((body, registry, locale))
        })
        .await?;
    // After the transaction: translating needs no database.
    crate::access::translate_metadata(&mut body, &registry, &locale);
    Ok(Json(body))
}

async fn create_invite(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<InviteBody>,
) -> ApiResult<Json<Value>> {
    auth::require_owner(&caller)?;
    let email = crypto::normalize_email(&body.email)
        .ok_or_else(|| ApiError::invalid("invalid_email", "Enter a valid email"))?;
    let token = crypto::random_token().map_err(|_| ApiError::internal())?;
    let token_hash = crypto::digest_token(&token);
    let owner_id = caller.account_id;
    let state_dir = state.instance.state_dir.clone();
    state
        .db({
            let email = email.clone();
            move |db| {
                let db = recheck::write_tx(&state_dir, "invite", db, owner(owner_id))?;
                if store::account_by_email(&db, &email)?.is_some() {
                    return Err(ApiError::conflict(
                        "invite_exists",
                        "That person already has an account",
                    ));
                }
                if store::invite_valid(&db, &email)? {
                    return Err(ApiError::conflict(
                        "invite_pending",
                        "An invite is already pending",
                    ));
                }
                db.execute(
                    "INSERT INTO FW_Invite(email, token_hash, created_by, expires_at) VALUES(?,?,?,?)",
                    params![email, token_hash, owner_id, crypto::now() + crypto::INVITE_TTL_SECS],
                )?;
                store::audit(&db, Some(owner_id), "invite.create", "success", Some(source.as_str()));
                db.commit()?;
                Ok(())
            }
        })
        .await?;
    Ok(Json(json!({"ok": true, "email": email, "token": token})))
}

/// Takes back an invite nobody has accepted. Its link then answers like an unknown one.
/// An accept running at the same time takes the writer lock either before or after this.
async fn cancel_invite(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let account_id = caller.account_id;
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            recheck::seam::run(&state_dir, "invite_cancel", db);
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let refuse = |error: ApiError| {
                store::audit(
                    &tx,
                    Some(account_id),
                    "invite.cancel",
                    "denied",
                    Some(source.as_str()),
                );
                Ok::<_, ApiError>(error)
            };
            let refusal = if !crate::access::account_enabled(&tx, account_id)
                || !store::is_owner(&tx, account_id)?
            {
                Some(refuse(ApiError::forbidden())?)
            } else {
                let id: i64 = id.parse().unwrap_or(0);
                let accepted: Option<bool> = tx
                    .query_row(
                        "SELECT accepted_at IS NOT NULL FROM FW_Invite WHERE id=?",
                        [id],
                        |r| r.get(0),
                    )
                    .optional()?;
                match accepted {
                    None => Some(ApiError::not_found()),
                    Some(true) => Some(refuse(ApiError::conflict(
                        "invite_accepted",
                        "The invite has already been accepted",
                    ))?),
                    Some(false) => {
                        tx.execute("DELETE FROM FW_Invite WHERE id=?", [id])?;
                        store::audit(
                            &tx,
                            Some(account_id),
                            "invite.cancel",
                            "success",
                            Some(source.as_str()),
                        );
                        None
                    }
                }
            };
            tx.commit()?;
            refusal.map_or(Ok(()), Err)
        })
        .await?;
    Ok(Json(json!({"ok": true})))
}

/// The checks of a change to the list of Master Admins, read inside its transaction:
/// the caller is still signed in and is the primary owner, with a fresh password sign-in.
fn primary_owner_refusal(
    tx: &rusqlite::Connection,
    caller: &Caller,
    via: SessionVia,
    session: Option<&SessionBinding>,
) -> ApiResult<Option<ApiError>> {
    auth::still_signed_in(tx, caller, session)?;
    if !crate::access::account_enabled(tx, caller.account_id)
        || !store::is_primary_owner(tx, caller.account_id)?
    {
        return Ok(Some(ApiError::forbidden()));
    }
    Ok(auth::fresh_sign_in(caller, via).err())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MasterAdminBody {
    #[serde(default)]
    confirmation: String,
}

async fn add_master_admin(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    caller: Caller,
    via: RequestVia,
    session: Option<Extension<SessionBinding>>,
    Path(id): Path<String>,
    Json(body): Json<MasterAdminBody>,
) -> ApiResult<Json<Value>> {
    let state_dir = state.instance.state_dir.clone();
    let runs = crate::ai::chat::runs::store_for(&state_dir);
    state
        .db(move |db| {
            recheck::seam::run(&state_dir, "master_admin_add", db);
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let refusal = match primary_owner_refusal(
                &tx,
                &caller,
                via.0,
                session.as_ref().map(|session| &session.0),
            )? {
                Some(refusal) => Some(refusal),
                None => grant_master_admin(&tx, caller.account_id, &id, &body.confirmation)?,
            };
            store::audit(
                &tx,
                Some(caller.account_id),
                "master-admin.add",
                if refusal.is_some() {
                    "denied"
                } else {
                    "success"
                },
                Some(source.as_str()),
            );
            tx.commit()?;
            refusal.map_or(Ok(()), Err)
        })
        .await?;
    runs.recheck(None);
    Ok(Json(json!({"ok": true})))
}

/// `Some` refuses without a change.
fn grant_master_admin(
    tx: &rusqlite::Connection,
    actor: i64,
    id: &str,
    confirmation: &str,
) -> ApiResult<Option<ApiError>> {
    let Some(account) = store::account_by_id(tx, id.parse().unwrap_or(0))? else {
        return Ok(Some(ApiError::not_found()));
    };
    if !account.enabled || store::holds_owner_right(tx, account.id)? {
        return Ok(Some(ApiError::conflict(
            "not_eligible",
            "Choose an enabled account that is not a Master Admin yet",
        )));
    }
    if crypto::normalize_email(confirmation).as_deref() != Some(account.email.as_str()) {
        return Ok(Some(ApiError::invalid(
            "confirmation",
            "Type the email of the account to confirm",
        )));
    }
    tx.execute(
        "INSERT INTO FW_InstanceAdmin(account_id, granted_by) VALUES(?, ?)",
        params![account.id, actor],
    )?;
    // Whatever was opened on the account before does not gain the new right.
    store::delete_account_sessions(tx, account.id)?;
    store::clear_pending_auth(tx, account.id)?;
    tx.execute(
        "DELETE FROM FW_SsoLinkAllow WHERE account_id=? AND used_at IS NULL",
        [account.id],
    )?;
    Ok(None)
}

async fn remove_master_admin(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    caller: Caller,
    via: RequestVia,
    session: Option<Extension<SessionBinding>>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let state_dir = state.instance.state_dir.clone();
    let runs = crate::ai::chat::runs::store_for(&state_dir);
    let target: i64 = id.parse().unwrap_or(0);
    let directory = state_dir.clone();
    state
        .db(move |db| {
            recheck::seam::run(&directory, "master_admin_remove", db);
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let refusal = match primary_owner_refusal(
                &tx,
                &caller,
                via.0,
                session.as_ref().map(|session| &session.0),
            )? {
                Some(refusal) => Some(refusal),
                None => revoke_master_admin(&tx, target)?,
            };
            store::audit(
                &tx,
                Some(caller.account_id),
                "master-admin.remove",
                if refusal.is_some() {
                    "denied"
                } else {
                    "success"
                },
                Some(source.as_str()),
            );
            tx.commit()?;
            refusal.map_or(Ok(()), Err)
        })
        .await?;
    super::backups::forget_tickets(&state_dir, target);
    runs.recheck(None);
    Ok(Json(json!({"ok": true})))
}

/// Takes the right away with everything that was opened or issued under it. The account
/// keeps its roles and app access.
fn revoke_master_admin(tx: &rusqlite::Connection, id: i64) -> ApiResult<Option<ApiError>> {
    if store::is_primary_owner(tx, id)? {
        return Ok(Some(ApiError::conflict(
            "primary_owner",
            "The primary owner stays a Master Admin. Transfer ownership instead",
        )));
    }
    if tx.execute("DELETE FROM FW_InstanceAdmin WHERE account_id=?", [id])? == 0 {
        return Ok(Some(ApiError::not_found()));
    }
    store::delete_account_sessions(tx, id)?;
    store::clear_pending_auth(tx, id)?;
    for statement in [
        "UPDATE FW_AiToken SET revoked_at=unixepoch() WHERE account_id=? AND revoked_at IS NULL",
        "UPDATE FW_ViewToken SET revokedAt=unixepoch() WHERE account_id=? AND revokedAt IS NULL",
        "UPDATE FW_FunctionToken SET revokedAt=unixepoch() WHERE account_id=? AND revokedAt IS NULL",
        "DELETE FROM FW_Invite WHERE created_by=? AND accepted_at IS NULL",
        "DELETE FROM FW_SsoLinkAllow WHERE used_at IS NULL AND account_id IN
             (SELECT account_id FROM FW_SsoLinkAllowBy WHERE created_by=?)",
    ] {
        tx.execute(statement, [id])?;
    }
    Ok(None)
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
    headers: HeaderMap,
    ClientAddress(source): ClientAddress,
    Json(body): Json<AcceptInvite>,
) -> ApiResult<Response> {
    let email = crypto::normalize_email(&body.email)
        .ok_or_else(|| ApiError::invalid("invalid_email", "Enter a valid email"))?;
    if !crypto::password_ok(&body.password) {
        return Err(ApiError::invalid(
            "password_short",
            "Password must be at least 12 characters",
        ));
    }
    let token_hash = crypto::digest_token(&body.token);
    let invite_ok = state
        .db({
            let email = email.clone();
            let token_hash = token_hash.clone();
            move |db| {
                let row: Option<(String, i64, Option<i64>)> = db
                    .query_row(
                        "SELECT email, expires_at, accepted_at FROM FW_Invite WHERE token_hash=?",
                        [&token_hash],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                Ok(matches!(
                    row,
                    Some((invite_email, expires, None))
                        if invite_email == email && expires > crypto::now()
                ))
            }
        })
        .await?;
    if !invite_ok {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "invalid_invite",
            "The invite is not valid",
        ));
    }
    let password_hash = crypto::hash_password_async(HashClient::source(&source), body.password)
        .await
        .map_err(busy)?;
    let incoming = cookie::read_cookie(&headers, cookie::SESSION_COOKIE).map(str::to_string);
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
                store::audit(&tx, None, "invite.accept", "denied", Some(source.as_str()));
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
            if let Some(old) = incoming.as_deref() {
                store::delete_session(&tx, old)?;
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
            let token = store::create_session(
                &tx,
                account_id,
                SessionVia::Password,
                None,
                None,
                Some(source.as_str()),
            )?;
            store::audit(
                &tx,
                Some(account_id),
                "invite.accept",
                "success",
                Some(source.as_str()),
            );
            tx.commit()?;
            Ok(token)
        })
        .await?;
    Ok(session_ok(&session))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangePassword {
    #[serde(rename = "currentPassword")]
    current_password: String,
    #[serde(rename = "newPassword")]
    new_password: String,
}

async fn change_password(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    Json(body): Json<ChangePassword>,
) -> ApiResult<Response> {
    if !crypto::password_ok(&body.new_password) {
        return Err(ApiError::invalid(
            "password_short",
            "Password must be at least 12 characters",
        ));
    }
    let account_id = caller.account_id;
    let session = cookie::read_cookie(&headers, cookie::SESSION_COOKIE)
        .unwrap_or_default()
        .to_string();
    let session_key = cookie::read_cookie(&headers, cookie::SESSION_COOKIE)
        .map(store::session_key)
        .unwrap_or_else(|| "none".into());
    let _turn = state
        .gates
        .enter(GateKey::Confirm {
            account_id,
            session_key: session_key.clone(),
        })
        .await
        .map_err(busy)?;
    let lookup = state
        .db({
            let session_key = session_key.clone();
            let session = session.clone();
            move |db| {
                store::prune_expired(db)?;
                // A change made while this request waited ends its session.
                if !session.is_empty() && store::lookup_session(db, &session)?.is_none() {
                    return Err(ApiError::unauthenticated());
                }
                let locked = store::confirm_locked(db, account_id, &session_key)?;
                let stored = store::credential_hash(db, account_id)?;
                Ok((locked, stored))
            }
        })
        .await?;
    let (locked, stored) = lookup;
    if locked {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "wrong_password",
            "Current password is incorrect",
        ));
    }
    let Some(stored) = stored else {
        crypto::dummy_verify_async(HashClient::SignedIn(account_id), body.current_password)
            .await
            .map_err(busy)?;
        state
            .db({
                let session_key = session_key.clone();
                move |db| {
                    store::record_confirm_failure(db, account_id, &session_key)?;
                    store::audit_via(
                        db,
                        Some(account_id),
                        Some("password"),
                        "password.change",
                        "denied",
                        Some(source.as_str()),
                    );
                    Ok(())
                }
            })
            .await?;
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "wrong_password",
            "Current password is incorrect",
        ));
    };
    let client = HashClient::SignedIn(account_id);
    if !crypto::verify_password_async(client.clone(), body.current_password, stored)
        .await
        .map_err(busy)?
    {
        state
            .db({
                let session_key = session_key.clone();
                move |db| {
                    store::record_confirm_failure(db, account_id, &session_key)?;
                    store::audit_via(
                        db,
                        Some(account_id),
                        Some("password"),
                        "password.change",
                        "denied",
                        Some(source.as_str()),
                    );
                    Ok(())
                }
            })
            .await?;
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "wrong_password",
            "Current password is incorrect",
        ));
    }
    state
        .db({
            let session_key = session_key.clone();
            move |db| {
                store::clear_confirm_failures(db, account_id, &session_key)?;
                Ok(())
            }
        })
        .await?;
    let password_hash = crypto::hash_password_async(client, body.new_password)
        .await
        .map_err(busy)?;
    let state_dir = state.instance.state_dir.clone();
    let token = state
        .db(move |db| {
            let tx = recheck::write_tx(
                &state_dir,
                "change_password",
                db,
                Need {
                    account_id,
                    owner: false,
                    session: Some(&session),
                },
            )?;
            tx.execute(
                "UPDATE FW_Credential SET password_hash=? WHERE account_id=?",
                params![password_hash, account_id],
            )?;
            store::delete_account_sessions(&tx, account_id)?;
            store::clear_pending_auth(&tx, account_id)?;
            let token = store::create_session(
                &tx,
                account_id,
                SessionVia::Password,
                None,
                None,
                Some(source.as_str()),
            )?;
            store::audit_via(
                &tx,
                Some(account_id),
                Some("password"),
                "password.change",
                "success",
                Some(source.as_str()),
            );
            tx.commit()?;
            Ok(token)
        })
        .await?;
    Ok(session_ok(&token))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TransferBody {
    email: String,
}

async fn transfer_owner(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    caller: Caller,
    via: RequestVia,
    Json(body): Json<TransferBody>,
) -> ApiResult<Response> {
    auth::require_owner(&caller)?;
    auth::fresh_sign_in(&caller, via.0)?;
    let email = crypto::normalize_email(&body.email)
        .ok_or_else(|| ApiError::invalid("invalid_email", "Enter a valid email"))?;
    let owner_id = caller.account_id;
    let runs = crate::ai::chat::runs::store_for(&state.instance.state_dir);
    state
        .db(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !store::is_primary_owner(&tx, owner_id)? {
                store::audit(
                    &tx,
                    Some(owner_id),
                    "owner.transfer",
                    "denied",
                    Some(source.as_str()),
                );
                tx.commit()?;
                return Err(ApiError::forbidden());
            }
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
            let updated = tx.execute(
                "UPDATE FW_InstanceOwner SET account_id=? WHERE id=1 AND account_id=?",
                params![target.id, owner_id],
            )?;
            if updated != 1 {
                return Err(ApiError::conflict(
                    "owner_changed",
                    "Ownership changed; try again",
                ));
            }
            tx.execute(
                "UPDATE FW_AuthConfig SET owner_email=? WHERE id=1",
                [&email],
            )?;
            // Neither side stays listed: a row of the former primary owner can be left
            // from a run of an earlier release.
            tx.execute(
                "DELETE FROM FW_InstanceAdmin WHERE account_id IN (?, ?)",
                [target.id, owner_id],
            )?;
            store::delete_account_sessions(&tx, owner_id)?;
            store::delete_account_sessions(&tx, target.id)?;
            store::clear_pending_auth(&tx, owner_id)?;
            store::clear_pending_auth(&tx, target.id)?;
            store::audit(
                &tx,
                Some(owner_id),
                "owner.transfer",
                "success",
                Some(source.as_str()),
            );
            tx.commit()?;
            Ok(())
        })
        .await?;
    // Runs on the server's command-line connection were the former primary owner's.
    runs.recheck(None);
    let mut response = Json(json!({"ok": true})).into_response();
    response
        .headers_mut()
        .append(header::SET_COOKIE, cookie::clear_session());
    Ok(response)
}

async fn get_sign_in_policy(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    caller: Caller,
) -> ApiResult<Json<Value>> {
    auth::require_owner(&caller)?;
    let account_id = caller.account_id;
    state
        .db(move |db| {
            store::audit(
                db,
                Some(account_id),
                "signin.read",
                "success",
                Some(source.as_str()),
            );
            Ok(())
        })
        .await?;
    sign_in_policy(&state).await
}

async fn sign_in_policy(state: &AppState) -> ApiResult<Json<Value>> {
    let config = load_config(state).await?;
    let secret_set = oidc::read_secret(&state.instance.state_dir).is_ok();
    Ok(Json(json!({
        "password": true,
        "access": {
            "enabled": config.access_enabled,
            "issuer": config.access_issuer,
            "aud": config.access_aud,
            "tested": config.access_tested_at.is_some()
        },
        "oidc": {
            "enabled": config.oidc_enabled,
            "issuer": config.oidc_issuer,
            "clientId": config.oidc_client_id,
            "secretSet": secret_set,
            "tested": config.oidc_tested_at.is_some()
        }
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyBody {
    access: Option<AccessPolicy>,
    oidc: Option<OidcPolicy>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccessPolicy {
    enabled: Option<bool>,
    issuer: Option<String>,
    aud: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OidcPolicy {
    enabled: Option<bool>,
    issuer: Option<String>,
    #[serde(rename = "clientId")]
    client_id: Option<String>,
    #[serde(rename = "clientSecret")]
    client_secret: Option<String>,
}

async fn put_sign_in_policy(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    caller: Caller,
    via: RequestVia,
    Json(body): Json<PolicyBody>,
) -> ApiResult<Json<Value>> {
    auth::require_owner(&caller)?;
    auth::fresh_sign_in(&caller, via.0)?;
    let owner_id = caller.account_id;
    let loopback = crate::auth::http::loopback_allowed(&state.instance.state_dir);
    if let Some(access) = body.access.as_ref() {
        if let Some(issuer) = access.issuer.as_deref() {
            validate_issuer(issuer, loopback)?;
        }
        if let Some(aud) = access.aud.as_deref()
            && aud.is_empty()
        {
            return Err(ApiError::invalid("invalid_aud", "Enter an audience"));
        }
    }
    if let Some(oidc_body) = body.oidc.as_ref() {
        if let Some(issuer) = oidc_body.issuer.as_deref() {
            validate_issuer(issuer, loopback)?;
        }
        if let Some(client_id) = oidc_body.client_id.as_deref()
            && client_id.is_empty()
        {
            return Err(ApiError::invalid("invalid_client", "Enter a client id"));
        }
        if let Some(secret) = oidc_body.client_secret.as_deref()
            && secret.is_empty()
        {
            return Err(ApiError::invalid("invalid_secret", "Enter a client secret"));
        }
    }
    let access = body.access;
    let oidc_body = body.oidc;
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            let tx = recheck::write_tx(&state_dir, "policy", db, owner(owner_id))?;
            let mut config = store::load_config(&tx)?.ok_or_else(ApiError::internal)?;
            // Every check reads the settings this transaction holds.
            let switch_off_first = || {
                ApiError::conflict(
                    "test_required",
                    "Switch the provider off before changing its settings",
                )
            };
            if config.access_enabled
                && let Some(access) = access.as_ref()
                && access.enabled != Some(false)
                && (access
                    .issuer
                    .as_ref()
                    .is_some_and(|v| config.access_issuer.as_ref() != Some(v))
                    || access
                        .aud
                        .as_ref()
                        .is_some_and(|v| config.access_aud.as_ref() != Some(v)))
            {
                return Err(switch_off_first());
            }
            if config.oidc_enabled
                && let Some(oidc_body) = oidc_body.as_ref()
                && oidc_body.enabled != Some(false)
                && (oidc_body
                    .issuer
                    .as_ref()
                    .is_some_and(|v| config.oidc_issuer.as_ref() != Some(v))
                    || oidc_body
                        .client_id
                        .as_ref()
                        .is_some_and(|v| config.oidc_client_id.as_ref() != Some(v))
                    || oidc_body.client_secret.is_some())
            {
                return Err(switch_off_first());
            }
            let mut new_secret = None;
            if let Some(access) = access {
                if let Some(issuer) = access.issuer {
                    validate_issuer(&issuer, loopback)?;
                    config.access_issuer = Some(issuer);
                    config.access_tested_at = None;
                }
                if let Some(aud) = access.aud {
                    if aud.is_empty() {
                        return Err(ApiError::invalid("invalid_aud", "Enter an audience"));
                    }
                    config.access_aud = Some(aud);
                    config.access_tested_at = None;
                }
                if let Some(enabled) = access.enabled {
                    if enabled {
                        if config.access_tested_at.is_none()
                            || config.access_issuer.is_none()
                            || config.access_aud.is_none()
                        {
                            return Err(ApiError::conflict(
                                "test_required",
                                "Test the connection before enabling",
                            ));
                        }
                    } else if config.access_enabled {
                        store::delete_sso_sessions(&tx, SessionVia::Access)?;
                        store::clear_all_pending_auth(&tx)?;
                    }
                    config.access_enabled = enabled;
                }
            }
            if let Some(oidc_body) = oidc_body {
                if let Some(issuer) = oidc_body.issuer {
                    validate_issuer(&issuer, loopback)?;
                    config.oidc_issuer = Some(issuer);
                    config.oidc_tested_at = None;
                }
                if let Some(client_id) = oidc_body.client_id {
                    if client_id.is_empty() {
                        return Err(ApiError::invalid("invalid_client", "Enter a client id"));
                    }
                    config.oidc_client_id = Some(client_id);
                    config.oidc_tested_at = None;
                }
                if let Some(secret) = oidc_body.client_secret {
                    config.oidc_secret_digest = Some(oidc::secret_digest(&secret));
                    config.oidc_tested_at = None;
                    new_secret = Some(secret);
                }
                if let Some(enabled) = oidc_body.enabled {
                    if enabled {
                        if config.oidc_tested_at.is_none()
                            || config.oidc_issuer.is_none()
                            || config.oidc_client_id.is_none()
                            || !oidc::secret_matches(&state_dir, &config)
                        {
                            return Err(ApiError::conflict(
                                "test_required",
                                "Test the connection before enabling",
                            ));
                        }
                    } else if config.oidc_enabled {
                        store::delete_sso_sessions(&tx, SessionVia::Oidc)?;
                        store::clear_all_pending_auth(&tx)?;
                    }
                    config.oidc_enabled = enabled;
                }
            }
            tx.execute(
                "UPDATE FW_AuthConfig SET access_enabled=?, oidc_enabled=?, access_issuer=?, access_aud=?, oidc_issuer=?, oidc_client_id=?, access_tested_at=?, oidc_tested_at=?, oidc_secret_digest=? WHERE id=1",
                params![
                    config.access_enabled as i64,
                    config.oidc_enabled as i64,
                    config.access_issuer,
                    config.access_aud,
                    config.oidc_issuer,
                    config.oidc_client_id,
                    config.access_tested_at,
                    config.oidc_tested_at,
                    config.oidc_secret_digest
                ],
            )?;
            store::audit(&tx, Some(owner_id), "signin.policy", "success", Some(source.as_str()));
            tx.commit()?;
            // Replaced only once "not tested" is durable. If this does not
            // happen, the digest keeps the old file from being tested or used.
            // Still under the writer lock, so two changes cannot interleave.
            if let Some(secret) = new_secret {
                oidc::write_secret(&state_dir, &secret).map_err(|_| ApiError::internal())?;
            }
            Ok(())
        })
        .await?;
    sign_in_policy(&state).await
}

fn validate_issuer(issuer: &str, loopback_ok: bool) -> ApiResult<()> {
    let url = url::Url::parse(issuer)
        .map_err(|_| ApiError::invalid("invalid_issuer", "Enter an HTTPS issuer URL"))?;
    let loopback_host = match url.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    let scheme_ok =
        url.scheme() == "https" || (loopback_ok && url.scheme() == "http" && loopback_host);
    if !scheme_ok {
        return Err(ApiError::invalid(
            "invalid_issuer",
            "Enter an HTTPS issuer URL",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ApiError::invalid(
            "invalid_issuer",
            "Enter an HTTPS issuer URL",
        ));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(ApiError::invalid(
            "invalid_issuer",
            "Enter an HTTPS issuer URL",
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TestBody {
    provider: String,
}

async fn test_sign_in_policy(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    caller: Caller,
    via: RequestVia,
    headers: HeaderMap,
    Json(body): Json<TestBody>,
) -> ApiResult<Json<Value>> {
    auth::require_owner(&caller)?;
    auth::fresh_sign_in(&caller, via.0)?;
    let session = cookie::read_cookie(&headers, cookie::SESSION_COOKIE)
        .unwrap_or_default()
        .to_string();
    let config = load_config(&state).await?;
    let http = crate::auth::http::client_for(&state.instance.state_dir);
    let loopback = crate::auth::http::loopback_allowed(&state.instance.state_dir);
    let provider = body.provider.clone();
    let config_clone = config.clone();
    let secret = if provider == "oidc" {
        Some(oidc::read_secret(&state.instance.state_dir).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "issuer_unavailable",
                "The identity provider is unavailable",
            )
        })?)
    } else {
        None
    };
    let tested_digest = secret.as_deref().map(oidc::secret_digest);
    tokio::task::spawn_blocking(move || match provider.as_str() {
        "access" => {
            let issuer = config_clone.access_issuer.as_deref().ok_or(())?;
            let aud = config_clone.access_aud.as_deref().ok_or(())?;
            if aud.is_empty() {
                return Err(());
            }
            let url = crate::auth::jwks::resolve_jwks_url(http.as_ref(), issuer, true, loopback)
                .map_err(|_| ())?;
            let body = http.get(&url).map_err(|_| ())?;
            crate::auth::jwks::jwks_has_rs256_key(&body).map_err(|_| ())
        }
        "oidc" => {
            let secret = secret.as_deref().ok_or(())?;
            crate::auth::oidc::test_client(http.as_ref(), &config_clone, secret, loopback)
                .map_err(|_| ())
        }
        _ => Err(()),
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
    let now = crypto::now();
    let provider = body.provider;
    let access_issuer = config.access_issuer.clone();
    let access_aud = config.access_aud.clone();
    let oidc_issuer = config.oidc_issuer.clone();
    let oidc_client_id = config.oidc_client_id.clone();
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            let db = recheck::write_tx(
                &state_dir,
                "test_policy",
                db,
                Need {
                    account_id: caller.account_id,
                    owner: true,
                    session: Some(&session),
                },
            )?;
            let updated = match provider.as_str() {
                "access" => db.execute(
                    "UPDATE FW_AuthConfig SET access_tested_at=? WHERE id=1 AND access_issuer IS ? AND access_aud IS ?",
                    params![now, access_issuer, access_aud],
                )?,
                "oidc" => db.execute(
                    "UPDATE FW_AuthConfig SET oidc_tested_at=? WHERE id=1 AND oidc_issuer IS ? AND oidc_client_id IS ? AND oidc_secret_digest IS ?",
                    params![now, oidc_issuer, oidc_client_id, tested_digest],
                )?,
                _ => 0,
            };
            if updated != 1 {
                return Err(ApiError::conflict(
                    "test_required",
                    "Provider settings changed during the test",
                ));
            }
            store::audit(&db, Some(caller.account_id), "signin.test", "success", Some(source.as_str()));
            db.commit()?;
            Ok(Json(json!({"ok": true, "provider": provider})))
        })
        .await
}

async fn list_identities(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let account_id = caller.account_id;
    state
        .db(move |db| {
            let rows = store::identities_for(db, account_id)?;
            let items: Vec<Value> = rows
                .into_iter()
                .map(|r| {
                    json!({
                        "id": r.id,
                        "provider": r.provider,
                        "issuer": r.issuer,
                        "email": r.email
                    })
                })
                .collect();
            Ok(Json(json!({"identities": items})))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkBody {
    password: String,
    provider: String,
}

async fn start_link(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    Json(body): Json<LinkBody>,
) -> ApiResult<Json<Value>> {
    if body.provider != "access" && body.provider != "oidc" {
        return Err(ApiError::invalid("invalid_provider", "Choose a provider"));
    }
    let config = load_config(&state).await?;
    if body.provider == "access" {
        auth::require_sso(config.access_enabled)?;
    } else {
        auth::require_sso(config.oidc_enabled)?;
    }
    let session_key = cookie::read_cookie(&headers, cookie::SESSION_COOKIE)
        .map(store::session_key)
        .unwrap_or_else(|| "none".into());
    let _turn = state
        .gates
        .enter(GateKey::Confirm {
            account_id: caller.account_id,
            session_key: session_key.clone(),
        })
        .await
        .map_err(busy)?;
    let lookup = state
        .db({
            let id = caller.account_id;
            let session_key = session_key.clone();
            move |db| {
                store::prune_expired(db)?;
                let locked = store::confirm_locked(db, id, &session_key)?;
                let hash = store::credential_hash(db, id)?;
                Ok((locked, hash))
            }
        })
        .await?;
    let (locked, hash) = lookup;
    if locked {
        return Err(ApiError::unauthenticated());
    }
    let hash = hash.ok_or_else(ApiError::unauthenticated)?;
    let client = HashClient::SignedIn(caller.account_id);
    if !crypto::verify_password_async(client, body.password.clone(), hash)
        .await
        .map_err(busy)?
    {
        let id = caller.account_id;
        state
            .db(move |db| {
                store::record_confirm_failure(db, id, &session_key)?;
                Ok(())
            })
            .await?;
        return Err(ApiError::unauthenticated());
    }
    let id = caller.account_id;
    state
        .db({
            let session_key = session_key.clone();
            move |db| {
                store::clear_confirm_failures(db, id, &session_key)?;
                Ok(())
            }
        })
        .await?;
    let provider = body.provider.clone();
    let account_id = caller.account_id;
    let session = cookie::read_cookie(&headers, cookie::SESSION_COOKIE)
        .unwrap_or_default()
        .to_string();
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            let tx = recheck::write_tx(
                &state_dir,
                "start_link",
                db,
                Need {
                    account_id,
                    owner: false,
                    session: Some(&session),
                },
            )?;
            recheck::provider_unchanged(&tx, &config, &provider)?;
            tx.execute(
                "INSERT INTO FW_LinkIntent(account_id, provider, expires_at) VALUES(?,?,?)
                 ON CONFLICT(account_id) DO UPDATE SET provider=excluded.provider, expires_at=excluded.expires_at",
                params![account_id, provider, crypto::now() + crypto::LINK_INTENT_SECS],
            )?;
            store::bind_link_intent(&tx, account_id, &session)?;
            store::audit(&tx, Some(account_id), "sso.link.start", "success", Some(source.as_str()));
            tx.commit()?;
            Ok(())
        })
        .await?;
    if body.provider == "oidc" {
        Ok(Json(
            json!({"ok": true, "next": "/api/auth/oidc/start?link=1"}),
        ))
    } else {
        Ok(Json(
            json!({"ok": true, "next": "/api/auth/access/session"}),
        ))
    }
}

async fn unlink_own_identity(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    caller: Caller,
    via: RequestVia,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let account_id = caller.account_id;
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            let tx = recheck::write_tx(
                &state_dir,
                "unlink",
                db,
                Need {
                    account_id,
                    ..Need::default()
                },
            )?;
            let Some(row) = store::identity_by_id(&tx, id)? else {
                return Err(ApiError::not_found());
            };
            if row.account_id != account_id {
                return Err(ApiError::not_found());
            }
            tx.execute("DELETE FROM FW_Identity WHERE id=?", [id])?;
            tx.execute(
                "DELETE FROM FW_Session WHERE account_id=? AND via IN ('access','oidc')",
                [account_id],
            )?;
            store::audit(
                &tx,
                Some(account_id),
                "sso.unlink",
                "success",
                Some(source.as_str()),
            );
            tx.commit()?;
            Ok(())
        })
        .await?;
    let mut response = Json(json!({"ok": true})).into_response();
    // The session in use ended with the identity it came from.
    if via.0.is_sso() {
        response
            .headers_mut()
            .append(header::SET_COOKIE, cookie::clear_session());
    }
    Ok(response)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AllowLinkBody {
    email: String,
}

async fn allow_sso_link(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    caller: Caller,
    via: RequestVia,
    Path(id): Path<i64>,
    Json(body): Json<AllowLinkBody>,
) -> ApiResult<Json<Value>> {
    auth::require_owner(&caller)?;
    auth::fresh_sign_in(&caller, via.0)?;
    let email = crypto::normalize_email(&body.email)
        .ok_or_else(|| ApiError::invalid("invalid_email", "Enter a valid email"))?;
    let owner_id = caller.account_id;
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            let db = recheck::write_tx(&state_dir, "allow_link", db, owner(owner_id))?;
            let Some(account) = store::account_by_id(&db, id)? else {
                return Err(ApiError::not_found());
            };
            if !account.enabled {
                return Err(ApiError::not_found());
            }
            refuse_other_master_admin(&db, owner_id, id)?;
            store::prune_expired(&db)?;
            if store::active_allow_email_taken(&db, &email, id)? {
                return Err(ApiError::conflict(
                    "link_email_taken",
                    "That expected email is already allowed for another account",
                ));
            }
            db.execute(
                "INSERT INTO FW_SsoLinkAllow(account_id, expected_email, expires_at, used_at) VALUES(?,?,?,NULL)
                 ON CONFLICT(account_id) DO UPDATE SET expected_email=excluded.expected_email, expires_at=excluded.expires_at, used_at=NULL",
                params![id, email, crypto::now() + crypto::LINK_ALLOW_SECS],
            )?;
            db.execute(
                "INSERT INTO FW_SsoLinkAllowBy(account_id, created_by) VALUES(?,?)
                 ON CONFLICT(account_id) DO UPDATE SET created_by=excluded.created_by",
                params![id, owner_id],
            )?;
            store::audit(&db, Some(owner_id), "sso.link.allow", "success", Some(source.as_str()));
            db.commit()?;
            Ok(Json(json!({"ok": true})))
        })
        .await
}

async fn admin_unlink_identity(
    ClientAddress(source): ClientAddress,
    State(state): State<AppState>,
    caller: Caller,
    via: RequestVia,
    Path((id, identity_id)): Path<(i64, i64)>,
) -> ApiResult<Json<Value>> {
    auth::require_owner(&caller)?;
    auth::fresh_sign_in(&caller, via.0)?;
    let owner_id = caller.account_id;
    let state_dir = state.instance.state_dir.clone();
    state
        .db(move |db| {
            let tx = recheck::write_tx(&state_dir, "admin_unlink", db, owner(owner_id))?;
            let Some(row) = store::identity_by_id(&tx, identity_id)? else {
                return Err(ApiError::not_found());
            };
            if row.account_id != id {
                return Err(ApiError::not_found());
            }
            refuse_other_master_admin(&tx, owner_id, id)?;
            tx.execute("DELETE FROM FW_Identity WHERE id=?", [identity_id])?;
            tx.execute(
                "DELETE FROM FW_Session WHERE account_id=? AND via IN ('access','oidc')",
                [id],
            )?;
            store::audit(
                &tx,
                Some(owner_id),
                "sso.unlink",
                "success",
                Some(source.as_str()),
            );
            tx.commit()?;
            Ok(Json(json!({"ok": true})))
        })
        .await
}

/// Sign-in methods of another Master Admin are left to the primary owner.
fn refuse_other_master_admin(db: &rusqlite::Connection, actor: i64, target: i64) -> ApiResult<()> {
    if store::may_change_account(db, actor, target)? {
        Ok(())
    } else {
        Err(ApiError::conflict(
            "conflict",
            "Only the primary owner can change another Master Admin's account",
        ))
    }
}

fn owner(account_id: i64) -> Need<'static> {
    Need {
        account_id,
        owner: true,
        session: None,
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
