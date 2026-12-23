//! The small HTTP/1.1 subset of the run listener: one request per connection. Every byte is counted
//! before it is kept, and every read ends at one absolute deadline or when the gate closes.
use std::{
    io::{BufRead, ErrorKind, Write},
    time::{Duration, Instant},
};

pub(crate) const HEAD_LIMIT: usize = 16 * 1024;
pub(crate) const BODY_LIMIT: usize = 256 * 1024;
/// How long one blocking read waits before the deadline and the gate are looked at again.
pub(crate) const POLL: Duration = Duration::from_millis(200);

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

/// What a read must respect: one absolute deadline, and the gate's closed state.
pub(crate) struct Bounds<'a> {
    pub until: Instant,
    pub stop: &'a dyn Fn() -> bool,
}

impl Bounds<'_> {
    fn exceeded(&self) -> bool {
        Instant::now() >= self.until || (self.stop)()
    }
}

/// Reads the request line and headers. Stops at the blank line; never reads a body.
pub(crate) fn read_head(reader: &mut impl BufRead, bounds: &Bounds) -> Result<Head, Refusal> {
    let mut total = 0;
    let mut lines = Vec::new();
    loop {
        let raw = read_line(reader, HEAD_LIMIT - total, bounds)?;
        total += raw.len();
        let line = String::from_utf8(raw).map_err(|_| 400u16)?;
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

/// One line, including its line feed. Fails before a byte beyond `limit` is kept.
fn read_line(reader: &mut impl BufRead, limit: usize, bounds: &Bounds) -> Result<Vec<u8>, Refusal> {
    let mut line = Vec::new();
    loop {
        if bounds.exceeded() {
            return Err(408);
        }
        let available = match reader.fill_buf() {
            Ok(bytes) => bytes,
            Err(error) if is_retry(&error) => continue,
            Err(_) => return Err(400),
        };
        if available.is_empty() {
            return Err(400);
        }
        let (used, done) = match available.iter().position(|byte| *byte == b'\n') {
            Some(index) => (index + 1, true),
            None => (available.len(), false),
        };
        if line.len() + used > limit {
            return Err(400);
        }
        line.extend_from_slice(&available[..used]);
        reader.consume(used);
        if done {
            return Ok(line);
        }
    }
}

/// Reads the body that `Content-Length` announces, up to `BODY_LIMIT`.
pub(crate) fn read_body(
    reader: &mut impl BufRead,
    head: &Head,
    bounds: &Bounds,
) -> Result<Vec<u8>, Refusal> {
    let length = match head.header("content-length") {
        Some(text) => text.parse::<usize>().map_err(|_| 400u16)?,
        None => 0,
    };
    if length > BODY_LIMIT {
        return Err(413);
    }
    let mut body = Vec::with_capacity(length);
    while body.len() < length {
        if bounds.exceeded() {
            return Err(408);
        }
        let available = match reader.fill_buf() {
            Ok(bytes) => bytes,
            Err(error) if is_retry(&error) => continue,
            Err(_) => return Err(400),
        };
        if available.is_empty() {
            return Err(400);
        }
        let used = available.len().min(length - body.len());
        body.extend_from_slice(&available[..used]);
        reader.consume(used);
    }
    Ok(body)
}

fn is_retry(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
    )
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
        504 => "Gateway Timeout",
        _ => "Error",
    }
}

/// Reads with the poll interval as the socket timeout, so a stopped gate is noticed.
pub(crate) fn poll_reads(stream: &std::net::TcpStream) {
    let _ = stream.set_read_timeout(Some(POLL));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;

    fn bounds(stop: &dyn Fn() -> bool) -> Bounds<'_> {
        Bounds {
            until: Instant::now() + Duration::from_secs(5),
            stop,
        }
    }

    #[test]
    fn reads_head_and_body() {
        let raw = "POST /mcp HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\n\r\n{}";
        let mut reader = BufReader::new(raw.as_bytes());
        let head = read_head(&mut reader, &bounds(&|| false)).unwrap();
        assert_eq!(
            (head.method.as_str(), head.target.as_str()),
            ("POST", "/mcp")
        );
        assert_eq!(head.header("content-length"), Some("2"));
        assert_eq!(
            read_body(&mut reader, &head, &bounds(&|| false)).unwrap(),
            b"{}"
        );
    }

    #[test]
    fn refuses_oversized_bodies_and_bad_lines() {
        let raw = format!(
            "POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            BODY_LIMIT + 1
        );
        let mut reader = BufReader::new(raw.as_bytes());
        let head = read_head(&mut reader, &bounds(&|| false)).unwrap();
        assert_eq!(read_body(&mut reader, &head, &bounds(&|| false)), Err(413));
        let mut reader = BufReader::new("garbage\r\n\r\n".as_bytes());
        assert_eq!(read_head(&mut reader, &bounds(&|| false)).err(), Some(400));
    }

    #[test]
    fn a_line_longer_than_the_head_limit_is_refused_before_it_is_kept() {
        let long = format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(HEAD_LIMIT));
        let mut reader = BufReader::new(long.as_bytes());
        assert_eq!(read_head(&mut reader, &bounds(&|| false)).err(), Some(400));
    }

    #[test]
    fn a_closed_gate_ends_the_read() {
        let raw = "POST /mcp HTTP/1.1\r\n";
        let mut reader = BufReader::new(raw.as_bytes());
        let closed = || true;
        assert_eq!(read_head(&mut reader, &bounds(&closed)).err(), Some(408));
    }
}
