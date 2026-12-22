use axum::http::{HeaderMap, Method, Uri, header};

pub fn single(h: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = h.get_all(name).iter();
    let first = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(first)
}

/// Cookie-authenticated browser routes require an exact origin on every
/// mutation. Never infer the public hostname from forwarded headers.
pub fn check_browser_origin(
    origin: &str,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<(), &'static str> {
    let host = origin.strip_prefix("https://").ok_or("unexpected host")?;
    let authority = uri.authority().map(|a| a.as_str());
    let supplied = single(headers, header::HOST);
    if (headers.contains_key(header::HOST) && supplied != Some(host))
        || authority.or(supplied) != Some(host)
    {
        return Err("unexpected host");
    }
    if (!method.is_safe() || headers.contains_key(header::ORIGIN))
        && single(headers, header::ORIGIN) != Some(origin)
    {
        return Err("unexpected origin");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mutations_require_one_matching_origin() {
        let origin = "https://forms.example.test";
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "forms.example.test".parse().unwrap());
        let uri = Uri::from_static("/api/me");
        assert!(check_browser_origin(origin, &Method::GET, &uri, &h).is_ok());
        for m in [Method::POST, Method::PATCH, Method::DELETE, Method::PUT] {
            assert!(check_browser_origin(origin, &m, &uri, &h).is_err());
            h.insert(header::ORIGIN, origin.parse().unwrap());
            assert!(check_browser_origin(origin, &m, &uri, &h).is_ok());
            h.append(header::ORIGIN, origin.parse().unwrap());
            assert!(check_browser_origin(origin, &m, &uri, &h).is_err());
            h.remove(header::ORIGIN);
        }
        let other = Uri::from_static("https://other.example.test/api/me");
        assert!(check_browser_origin(origin, &Method::GET, &other, &h).is_err());
        h.append(header::HOST, "forms.example.test".parse().unwrap());
        assert!(check_browser_origin(origin, &Method::GET, &uri, &h).is_err());
    }
}
