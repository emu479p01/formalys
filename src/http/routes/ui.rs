//! Embedded 1.0 frontend shell and native ES module assets.
//! Serves the SPA shell for page URLs and static assets under `/ui/`
//! with a strict Content-Security-Policy (no inline scripts or styles).

use crate::http::{error::ApiError, state::AppState};
use axum::{
    Router,
    extract::Path,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};

const STRICT_CSP: &str = "default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'";

const SHELL_HTML: &str = include_str!("../../../web/shell.html");

struct Asset {
    path: &'static str,
    content_type: &'static str,
    body: &'static [u8],
}

const JS: &str = "text/javascript; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const PNG: &str = "image/png";
const WOFF2: &str = "font/woff2";
const TEXT: &str = "text/plain; charset=utf-8";

/// Font files carry their version in the name, so a browser may keep them.
const FONT_CACHE: &str = "public, max-age=31536000, immutable";

const LOGO_PNG: &[u8] = include_bytes!("../../../web/assets/logo.png");
const FAVICON_PNG: &[u8] = include_bytes!("../../../web/assets/favicon.png");

const ASSETS: &[Asset] = &[
    Asset {
        path: "assets/logo.png",
        content_type: PNG,
        body: LOGO_PNG,
    },
    Asset {
        path: "assets/favicon.png",
        content_type: PNG,
        body: FAVICON_PNG,
    },
    Asset {
        path: "assets/fonts/inter-4.1-latin.woff2",
        content_type: WOFF2,
        body: include_bytes!("../../../web/assets/fonts/inter-4.1-latin.woff2"),
    },
    Asset {
        path: "assets/fonts/IBMPlexSansThai-1.1.0-Regular.woff2",
        content_type: WOFF2,
        body: include_bytes!("../../../web/assets/fonts/IBMPlexSansThai-1.1.0-Regular.woff2"),
    },
    Asset {
        path: "assets/fonts/IBMPlexSansThai-1.1.0-Medium.woff2",
        content_type: WOFF2,
        body: include_bytes!("../../../web/assets/fonts/IBMPlexSansThai-1.1.0-Medium.woff2"),
    },
    Asset {
        path: "assets/fonts/IBMPlexSansThai-1.1.0-SemiBold.woff2",
        content_type: WOFF2,
        body: include_bytes!("../../../web/assets/fonts/IBMPlexSansThai-1.1.0-SemiBold.woff2"),
    },
    Asset {
        path: "assets/fonts/IBMPlexSansThai-1.1.0-Bold.woff2",
        content_type: WOFF2,
        body: include_bytes!("../../../web/assets/fonts/IBMPlexSansThai-1.1.0-Bold.woff2"),
    },
    Asset {
        path: "assets/fonts/OFL-Inter.txt",
        content_type: TEXT,
        body: include_bytes!("../../../web/assets/fonts/OFL-Inter.txt"),
    },
    Asset {
        path: "assets/fonts/OFL-IBM-Plex.txt",
        content_type: TEXT,
        body: include_bytes!("../../../web/assets/fonts/OFL-IBM-Plex.txt"),
    },
    Asset {
        path: "assets/fonts/SOURCES.txt",
        content_type: TEXT,
        body: include_bytes!("../../../web/assets/fonts/SOURCES.txt"),
    },
    Asset {
        path: "settings/functionTokens.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/functionTokens.js"),
    },
    Asset {
        path: "settings/viewTokens.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/viewTokens.js"),
    },
    Asset {
        path: "shell.css",
        content_type: CSS,
        body: include_bytes!("../../../web/shell.css"),
    },
    Asset {
        path: "core/api.js",
        content_type: JS,
        body: include_bytes!("../../../web/core/api.js"),
    },
    Asset {
        path: "core/aiChatShared.js",
        content_type: JS,
        body: include_bytes!("../../../web/core/aiChatShared.js"),
    },
    Asset {
        path: "core/app.js",
        content_type: JS,
        body: include_bytes!("../../../web/core/app.js"),
    },
    Asset {
        path: "core/dom.js",
        content_type: JS,
        body: include_bytes!("../../../web/core/dom.js"),
    },
    Asset {
        path: "core/i18n.js",
        content_type: JS,
        body: include_bytes!("../../../web/core/i18n.js"),
    },
    Asset {
        path: "core/nav.js",
        content_type: JS,
        body: include_bytes!("../../../web/core/nav.js"),
    },
    Asset {
        path: "core/registry.js",
        content_type: JS,
        body: include_bytes!("../../../web/core/registry.js"),
    },
    Asset {
        path: "core/richText.js",
        content_type: JS,
        body: include_bytes!("../../../web/core/richText.js"),
    },
    Asset {
        path: "core/router.js",
        content_type: JS,
        body: include_bytes!("../../../web/core/router.js"),
    },
    Asset {
        path: "core/state.js",
        content_type: JS,
        body: include_bytes!("../../../web/core/state.js"),
    },
    Asset {
        path: "core/locales/en.js",
        content_type: JS,
        body: include_bytes!("../../../web/core/locales/en.js"),
    },
    Asset {
        path: "core/locales/th.js",
        content_type: JS,
        body: include_bytes!("../../../web/core/locales/th.js"),
    },
    Asset {
        path: "auth/chrome.js",
        content_type: JS,
        body: include_bytes!("../../../web/auth/chrome.js"),
    },
    Asset {
        path: "auth/invite.js",
        content_type: JS,
        body: include_bytes!("../../../web/auth/invite.js"),
    },
    Asset {
        path: "auth/login.js",
        content_type: JS,
        body: include_bytes!("../../../web/auth/login.js"),
    },
    Asset {
        path: "auth/setup.js",
        content_type: JS,
        body: include_bytes!("../../../web/auth/setup.js"),
    },
    Asset {
        path: "home/home.js",
        content_type: JS,
        body: include_bytes!("../../../web/home/home.js"),
    },
    Asset {
        path: "settings/account.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/account.js"),
    },
    Asset {
        path: "settings/applications.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/applications.js"),
    },
    Asset {
        path: "settings/backups.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/backups.js"),
    },
    Asset {
        path: "settings/data.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/data.js"),
    },
    Asset {
        path: "settings/instance.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/instance.js"),
    },
    Asset {
        path: "settings/invites.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/invites.js"),
    },
    Asset {
        path: "settings/mail.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/mail.js"),
    },
    Asset {
        path: "settings/reauth.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/reauth.js"),
    },
    Asset {
        path: "settings/roles.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/roles.js"),
    },
    Asset {
        path: "settings/settings.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/settings.js"),
    },
    Asset {
        path: "settings/aiData.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/aiData.js"),
    },
    Asset {
        path: "settings/signIn.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/signIn.js"),
    },
    Asset {
        path: "settings/updates.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/updates.js"),
    },
    Asset {
        path: "settings/aiTools.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/aiTools.js"),
    },
    Asset {
        path: "settings/ai.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/ai.js"),
    },
    Asset {
        path: "settings/users.js",
        content_type: JS,
        body: include_bytes!("../../../web/settings/users.js"),
    },
    Asset {
        path: "designer/designer.css",
        content_type: CSS,
        body: include_bytes!("../../../web/designer/designer.css"),
    },
    Asset {
        path: "designer/model.js",
        content_type: JS,
        body: include_bytes!("../../../web/designer/model.js"),
    },
    Asset {
        path: "designer/store.js",
        content_type: JS,
        body: include_bytes!("../../../web/designer/store.js"),
    },
    Asset {
        path: "designer/changeFlow.js",
        content_type: JS,
        body: include_bytes!("../../../web/designer/changeFlow.js"),
    },
    Asset {
        path: "designer/functionEditor.js",
        content_type: JS,
        body: include_bytes!("../../../web/designer/functionEditor.js"),
    },
    Asset {
        path: "designer/schemaEditor.js",
        content_type: JS,
        body: include_bytes!("../../../web/designer/schemaEditor.js"),
    },
    Asset {
        path: "designer/editorsCore.js",
        content_type: JS,
        body: include_bytes!("../../../web/designer/editorsCore.js"),
    },
    Asset {
        path: "designer/editorsSecondary.js",
        content_type: JS,
        body: include_bytes!("../../../web/designer/editorsSecondary.js"),
    },
    Asset {
        path: "designer/wizard.js",
        content_type: JS,
        body: include_bytes!("../../../web/designer/wizard.js"),
    },
    Asset {
        path: "designer/aiProposals.js",
        content_type: JS,
        body: include_bytes!("../../../web/designer/aiProposals.js"),
    },
    Asset {
        path: "designer/aiChat.js",
        content_type: JS,
        body: include_bytes!("../../../web/designer/aiChat.js"),
    },
    Asset {
        path: "designer/packages.js",
        content_type: JS,
        body: include_bytes!("../../../web/designer/packages.js"),
    },
    Asset {
        path: "designer/designer.js",
        content_type: JS,
        body: include_bytes!("../../../web/designer/designer.js"),
    },
    Asset {
        path: "report/report.css",
        content_type: CSS,
        body: include_bytes!("../../../web/report/report.css"),
    },
    Asset {
        path: "report/geometry.js",
        content_type: JS,
        body: include_bytes!("../../../web/report/geometry.js"),
    },
    Asset {
        path: "report/history.js",
        content_type: JS,
        body: include_bytes!("../../../web/report/history.js"),
    },
    Asset {
        path: "report/tablix.js",
        content_type: JS,
        body: include_bytes!("../../../web/report/tablix.js"),
    },
    Asset {
        path: "report/designer.js",
        content_type: JS,
        body: include_bytes!("../../../web/report/designer.js"),
    },
    Asset {
        path: "work/work.css",
        content_type: CSS,
        body: include_bytes!("../../../web/work/work.css"),
    },
    Asset {
        path: "work/format.js",
        content_type: JS,
        body: include_bytes!("../../../web/work/format.js"),
    },
    Asset {
        path: "work/logic.js",
        content_type: JS,
        body: include_bytes!("../../../web/work/logic.js"),
    },
    Asset {
        path: "work/formRenderer.js",
        content_type: JS,
        body: include_bytes!("../../../web/work/formRenderer.js"),
    },
    Asset {
        path: "work/functionInputs.js",
        content_type: JS,
        body: include_bytes!("../../../web/work/functionInputs.js"),
    },
    Asset {
        path: "work/lineGrid.js",
        content_type: JS,
        body: include_bytes!("../../../web/work/lineGrid.js"),
    },
    Asset {
        path: "work/part2.js",
        content_type: JS,
        body: include_bytes!("../../../web/work/part2.js"),
    },
    Asset {
        path: "work/listPage.js",
        content_type: JS,
        body: include_bytes!("../../../web/work/listPage.js"),
    },
    Asset {
        path: "work/formPage.js",
        content_type: JS,
        body: include_bytes!("../../../web/work/formPage.js"),
    },
    Asset {
        path: "work/aiAssistant.js",
        content_type: JS,
        body: include_bytes!("../../../web/work/aiAssistant.js"),
    },
    Asset {
        path: "work/work.js",
        content_type: JS,
        body: include_bytes!("../../../web/work/work.js"),
    },
];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(shell))
        .route("/favicon.ico", get(favicon))
        .route("/setup", get(shell))
        .route("/login", get(shell))
        .route("/invite", get(shell))
        .route("/signed-out", get(shell))
        .route("/expired", get(shell))
        .route("/app/{app}", get(shell))
        .route("/app/{app}/{*rest}", get(shell))
        .route("/designer", get(shell))
        .route("/designer/{*rest}", get(shell))
        .route("/settings", get(shell))
        .route("/settings/{*rest}", get(shell))
        .route("/system/{*rest}", get(shell))
        .route("/account", get(shell))
        .route("/account/{*rest}", get(shell))
        .route("/action/{name}", get(shell))
        .route("/report/{name}", get(shell))
        .route("/ui/{*path}", get(asset))
}

