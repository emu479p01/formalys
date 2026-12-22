//! Fonts: bundled, installed from a stand-in for Google, and their rights.
mod output_support;

use axum::http::StatusCode;
use formalys::output::fonts::{FetchError, FontSource, testing::set_source};
use formalys_report::{Family, bundled_face};
use output_support::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const SETTINGS: &str = "/api/system/fonts/settings";
const CATALOG: &str = "/api/system/fonts/catalog";
const KEY: &str = "example-secret-1234";

/// Answers as Google would, from a fixed table, and records what was asked.
#[derive(Default)]
struct Fake {
    asked: Mutex<Vec<String>>,
}

fn sample() -> Vec<u8> {
    bundled_face(Family::NotoSansThai, false).unwrap().to_vec()
}

impl FontSource for Fake {
    fn get(&self, url: &str, _: u64) -> Result<Vec<u8>, FetchError> {
        self.asked.lock().unwrap().push(url.to_string());
        let item = |family: &str, file: &str| {
            json!({"family":family,"version":"v1","subsets":["latin"],"variants":["regular"],
                "files":{"regular":file}})
        };
        if url.starts_with("https://www.googleapis.com/") {
            return Ok(json!({"items":[
                item("Sample", "http://fonts.gstatic.com/s/sample.ttf"),
                item("Broken", "https://fonts.gstatic.com/s/broken.ttf"),
                item("Elsewhere", "https://example.test/font.ttf")
            ]})
            .to_string()
            .into_bytes());
        }
        match url {
            "https://fonts.gstatic.com/s/sample.ttf" => Ok(sample()),
            "https://fonts.gstatic.com/s/broken.ttf" => Ok(b"OTTO but not a font".to_vec()),
            _ => Err(FetchError(Some(404))),
        }
    }
}

async fn put_key(h: &Harness, key: &str) -> Reply {
    h.request(
        "PUT",
        SETTINGS,
        Some(owner()),
        None,
        Some(json!({"apiKey":key})),
    )
    .await
}

async fn install(h: &Harness, family: &str) -> Reply {
    let path = format!("/api/system/fonts/{family}/install");
    h.request("POST", &path, Some(owner()), None, Some(json!({})))
        .await
}

