//! The small HTTP/1.1 subset of the run listener: one request per connection, bounded sizes.
use std::io::{BufRead, Read, Write};

pub(crate) const HEAD_LIMIT: usize = 16 * 1024;
pub(crate) const BODY_LIMIT: usize = 256 * 1024;

pub(crate) struct Head {
    pub method: String,
    pub target: String,
    headers: Vec<(String, String)>,
}

impl Head {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// The HTTP status to answer with when a request cannot be read.
pub(crate) type Refusal = u16;

/// Reads the request line and headers. Stops at the blank line; never reads a body.
pub(crate) fn read_head(reader: &mut impl BufRead) -> Result<Head, Refusal> {
    let mut total = 0;
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).map_err(|_| 408u16)?;
        total += read;
        if read == 0 || total > HEAD_LIMIT {
            return Err(400);
        }
        let line = line.trim_end_matches(['\r', '\n']).to_string();
        if line.is_empty() {
            break;
        }
        lines.push(line);
    }
    if lines.is_empty() {
        return Err(400);
    }
    let mut parts = lines
        .remove(0)
        .split(' ')
        .map(str::to_string)
        .collect::<Vec<_>>();
    if parts.len() != 3 || !parts[2].starts_with("HTTP/1.") {
        return Err(400);
    }
    let target = parts.remove(1);
    let method = parts.remove(0);
    let headers = lines
        .into_iter()
        .map(|line| {
            let (name, value) = line.split_once(':').ok_or(400u16)?;
            Ok((name.trim().to_string(), value.trim().to_string()))
        })
        .collect::<Result<Vec<_>, Refusal>>()?;
    Ok(Head {
        method,
        target,
        headers,
    })
}

/// Reads the body that `Content-Length` announces, up to `BODY_LIMIT`.
pub(crate) fn read_body(reader: &mut impl Read, head: &Head) -> Result<Vec<u8>, Refusal> {
    let length = match head.header("content-length") {
        Some(text) => text.parse::<usize>().map_err(|_| 400u16)?,
        None => 0,
    };
    if length > BODY_LIMIT {
        return Err(413);
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).map_err(|_| 400u16)?;
    Ok(body)
}

pub(crate) fn respond(
    writer: &mut impl Write,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reason(status),
        body.len()
    );
    writer.write_all(head.as_bytes())?;
    writer.write_all(body)?;
    writer.flush()
}

pub(crate) fn respond_json(
    writer: &mut impl Write,
    status: u16,
    value: &serde_json::Value,
) -> std::io::Result<()> {
    respond(
        writer,
        status,
        "application/json",
        value.to_string().as_bytes(),
    )
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        407 => "Proxy Authentication Required",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;

    #[test]
    fn reads_head_and_body() {
        let raw = "POST /mcp HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\n\r\n{}";
        let mut reader = BufReader::new(raw.as_bytes());
        let head = read_head(&mut reader).unwrap();
        assert_eq!(
            (head.method.as_str(), head.target.as_str()),
            ("POST", "/mcp")
        );
        assert_eq!(head.header("content-length"), Some("2"));
        assert_eq!(read_body(&mut reader, &head).unwrap(), b"{}");
    }

    #[test]
    fn refuses_oversized_bodies_and_bad_lines() {
        let raw = format!(
            "POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            BODY_LIMIT + 1
        );
        let mut reader = BufReader::new(raw.as_bytes());
        let head = read_head(&mut reader).unwrap();
        assert_eq!(read_body(&mut reader, &head), Err(413));
        let mut reader = BufReader::new("garbage\r\n\r\n".as_bytes());
        assert_eq!(read_head(&mut reader).err(), Some(400));
    }
}