fn with_security_headers(content_type: &'static str, body: &'static [u8]) -> Response {
    let mut res = (StatusCode::OK, body).into_response();
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(STRICT_CSP),
    );
    res
}

async fn shell() -> Response {
    with_security_headers("text/html; charset=utf-8", SHELL_HTML.as_bytes())
}

async fn favicon() -> Response {
    with_security_headers(PNG, FAVICON_PNG)
}

async fn asset(Path(path): Path<String>) -> Response {
    let trimmed = path.trim_start_matches('/');
    match ASSETS.iter().find(|a| a.path == trimmed) {
        Some(found) => {
            let mut res = with_security_headers(found.content_type, found.body);
            if found.content_type == WOFF2 {
                res.headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static(FONT_CACHE));
            }
            res
        }
        None => {
            let mut res = ApiError::not_found().into_response();
            let headers = res.headers_mut();
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            headers.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            headers.insert(
                header::REFERRER_POLICY,
                HeaderValue::from_static("no-referrer"),
            );
            headers.insert(
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(STRICT_CSP),
            );
            res
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        access::Environment,
        http::{app, state::InstanceInfo},
        schema,
    };
    use axum::{body::Body, http::Request};
    use std::collections::HashSet;
    use tower::ServiceExt;

    const ORIGIN: &str = "https://forms.example.test";

    fn test_app(dir: &std::path::Path) -> Router {
        let instance = schema::Instance {
            name: "test-ui",
            environment: "DEV",
            origin: ORIGIN,
        };
        let db = schema::initialize(&dir.join("web.db"), instance, |_| Ok(())).unwrap();
        let info = InstanceInfo {
            name: "test-ui".into(),
            environment: Environment::Dev,
            origin: ORIGIN.into(),
            state_dir: dir.into(),
        };
        app::build(AppState::new(info, db))
    }

    #[tokio::test]
    async fn serves_shell_for_page_urls_with_strict_csp_and_leaves_api_404() {
        let dir =
            std::env::temp_dir().join(format!("formalys-ui-{:016x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let router = test_app(&dir);

        let page_paths = [
            "/",
            "/setup",
            "/login",
            "/invite",
            "/signed-out",
            "/expired",
            "/app/billing",
            "/app/billing/form/invoice",
            "/app/billing/form/invoice/42",
            "/designer",
            "/designer/app/billing/model/core",
            "/settings",
            "/settings/users",
            "/settings/sign-in",
            "/settings/backups",
            "/settings/updates",
            "/account",
            "/account/security",
            "/account/password",
            "/action/approve",
            "/report/summary",
        ];

        for path in page_paths {
            let req = Request::get(path)
                .header("host", "forms.example.test")
                .body(Body::empty())
                .unwrap();
            let res = router.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK, "expected 200 for {path}");
            assert_eq!(
                res.headers()[header::CONTENT_TYPE],
                "text/html; charset=utf-8"
            );
            assert_eq!(res.headers()[header::CONTENT_SECURITY_POLICY], STRICT_CSP);
            assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
            assert_eq!(res.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
            assert_eq!(res.headers()[header::REFERRER_POLICY], "no-referrer");
            let body = axum::body::to_bytes(res.into_body(), 16_384).await.unwrap();
            let html = std::str::from_utf8(&body).unwrap();
            assert!(
                html.contains("/ui/core/app.js"),
                "shell missing entrypoint for {path}"
            );
        }

        // Static assets resolve cleanly
        let css_res = router
            .clone()
            .oneshot(
                Request::get("/ui/shell.css")
                    .header("host", "forms.example.test")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(css_res.status(), StatusCode::OK);
        assert_eq!(css_res.headers()[header::CONTENT_TYPE], CSS);

        let js_res = router
            .clone()
            .oneshot(
                Request::get("/ui/core/app.js")
                    .header("host", "forms.example.test")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(js_res.status(), StatusCode::OK);
        assert_eq!(js_res.headers()[header::CONTENT_TYPE], JS);

        for img_path in [
            "/ui/assets/logo.png",
            "/ui/assets/favicon.png",
            "/favicon.ico",
        ] {
            let img_res = router
                .clone()
                .oneshot(
                    Request::get(img_path)
                        .header("host", "forms.example.test")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                img_res.status(),
                StatusCode::OK,
                "expected 200 for {img_path}"
            );
            assert_eq!(img_res.headers()[header::CONTENT_TYPE], PNG);
        }

        // Missing assets return 404 JSON WITH strict security headers (P10 #22); missing API returns 404
        for missing in ["/ui/does-not-exist.js", "/api/does-not-exist"] {
            let res = router
                .clone()
                .oneshot(
                    Request::get(missing)
                        .header("host", "forms.example.test")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                res.status(),
                StatusCode::NOT_FOUND,
                "expected 404 for {missing}"
            );
            if missing.starts_with("/ui/") {
                assert_eq!(res.headers()[header::CONTENT_SECURITY_POLICY], STRICT_CSP);
                assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
                assert_eq!(res.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
            }
        }

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn shipped_fonts_are_served_from_this_origin_and_cached() {
        let dir =
            std::env::temp_dir().join(format!("formalys-ui-{:016x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let router = test_app(&dir);
        let get_asset = |path: String| {
            let router = router.clone();
            async move {
                let request = Request::get(format!("/ui/{path}"))
                    .header("host", "forms.example.test")
                    .body(Body::empty())
                    .unwrap();
                router.oneshot(request).await.unwrap()
            }
        };

        let css = std::str::from_utf8(include_bytes!("../../../web/shell.css")).unwrap();
        let mut total = 0;
        for name in [
            "inter-4.1-latin",
            "IBMPlexSansThai-1.1.0-Regular",
            "IBMPlexSansThai-1.1.0-Medium",
            "IBMPlexSansThai-1.1.0-SemiBold",
            "IBMPlexSansThai-1.1.0-Bold",
        ] {
            let path = format!("assets/fonts/{name}.woff2");
            assert!(css.contains(&path), "shell.css must load {path}");
            let res = get_asset(path.clone()).await;
            assert_eq!(res.status(), StatusCode::OK, "{path}");
            assert_eq!(res.headers()[header::CONTENT_TYPE], "font/woff2");
            assert_eq!(
                res.headers()[header::CACHE_CONTROL],
                "public, max-age=31536000, immutable"
            );
            assert_eq!(res.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
            assert_eq!(res.headers()[header::CONTENT_SECURITY_POLICY], STRICT_CSP);
            let body = axum::body::to_bytes(res.into_body(), 400_000)
                .await
                .unwrap();
            assert_eq!(&body[..4], b"wOF2", "{path}");
            total += body.len();
        }
        assert!(total <= 400 * 1024, "fonts take {total} bytes");

        for path in [
            "assets/fonts/OFL-Inter.txt",
            "assets/fonts/OFL-IBM-Plex.txt",
        ] {
            let res = get_asset(path.into()).await;
            assert_eq!(res.status(), StatusCode::OK, "{path}");
            assert_eq!(
                res.headers()[header::CONTENT_TYPE],
                "text/plain; charset=utf-8"
            );
            let body = axum::body::to_bytes(res.into_body(), 16_384).await.unwrap();
            assert!(String::from_utf8_lossy(&body).contains("SIL Open Font License"));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shell_and_assets_have_no_inline_code_or_external_cdns_and_all_imports_exist() {
        // Strict CSP checks on shell HTML
        assert!(
            !SHELL_HTML.contains("<style"),
            "inline <style> is forbidden"
        );
        assert!(
            !SHELL_HTML.contains("style="),
            "inline style attribute is forbidden"
        );
        assert!(
            !SHELL_HTML.contains("http://"),
            "external HTTP reference is forbidden"
        );
        assert!(
            !SHELL_HTML.contains("https://"),
            "external HTTPS CDN reference is forbidden"
        );
        assert!(
            SHELL_HTML.contains(r#"<script type="module" src="/ui/core/app.js"></script>"#),
            "shell must load native ES module entrypoint"
        );

        let asset_paths: HashSet<&str> = ASSETS.iter().map(|a| a.path).collect();
        for asset in ASSETS {
            if asset.content_type == JS {
                let text = std::str::from_utf8(asset.body).expect("JS asset must be UTF-8");
                assert!(
                    !text.contains("innerHTML"),
                    "{} must not use innerHTML",
                    asset.path
                );
                // Verify every relative static import resolves to an embedded asset
                let base_dir = asset.path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
                for line in text.lines() {
                    let trimmed = line.trim();
                    if let Some(idx) = trimmed.find(" from '") {
                        let rest = &trimmed[idx + 7..];
                        if let Some(end) = rest.find('\'') {
                            let spec = &rest[..end];
                            if spec.starts_with('.') {
                                let resolved = resolve_relative(base_dir, spec);
                                assert!(
                                    asset_paths.contains(resolved.as_str()),
                                    "import '{spec}' in {} resolved to '{resolved}' which is not embedded in ASSETS",
                                    asset.path
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_web_file_is_embedded() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web");
        let listed: HashSet<&str> = ASSETS.iter().map(|a| a.path).collect();
        let mut dirs = vec![root.clone()];
        let mut missing = Vec::new();
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                let name = path
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                if name != "shell.html" && !listed.contains(name.as_str()) {
                    missing.push(name);
                }
            }
        }
        assert!(missing.is_empty(), "not listed in ASSETS: {missing:?}");
    }

    fn resolve_relative(base_dir: &str, spec: &str) -> String {
        let mut parts: Vec<&str> = if base_dir.is_empty() {
            Vec::new()
        } else {
            base_dir.split('/').collect()
        };
        for seg in spec.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                other => parts.push(other),
            }
        }
        parts.join("/")
    }
}