#[tokio::test]
async fn the_key_is_masked_kept_out_of_the_database_and_needed_for_the_network() {
    let h = erp().await;
    let fake = Arc::new(Fake::default());
    set_source(&h.dir, fake.clone());
    let reply = h.get(CATALOG, owner()).await;
    assert_eq!(reply.status, StatusCode::CONFLICT, "{}", reply.text());
    assert_eq!(install(&h, "Sample").await.status, StatusCode::CONFLICT);
    assert!(fake.asked.lock().unwrap().is_empty());

    assert_eq!(
        put_key(&h, "bad key&x=1").await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        put_key(&h, KEY).await.json(),
        json!({"ok":true,"configured":true})
    );
    let settings = h.get(SETTINGS, owner()).await;
    assert_eq!(
        settings.json(),
        json!({"configured":true,"maskedKey":"••••1234"})
    );
    assert!(!settings.text().contains("example-secret"));
    for name in ["web.db", "web.db-wal"] {
        let bytes = std::fs::read(h.dir.join(name)).unwrap_or_default();
        assert!(
            !bytes.windows(KEY.len()).any(|w| w == KEY.as_bytes()),
            "{name}"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(h.dir.join("google-fonts.key"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0);
    }
    let catalog = h.get(CATALOG, owner()).await;
    assert_eq!(catalog.json()["fonts"][0]["family"], json!("Sample"));
    assert!(!catalog.text().contains("gstatic"));
    assert_eq!(
        put_key(&h, "").await.json(),
        json!({"ok":true,"configured":false})
    );
    assert_eq!(h.get(CATALOG, owner()).await.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn an_installed_font_is_checked_listed_served_printed_and_removed() {
    let h = erp().await;
    set_source(&h.dir, Arc::new(Fake::default()));
    put_key(&h, KEY).await;
    for (family, status) in [
        ("Broken", StatusCode::BAD_GATEWAY),
        ("Elsewhere", StatusCode::BAD_GATEWAY),
        ("Missing", StatusCode::NOT_FOUND),
        ("Roboto", StatusCode::CONFLICT),
        ("..%2F..%2Fx", StatusCode::NOT_FOUND),
    ] {
        assert_eq!(install(&h, family).await.status, status, "{family}");
    }
    assert_eq!(h.count("SELECT count(*) FROM FW_Font"), 0);
    let reply = install(&h, "Sample").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());

    h.grant(None, false);
    let listed = h.get("/api/fonts", member()).await.json();
    assert_eq!(listed["defaultFont"], json!("Roboto"));
    let names: Vec<&Value> = listed["fonts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| &f["family"])
        .collect();
    assert_eq!(
        names,
        [&json!("Roboto"), &json!("Noto Sans Thai"), &json!("Sample")]
    );
    for (path, size) in [
        ("/api/fonts/Sample/regular", sample().len()),
        ("/api/fonts/Sample/700italic", sample().len()),
        ("/api/fonts/Noto%20Sans%20Thai/regular", sample().len()),
    ] {
        let reply = h.get(path, member()).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert_eq!(reply.header("content-type"), Some("font/ttf"));
        assert_eq!(
            reply.header("cache-control"),
            Some("private, max-age=86400")
        );
        assert_eq!(reply.bytes.len(), size, "{path}");
    }
    assert_eq!(
        h.get("/api/fonts/Nothing/regular", member()).await.status,
        StatusCode::NOT_FOUND
    );

    h.artifact(base(
        "report",
        "ERP_FontReport",
        json!({"dataSource":"ERP_CustTable","defaultFont":"Sample","bands":[{"kind":"detail","height":20,
            "elements":[{"id":"n","type":"field","x":0,"y":0,"width":200,"height":16,"field":"accountNum"},
                {"id":"t","type":"text","x":200,"y":0,"width":200,"height":16,"text":"สวัสดี"}]}]}),
    ))
    .await;
    seed(&h).await;
    let pdf = h.get("/api/report/ERP_FontReport/pdf", owner()).await;
    assert_eq!(pdf.status, StatusCode::OK, "{}", pdf.text());
    let document = lopdf::Document::load_mem(&pdf.bytes).unwrap();
    let embedded = document.objects.values().any(|object| {
        object
            .as_dict()
            .ok()
            .and_then(|dict| dict.get(b"BaseFont").ok()?.as_name().ok())
            .is_some_and(|name| String::from_utf8_lossy(name).contains("NotoSansThai"))
    });
    assert!(embedded);

    let remove = "/api/system/fonts/Sample";
    let reply = h.request("DELETE", remove, Some(owner()), None, None).await;
    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert!(reply.text().contains("ERP_FontReport"), "{}", reply.text());
    h.sql("DELETE FROM FW_Font WHERE 0");
    let reply = h
        .request(
            "DELETE",
            "/api/system/fonts/Unused",
            Some(owner()),
            None,
            None,
        )
        .await;
    assert_eq!(reply.json(), json!({"ok":true}), "{}", reply.text());
}

#[tokio::test]
async fn removing_a_font_deletes_its_file() {
    let h = erp().await;
    set_source(&h.dir, Arc::new(Fake::default()));
    put_key(&h, KEY).await;
    assert_eq!(install(&h, "Sample").await.status, StatusCode::OK);
    let files = || std::fs::read_dir(h.dir.join("fonts")).unwrap().count();
    assert_eq!(files(), 1);
    let reply = h
        .request(
            "DELETE",
            "/api/system/fonts/Sample",
            Some(owner()),
            None,
            None,
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(files(), 0);
    assert_eq!(
        h.get("/api/fonts/Sample/regular", owner()).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn font_routes_refuse_the_wrong_caller() {
    let h = erp().await;
    set_source(&h.dir, Arc::new(Fake::default()));
    for (method, path) in [
        ("GET", SETTINGS),
        ("PUT", SETTINGS),
        ("GET", CATALOG),
        ("POST", "/api/system/fonts/Sample/install"),
        ("DELETE", "/api/system/fonts/Sample"),
    ] {
        let body = matches!(method, "PUT" | "POST").then(|| json!({"apiKey":KEY}));
        let reply = h
            .request(method, path, Some(member()), None, body.clone())
            .await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{method} {path}");
        let reply = h.request(method, path, None, None, body).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{method} {path}");
    }
    for path in ["/api/fonts", "/api/fonts/Noto%20Sans%20Thai/regular"] {
        let reply = h.request("GET", path, None, None, None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{path}");
        h.sql("UPDATE FW_Account SET enabled=0 WHERE id=2");
        assert_eq!(
            h.get(path, member()).await.status,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
        h.sql("UPDATE FW_Account SET enabled=1 WHERE id=2");
    }
    assert!(!h.dir.join("google-fonts.key").exists());
}
