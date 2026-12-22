//! Cookie, session, token and unlink gaps.
#[path = "common/auth.rs"]
mod common;

use axum::http::StatusCode;
use common::*;
use formalys::auth::{
    self,
    jwks::{self},
    store::{self, SessionVia},
};
use serde_json::json;

const RSA_CERT: &str = r#"-----BEGIN CERTIFICATE-----
MIIC/zCCAeegAwIBAgIUGteLKAy5NhUtds2ksT0TUO0psaowDQYJKoZIhvcNAQEL
BQAwDzENMAsGA1UEAwwEdGVzdDAeFw0yNjEyMjIwOTMxMzVaFw0zNjEyMTkwOTMx
MzVaMA8xDTALBgNVBAMMBHRlc3QwggEiMA0GCSqGSIb3DQEBAQUAA4IBDwAwggEK
AoIBAQCtHV27oPkGWLZT8+Ilwhk4mit4g5UlHztfvBKKnvtJ2lltLYL+rx0Tqp07
OK9ovwi7OO+PNePDFACd3VzCvMHVWUYmymxSqQkaRE1eezxe+TNedIGKTZZpCngV
T2/wyKrKBHcC7bPZKKkTLD1IJj2QUJIR0aiq+DT3BkWywFrZykDyRDWOuVLPJXQD
j7iZcDt5MMMZFyBLFt8MSD6BfN9wdwDdKa10OsBhgfFeocnjCACPViiTxr23c+vA
YiA819PxwOwj+ztD41u0Q3LjMw8nSpLckvGMf5DnMSIiYTv/roK+8C2XM9SSJh6U
5HHcT+WUcnLXpI7y2sYK9bBx8VDxAgMBAAGjUzBRMB0GA1UdDgQWBBQTUeNaoThN
7MWLZZnngq/S+b2x0zAfBgNVHSMEGDAWgBQTUeNaoThN7MWLZZnngq/S+b2x0zAP
BgNVHRMBAf8EBTADAQH/MA0GCSqGSIb3DQEBCwUAA4IBAQBfl0H4v1+P7uswrAhx
nLfA02emAJ4PfhSfUJgP4N9kc8g7si+LqOTlRWXuVZGtS8GV6JQGE38LcCZqkcqA
trCofPPtifjs2do3w076oxXFLFeXktwvTiWHN/hL0xBOl22+r7gymI/aZ/9pUGwc
uGmi/FhvO98o9I93ZiFirL3szUJEexsDT6B+ypzRDQg1kI9ajpsk3RZJaEfzdbUa
797eWkpIl/UM1SFowEKxq10y86Q49wqpkFzQc0Ws/XdMc2Sp7gi/1NsvMqAK4nwg
H79fPLyf/5PWbagXR7Bj7+aWlLhXF9OLOLiQiY1Vm9886QHwNDOTnr+/ICNGD8T3
jv4H
-----END CERTIFICATE-----
"#;
const PSS_CERT: &str = r#"-----BEGIN CERTIFICATE-----
MIIDZzCCAhqgAwIBAgIUBGyH9o9IDurjKr/KsJpHxnZJ5BQwQgYJKoZIhvcNAQEK
MDWgDzANBglghkgBZQMEAgEFAKEcMBoGCSqGSIb3DQEBCDANBglghkgBZQMEAgEF
AKIEAgIA3jAPMQ0wCwYDVQQDDAR0ZXN0MB4XDTI2MTIyMjA5MzEzNVoXDTM2MTIx
OTA5MzEzNVowDzENMAsGA1UEAwwEdGVzdDCCASAwCwYJKoZIhvcNAQEKA4IBDwAw
ggEKAoIBAQCxLgdOFwAxDCeegog2IZp3ewwa2EKfKJas2ElOTcAbx8oJKgd3e7Th
taZSH6aqyutamU8Z3pOPaEx0g8BCVpznSR8HiI+SUglvZF/BgTGQ8bbmHVhGs7Db
Pq+jOx4eubZwho9WuuWIFNIYGKxXeoV6ikCAMBhA7x6/EX4ijiJcgGOXX/7UIzlR
9wR06vErAc0tGP0v4wyqjg+ZuBqZise1tkalGLkJML0hPDo073nQgqTL+TGLngaN
B0cy9/sY/KHvTHkpZP4aje1uOxiDVukQHHYjV6p0DyOowPdL4p4+kNmPpKw9f8hb
uCkX9RFPt14RYCP53XWIXUzCkFCj2y+pAgMBAAGjUzBRMB0GA1UdDgQWBBRigZ0p
SETeprUr2PlL8Mm+3x6oEDAfBgNVHSMEGDAWgBRigZ0pSETeprUr2PlL8Mm+3x6o
EDAPBgNVHRMBAf8EBTADAQH/MEIGCSqGSIb3DQEBCjA1oA8wDQYJYIZIAWUDBAIB
BQChHDAaBgkqhkiG9w0BAQgwDQYJYIZIAWUDBAIBBQCiBAICAN4DggEBACDCkVwZ
r4a60idC3mVOP1gEQhSsy6LRL76C6mR76JBj/iQoxd6hgrD9cvVdDN3y8aOIXjHM
MHRDtWPPz74kjEPNH3lAUhoLHIqE2A83hcFzhdPurkuBjV0Mpm9UYvPbn3fffX9n
Vz1/7WeBMKhxQdMbcSEtAXBckEzz3zIIKSy3kfi1hEMk0YyzzGcdqb+KA3qCmfTs
e0Jmc+LU+Ju4DA7SEaHrEPTiDOlnPP+bOQB0prWw2R5sMsW9Xyqu4D1hiB+sDL38
mkfn7Lryvd9vqUp1UEUFSgJqPf5ABE/WpB7l5aUhJaWErlDgKFDuDeAK1OZfOrWp
PBQ5fnW6KiXyBBo=
-----END CERTIFICATE-----
"#;

