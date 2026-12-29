//! The parsing behind the scripts' `URL` and `URLSearchParams`. Text in, text
//! out, all in memory: nothing is resolved or requested.

use serde_json::json;
use url::{Url, form_urlencoded, quirks};

/// The parts of a URL as JSON, or an empty string for text that is none.
pub(crate) fn parts(input: &str, base: Option<&str>) -> String {
    let base = match base.map(Url::parse).transpose() {
        Ok(base) => base,
        Err(_) => return String::new(),
    };
    let Ok(url) = Url::options().base_url(base.as_ref()).parse(input) else {
        return String::new();
    };
    json!({
        "href": quirks::href(&url),
        "origin": quirks::origin(&url),
        "protocol": quirks::protocol(&url),
        "username": quirks::username(&url),
        "password": quirks::password(&url),
        "host": quirks::host(&url),
        "hostname": quirks::hostname(&url),
        "port": quirks::port(&url),
        "pathname": quirks::pathname(&url),
        "search": quirks::search(&url),
        "hash": quirks::hash(&url),
    })
    .to_string()
}

/// The pairs of a query string and the same pairs written out again, as JSON.
pub(crate) fn query(input: &str) -> String {
    let input = input.strip_prefix('?').unwrap_or(input);
    let pairs: Vec<(String, String)> = form_urlencoded::parse(input.as_bytes())
        .into_owned()
        .collect();
    let text = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(&pairs)
        .finish();
    json!({ "pairs": pairs, "text": text }).to_string()
}
