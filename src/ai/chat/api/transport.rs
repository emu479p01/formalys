//! One streamed HTTP exchange. ureq runs on a helper thread. The caller waits in short
//! slices, and a transport gate checks the halt flag before every write and every read
//! slice, so no request is sent after a stop and the socket closes within about half a second.
use super::{Dialect, Flow, Request, sse};
use crate::ai::chat::connector::{Cancel, Failure, Reply};
use serde_json::Value;
use std::{
    fmt,
    io::{self, ErrorKind, Read},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};
use ureq::{
    Agent, Error as UreqError,
    config::Config,
    unversioned::{
        resolver::DefaultResolver,
        transport::{
            Buffers, ConnectionDetails, Connector, DefaultConnector, NextTimeout, Transport,
            time::Duration as Budget,
        },
    },
};

/// Bytes of a whole response, before the stream is cut off.
const MAX_BODY: usize = 4 * 1024 * 1024;
/// How often the caller looks at the channel, the cancel flag and the deadline.
const POLL: Duration = Duration::from_millis(50);
/// Longest wait inside one socket read or write, so a halt is seen in time.
const SLICE: Duration = Duration::from_millis(500);
/// Resolve and connect each have this limit. They cannot be sliced, so the gate checks after them.
const CONNECT_LIMIT: Duration = Duration::from_secs(10);
/// How long the caller waits for the helper thread to close the socket after a stop.
const STOP_WAIT: Duration = Duration::from_millis(1500);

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
    let sent = request.body.len();
    let halt = Cancel::default();
    let (tx, rx) = mpsc::sync_channel(16);
    let worker_halt = halt.clone();
    let stop = cancel.clone();
    std::thread::Builder::new()
        .name("ai-api".into())
        .spawn(move || {
            if let Err(failure) = stream(request, left, &worker_halt, &stop, &tx) {
                let _ = tx.send(Item::Failed(failure));
            }
        })
        .map_err(|_| Failure::Unavailable)?;
    let result = drive(&rx, deadline, cancel, dialect, on_text, sent);
    halt.cancel();
    wait_for_exit(&rx);
    result
}

fn drive(
    rx: &Receiver<Item>,
    deadline: Instant,
    cancel: &Cancel,
    dialect: &mut dyn Dialect,
    on_text: &mut dyn FnMut(&str),
    sent: usize,
) -> Result<Reply, Failure> {
    loop {
        if cancel.cancelled() {
            return Err(Failure::Cancelled);
        }
        remaining(deadline)?;
        match rx.recv_timeout(POLL) {
            Ok(Item::Event(data)) => {
                if let Flow::Done = dialect.event(&data, on_text)? {
                    return dialect.finish(sent);
                }
            }
            Ok(Item::Done) | Ok(Item::End) => return dialect.finish(sent),
            Ok(Item::Failed(failure)) => return Err(failure),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(Failure::Unavailable),
        }
    }
}

/// Drains the channel until the helper thread has dropped its end, or the bound passes.
fn wait_for_exit(rx: &Receiver<Item>) {
    let until = Instant::now() + STOP_WAIT;
    while Instant::now() < until {
        if rx.recv_timeout(until - Instant::now()).is_err() {
            return;
        }
    }
}

fn stream(
    request: Request,
    left: Duration,
    halt: &Cancel,
    // The run's own flag, which a check can set before the caller has looked at it.
    stop: &Cancel,
    tx: &mpsc::SyncSender<Item>,
) -> Result<(), Failure> {
    let config = Config::builder()
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_global(Some(left))
        .timeout_resolve(Some(CONNECT_LIMIT))
        .timeout_connect(Some(CONNECT_LIMIT))
        .build();
    let gate = Gate {
        inner: DefaultConnector::default(),
        halt: halt.clone(),
        stop: stop.clone(),
        deadline: Instant::now() + left,
    };
    let agent: Agent = Agent::with_parts(config, gate, DefaultResolver::default());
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
        if halt.cancelled() {
            return Err(Failure::Cancelled);
        }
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

/// Sits above the default connector. It refuses to connect or write once halted.
struct Gate {
    inner: DefaultConnector,
    halt: Cancel,
    stop: Cancel,
    deadline: Instant,
}

impl fmt::Debug for Gate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Gate")
    }
}

