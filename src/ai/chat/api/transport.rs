//! One streamed HTTP exchange. The network runs on a helper thread, so a silent
//! provider cannot hold a cancel or the deadline.
use super::{Dialect, Flow, Request, sse};
use crate::ai::chat::connector::{Cancel, Failure, Reply};
use serde_json::Value;
use std::{
    io::{ErrorKind, Read},
    sync::mpsc::{self, RecvTimeoutError},
    time::{Duration, Instant},
};
use ureq::{Agent, config::Config};

/// Bytes of a whole response, before the stream is cut off.
const MAX_BODY: usize = 4 * 1024 * 1024;
const POLL: Duration = Duration::from_millis(50);

enum Item {
    Event(Value),
    Done,
    End,
    Failed(Failure),
}

pub(super) fn exchange(
    request: Request,
    deadline: Instant,
    cancel: &Cancel,
    dialect: &mut dyn Dialect,
    on_text: &mut dyn FnMut(&str),
) -> Result<Reply, Failure> {
    let left = remaining(deadline)?;
    let (tx, rx) = mpsc::sync_channel(16);
    std::thread::Builder::new()
        .name("ai-api".into())
        .spawn(move || {
            let outcome = stream(request, left, &tx);
            if let Err(failure) = outcome {
                let _ = tx.send(Item::Failed(failure));
            }
        })
        .map_err(|_| Failure::Unavailable)?;
    loop {
        if cancel.cancelled() {
            return Err(Failure::Cancelled);
        }
        remaining(deadline)?;
        match rx.recv_timeout(POLL) {
            Ok(Item::Event(data)) => {
                if let Flow::Done = dialect.event(&data, on_text)? {
                    return dialect.finish();
                }
            }
            Ok(Item::Done) | Ok(Item::End) => return dialect.finish(),
            Ok(Item::Failed(failure)) => return Err(failure),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(Failure::Other),
        }
    }
}

fn stream(request: Request, left: Duration, tx: &mpsc::SyncSender<Item>) -> Result<(), Failure> {
    let config = Config::builder()
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_global(Some(left))
        .build();
    let agent: Agent = Agent::new_with_config(config);
    let mut builder = agent.post(&request.url).content_type("application/json");
    builder = builder.header("accept", "text/event-stream");
    for (name, value) in &request.headers {
        builder = builder.header(*name, value.as_str());
    }
    let mut response = builder.send(&request.body[..]).map_err(transport_failure)?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(status_failure(status));
    }
    let mut reader = response.body_mut().as_reader();
    let mut parser = sse::Parser::default();
    let mut total = 0usize;
    let mut buffer = [0u8; 8192];
    loop {
        let read = reader.read(&mut buffer).map_err(read_failure)?;
        if read == 0 {
            break;
        }
        total += read;
        if total > MAX_BODY {
            return Err(Failure::Other);
        }
        let events = parser.push(&buffer[..read]).ok_or(Failure::Other)?;
        for data in events {
            let item = if data == "[DONE]" {
                Item::Done
            } else {
                Item::Event(serde_json::from_str(&data).map_err(|_| Failure::Other)?)
            };
            let last = matches!(item, Item::Done);
            if tx.send(item).is_err() || last {
                return Ok(());
            }
        }
    }
    parser.finish();
    let _ = tx.send(Item::End);
    Ok(())
}

fn remaining(deadline: Instant) -> Result<Duration, Failure> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or(Failure::TimedOut)
}

fn transport_failure(error: ureq::Error) -> Failure {
    match error {
        ureq::Error::Timeout(_) => Failure::TimedOut,
        _ => Failure::Unavailable,
    }
}

fn read_failure(error: std::io::Error) -> Failure {
    match error.kind() {
        ErrorKind::TimedOut | ErrorKind::WouldBlock => Failure::TimedOut,
        _ => Failure::Unavailable,
    }
}

pub(super) fn status_failure(status: u16) -> Failure {
    match status {
        401 | 403 => Failure::Auth,
        429 => Failure::RateLimited,
        500..=599 => Failure::Unavailable,
        _ => Failure::Other,
    }
}
