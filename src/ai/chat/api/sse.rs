//! Server-sent events: split chunks, CRLF, comments, and bounded lines.
/// One line may not be longer than this, without a line break.
const MAX_LINE: usize = 1024 * 1024;

#[derive(Default)]
pub(super) struct Parser {
    pending: Vec<u8>,
    data: Vec<String>,
}

impl Parser {
    /// Returns the data of every event that ended in `bytes`. `None` means too long a line.
    pub(super) fn push(&mut self, bytes: &[u8]) -> Option<Vec<String>> {
        self.pending.extend_from_slice(bytes);
        let mut events = Vec::new();
        while let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line[..end]);
            if let Some(data) = self.line(line.strip_suffix('\r').unwrap_or(&line)) {
                events.push(data);
            }
        }
        (self.pending.len() <= MAX_LINE).then_some(events)
    }

    /// An event without a blank line at the end of the stream is dropped, as the standard says.
    pub(super) fn finish(&mut self) {
        self.pending.clear();
        self.data.clear();
    }

    fn line(&mut self, line: &str) -> Option<String> {
        if line.is_empty() {
            return (!self.data.is_empty()).then(|| std::mem::take(&mut self.data).join("\n"));
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        if field == "data" {
            self.data
                .push(value.strip_prefix(' ').unwrap_or(value).to_owned());
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(parts: &[&[u8]]) -> Vec<String> {
        let mut parser = Parser::default();
        parts
            .iter()
            .flat_map(|part| parser.push(part).unwrap())
            .collect()
    }

    #[test]
    fn joins_split_chunks_and_crlf() {
        let events = all(&[b"event: a\r\ndat", b"a: {\"x\":1}\r\n\r", b"\n"]);
        assert_eq!(events, ["{\"x\":1}"]);
    }

    #[test]
    fn skips_comments_unknown_fields_and_empty_events() {
        let events = all(&[b": ping\nid: 4\nretry: 9\n\n\ndata: one\ndata: two\n\n"]);
        assert_eq!(events, ["one\ntwo"]);
    }

    #[test]
    fn drops_an_event_without_its_blank_line() {
        let mut parser = Parser::default();
        assert_eq!(parser.push(b"data: cut"), Some(Vec::new()));
        parser.finish();
        assert_eq!(parser.push(b"\n"), Some(Vec::new()));
    }

    #[test]
    fn refuses_a_line_that_never_ends() {
        let mut parser = Parser::default();
        let long = vec![b'a'; MAX_LINE + 1];
        assert!(parser.push(&long).is_none());
    }
}