/// An owner with both providers on and one session from each.
fn sso_owner(label: &str) -> (Dir, rusqlite::Connection, String, String) {
    let dir = Dir::new(label);
    init_local_password(dir.path());
    let db = rusqlite::Connection::open(dir.path().join("web.db")).unwrap();
    db.execute_batch(
        "UPDATE FW_AuthConfig SET access_enabled=1, oidc_enabled=1,
           access_issuer='https://access.example.test', access_aud='aud',
           oidc_issuer='https://idp.example.test', oidc_client_id='client';
         INSERT INTO FW_Identity(account_id, issuer, subject, email, provider)
           SELECT account_id, 'https://idp.example.test', 's', 'o@example.test', 'oidc'
           FROM FW_InstanceOwner;",
    )
    .unwrap();
    let owner: i64 = db
        .query_row("SELECT account_id FROM FW_InstanceOwner", [], |r| r.get(0))
        .unwrap();
    let session = |via| {
        store::create_session(
            &db,
            owner,
            via,
            Some("https://idp.example.test"),
            Some("s"),
            None,
        )
        .unwrap()
    };
    let oidc = session(SessionVia::Oidc);
    let access = session(SessionVia::Access);
    (dir, db, oidc, access)
}

fn sessions(db: &rusqlite::Connection, via: &str) -> i64 {
    db.query_row("SELECT count(*) FROM FW_Session WHERE via=?", [via], |r| {
        r.get(0)
    })
    .unwrap()
}

#[tokio::test]
async fn switching_one_provider_off_keeps_the_other_providers_sessions() {
    let (dir, db, _, _) = sso_owner("per-provider");
    let app = app(dir.path());
    let owner = login_owner(&app).await;
    let off = send(
        &app,
        "PUT",
        "/api/system/sign-in-policy",
        Some(json!({"access": {"enabled": false}})),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(off.status, StatusCode::OK);
    assert_eq!((sessions(&db, "access"), sessions(&db, "oidc")), (0, 1));
}

#[tokio::test]
async fn unlinking_the_identity_in_use_clears_the_cookie() {
    let (dir, db, oidc, _) = sso_owner("unlink-self");
    let app = app(dir.path());
    let id: i64 = db
        .query_row("SELECT id FROM FW_Identity", [], |r| r.get(0))
        .unwrap();
    let path = format!("/api/account/identities/{id}");
    let done = send(&app, "DELETE", &path, None, Some(&oidc), None).await;
    assert_eq!(done.status, StatusCode::OK);
    assert!(done.cleared_session());
}

#[tokio::test]
async fn a_stale_sso_cookie_does_not_block_the_sign_in_page() {
    let (dir, db, oidc, _) = sso_owner("stale-cookie");
    db.execute("UPDATE FW_AuthConfig SET oidc_enabled=0", [])
        .unwrap();
    let app = app(dir.path());
    let status = send(&app, "GET", "/api/setup/status", None, Some(&oidc), None).await;
    assert_eq!(status.status, StatusCode::OK);
    assert!(status.cleared_session());

    let second = store::create_session(&db, 1, SessionVia::Oidc, None, None, None).unwrap();
    let login = send(
        &app,
        "POST",
        "/api/login",
        Some(json!({"email": OWNER, "password": PASSWORD})),
        Some(&second),
        None,
    )
    .await;
    assert_eq!(login.status, StatusCode::OK);
    assert!(login.cookie().is_some() && !login.cleared_session());
}

#[tokio::test]
async fn a_failed_oidc_callback_always_clears_its_cookie() {
    let (dir, db, _, _) = sso_owner("callback-cookie");
    // No oidc-secret file: the provider cannot be used.
    db.execute(
        "INSERT INTO FW_OidcLogin(state, nonce, verifier, expires_at, purpose) VALUES('st','n','v',9999999999,'login')",
        [],
    )
    .unwrap();
    let app = app(dir.path());
    let reply = send_cookies(
        &app,
        "GET",
        "/api/auth/oidc/callback?code=c&state=st",
        "__Host-formalys-oidc=st",
    )
    .await;
    assert_eq!(reply.status, StatusCode::BAD_GATEWAY);
    let cleared = reply.headers.get_all("set-cookie").iter().any(|v| {
        v.to_str()
            .is_ok_and(|v| v.starts_with("__Host-formalys-oidc=;"))
    });
    assert!(cleared);
}

#[test]
fn a_missing_session_kind_is_refused() {
    assert!(auth::request_via(None).is_err());
    assert_eq!(
        auth::request_via(Some(&SessionVia::Oidc)).unwrap(),
        SessionVia::Oidc
    );
}

struct Certs(&'static str);
impl auth::http::HttpClient for Certs {
    fn get(&self, _: &str) -> Result<Vec<u8>, auth::http::HttpError> {
        Ok(json!({"public_certs": [{"kid": "c", "cert": self.0}]})
            .to_string()
            .into_bytes())
    }
    fn post_form(&self, _: &str, _: &str) -> Result<Vec<u8>, auth::http::HttpError> {
        Err(auth::http::HttpError)
    }
}

#[test]
fn certificate_keys_must_be_plain_rsa() {
    let rsa = Certs(RSA_CERT);
    assert!(jwks::decoding_key(&rsa, "https://rsa.example.com/certs", "c").is_ok());
    let pss = Certs(PSS_CERT);
    assert!(jwks::decoding_key(&pss, "https://pss.example.com/certs", "c").is_err());
}