impl Connector for Gate {
    type Out = Box<dyn Transport>;

    fn connect(
        &self,
        details: &ConnectionDetails,
        chained: Option<()>,
    ) -> Result<Option<Self::Out>, UreqError> {
        check(&self.halt, self.deadline)?;
        let transport = self.inner.connect(details, chained)?;
        check(&self.halt, self.deadline)?;
        Ok(transport.map(|inner| {
            Box::new(Slices {
                inner,
                halt: self.halt.clone(),
                stop: self.stop.clone(),
                deadline: self.deadline,
            }) as Box<dyn Transport>
        }))
    }
}

/// Wraps a connected transport (TLS included). It passes every call on unchanged, except
/// that reads wait in slices and writes are refused once halted.
struct Slices {
    inner: Box<dyn Transport>,
    halt: Cancel,
    stop: Cancel,
    deadline: Instant,
}

impl fmt::Debug for Slices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Slices")
    }
}

impl Transport for Slices {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.inner.buffers()
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), UreqError> {
        // The last look before bytes of the request leave.
        check(&self.stop, self.deadline)?;
        check(&self.halt, self.deadline)?;
        self.inner.transmit_output(amount, timeout)
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, UreqError> {
        let started = Instant::now();
        loop {
            check(&self.halt, self.deadline)?;
            let left = if timeout.after.is_not_happening() {
                SLICE
            } else {
                std_left(&timeout, started.elapsed()).ok_or(UreqError::Timeout(timeout.reason))?
            };
            let slice = NextTimeout {
                after: Budget::Exact(left.min(SLICE)),
                ..timeout
            };
            match self.inner.await_input(slice) {
                Err(UreqError::Timeout(_)) => continue,
                Err(UreqError::Io(error)) if is_timeout(&error) => continue,
                other => return other,
            }
        }
    }

    fn is_open(&mut self) -> bool {
        self.inner.is_open()
    }

    fn is_tls(&self) -> bool {
        self.inner.is_tls()
    }
}

fn std_left(timeout: &NextTimeout, spent: Duration) -> Option<Duration> {
    let total: Duration = *timeout.after;
    total.checked_sub(spent).filter(|left| !left.is_zero())
}

fn check(halt: &Cancel, deadline: Instant) -> Result<(), UreqError> {
    if halt.cancelled() {
        return Err(UreqError::Io(io::Error::other("stopped")));
    }
    if Instant::now() >= deadline {
        return Err(UreqError::Timeout(ureq::Timeout::Global));
    }
    Ok(())
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)
}

fn remaining(deadline: Instant) -> Result<Duration, Failure> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or(Failure::TimedOut)
}

fn transport_failure(error: UreqError) -> Failure {
    match error {
        UreqError::Timeout(_) => Failure::TimedOut,
        UreqError::Io(error) if error.kind() == ErrorKind::TimedOut => Failure::TimedOut,
        _ => Failure::Unavailable,
    }
}

fn read_failure(error: io::Error) -> Failure {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancelled_run_writes_no_request() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let got = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let until = Instant::now() + Duration::from_secs(2);
            let mut bytes = Vec::new();
            while Instant::now() < until {
                if let Ok((mut socket, _)) = listener.accept() {
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_millis(500)))
                        .unwrap();
                    let mut chunk = [0u8; 256];
                    if let Ok(read) = socket.read(&mut chunk) {
                        bytes.extend_from_slice(&chunk[..read]);
                    }
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            bytes
        });
        let cancel = Cancel::default();
        cancel.cancel();
        let request = Request {
            url,
            headers: Vec::new(),
            body: b"records".to_vec(),
        };
        let (tx, _rx) = mpsc::sync_channel(16);
        let result = stream(
            request,
            Duration::from_secs(2),
            &Cancel::default(),
            &cancel,
            &tx,
        );
        assert!(result.is_err());
        assert_eq!(got.join().unwrap(), b"");
    }
}
