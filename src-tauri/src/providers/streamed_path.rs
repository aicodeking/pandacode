//! A native edit's target path, read from its tool input while the model is still streaming it,
//! so the change tracker takes its baseline before the CLI applies the edit. The scanner walks
//! the input's top-level object incrementally (each `input_json_delta` fragment once, O(n) over
//! the whole input, bounded memory) and finds the path key wherever it sits among the top-level
//! keys: models usually stream `file_path` first, but not always. Strings, nested values and
//! scalars under other keys are skipped as values, so text inside an edit is never read as a key.

/// Longest path accepted (as raw, still-escaped JSON bytes and as decoded text).
const MAX_PATH: usize = 4096;
/// Longest key collected; longer keys are never the path key.
const MAX_KEY: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Start,
    ExpectKey,
    InKey,
    ExpectColon,
    ExpectValue,
    InTarget,
    SkipString,
    SkipNested,
    SkipScalar,
    AfterValue,
    /// Found the path, or the input cannot hold one (malformed, closed, or a non-string path).
    Done,
}

#[derive(Debug)]
pub(super) struct StreamedPath {
    key: &'static str,
    state: State,
    /// Raw (still-escaped) bytes of the key or path being read.
    buf: Vec<u8>,
    escape: bool,
    /// Inside `SkipNested`: bracket depth and whether a string is open.
    depth: usize,
    nested_string: bool,
    target: bool,
    found: Option<String>,
}

impl StreamedPath {
    /// A scanner for tools whose target is a known top-level key; None for any other tool.
    pub(super) fn for_tool(name: &str) -> Option<Self> {
        let key = match name {
            "Write" | "Edit" | "MultiEdit" => "file_path",
            "NotebookEdit" => "notebook_path",
            _ => return None,
        };
        Some(Self { key, state: State::Start, buf: Vec::new(), escape: false, depth: 0, nested_string: false, target: false, found: None })
    }

    /// The path, once its string value has fully streamed.
    pub(super) fn path(&self) -> Option<&str> {
        self.found.as_deref()
    }

    /// Feeds the next fragment of the streamed input.
    pub(super) fn feed(&mut self, fragment: &str) {
        for &byte in fragment.as_bytes() {
            if self.state == State::Done {
                return;
            }
            self.step(byte);
        }
    }

    fn step(&mut self, byte: u8) {
        let space = byte.is_ascii_whitespace();
        self.state = match self.state {
            State::Start if space => State::Start,
            State::Start if byte == b'{' => State::ExpectKey,
            State::ExpectKey if space || byte == b',' => State::ExpectKey,
            State::ExpectKey if byte == b'"' => {
                self.buf.clear();
                self.escape = false;
                State::InKey
            }
            State::InKey => match self.string_byte(byte, MAX_KEY) {
                Some(()) => State::InKey,
                None => {
                    self.target = decode(&self.buf).is_some_and(|key| key == self.key);
                    State::ExpectColon
                }
            },
            State::ExpectColon if space => State::ExpectColon,
            State::ExpectColon if byte == b':' => State::ExpectValue,
            State::ExpectValue if space => State::ExpectValue,
            State::ExpectValue if self.target => self.start_target(byte),
            State::ExpectValue => self.skip_value(byte),
            State::InTarget => match self.string_byte(byte, MAX_PATH + 1) {
                Some(()) if self.buf.len() > MAX_PATH => State::Done,
                Some(()) => State::InTarget,
                None => {
                    self.found = decode(&self.buf).filter(|path| !path.is_empty() && path.len() <= MAX_PATH);
                    State::Done
                }
            },
            State::SkipString => match self.skip_string_byte(byte) {
                true => State::SkipString,
                false => State::AfterValue,
            },
            State::SkipNested => self.nested(byte),
            State::SkipScalar if byte == b',' => State::ExpectKey,
            State::SkipScalar if space => State::AfterValue,
            State::SkipScalar if byte == b'}' => State::Done,
            State::SkipScalar => State::SkipScalar,
            State::AfterValue if space => State::AfterValue,
            State::AfterValue if byte == b',' => State::ExpectKey,
            _ => State::Done,
        };
    }

    fn start_target(&mut self, byte: u8) -> State {
        if byte != b'"' {
            return State::Done;
        }
        self.buf.clear();
        self.escape = false;
        State::InTarget
    }

    fn skip_value(&mut self, byte: u8) -> State {
        self.escape = false;
        match byte {
            b'"' => State::SkipString,
            b'{' | b'[' => {
                self.depth = 1;
                self.nested_string = false;
                State::SkipNested
            }
            b'}' | b',' | b']' | b':' => State::Done,
            _ => State::SkipScalar,
        }
    }

    /// One byte of a string being collected: Some while it continues, None at its closing quote.
    /// Bytes past `cap` are dropped (the caller judges the length).
    fn string_byte(&mut self, byte: u8, cap: usize) -> Option<()> {
        let closing = !self.escape && byte == b'"';
        if closing {
            return None;
        }
        self.escape = !self.escape && byte == b'\\';
        if self.buf.len() < cap {
            self.buf.push(byte);
        }
        Some(())
    }

    /// One byte of a skipped string: whether it continues.
    fn skip_string_byte(&mut self, byte: u8) -> bool {
        if self.escape {
            self.escape = false;
            return true;
        }
        match byte {
            b'\\' => {
                self.escape = true;
                true
            }
            b'"' => false,
            _ => true,
        }
    }

    fn nested(&mut self, byte: u8) -> State {
        if self.nested_string {
            self.nested_string = self.skip_string_byte(byte);
            return State::SkipNested;
        }
        match byte {
            b'"' => {
                self.nested_string = true;
                self.escape = false;
            }
            b'{' | b'[' => self.depth += 1,
            b'}' | b']' => {
                self.depth -= 1;
                if self.depth == 0 {
                    return State::AfterValue;
                }
            }
            _ => {}
        }
        State::SkipNested
    }
}

/// A JSON string body (raw, still escaped) as text; None when it is not valid JSON or UTF-8.
fn decode(raw: &[u8]) -> Option<String> {
    let body = std::str::from_utf8(raw).ok()?;
    serde_json::from_str(&format!("\"{body}\"")).ok()
}

/// The target of a native edit from its (possibly partial) input in one piece.
#[cfg(test)]
pub(super) fn streamed_write_path(name: &str, partial: &str) -> Option<String> {
    let mut scanner = StreamedPath::for_tool(name)?;
    scanner.feed(partial);
    scanner.found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunked(name: &str, input: &str, size: usize) -> Option<String> {
        let mut scanner = StreamedPath::for_tool(name)?;
        let chars: Vec<char> = input.chars().collect();
        for piece in chars.chunks(size) {
            scanner.feed(&piece.iter().collect::<String>());
        }
        scanner.found
    }

    #[test]
    fn a_path_after_other_keys_is_found_once_its_value_completes() {
        let input = r#"{"content":"line \"file_path\": \"/decoy\"\n{[","replace_all":false,"edits":[{"file_path":"/nested"}],"file_path":"/x"}"#;
        for size in [1, 2, 3, 7, 16, input.len()] {
            assert_eq!(chunked("Write", input, size).as_deref(), Some("/x"), "chunks of {size}");
        }
        let mut scanner = StreamedPath::for_tool("Write").unwrap();
        scanner.feed(r#"{"content":"abc","file_path":"/x"#);
        assert_eq!(scanner.path(), None, "the path is still streaming");
        scanner.feed("\"");
        assert_eq!(scanner.path(), Some("/x"));
    }

    #[test]
    fn only_a_top_level_string_path_counts() {
        assert_eq!(streamed_write_path("Write", r#"{"content":"\"file_path\":\"x\""}"#), None);
        assert_eq!(streamed_write_path("Edit", r#"{"edits":{"file_path":"/x"}}"#), None);
        assert_eq!(streamed_write_path("Edit", r#"{"file_path":42}"#), None);
        assert_eq!(streamed_write_path("Edit", r#"{"n":1,"file_path":"/x"}"#).as_deref(), Some("/x"));
        assert_eq!(streamed_write_path("Edit", r#"{"n":-1.5e3 , "ok":true,"file_path":"/x"}"#).as_deref(), Some("/x"));
        assert_eq!(streamed_write_path("NotebookEdit", r#"{"cell":"a","notebook_path":"/n.ipynb"}"#).as_deref(), Some("/n.ipynb"));
        assert_eq!(streamed_write_path("Write", r#"["file_path","/x"]"#), None);
        assert_eq!(streamed_write_path("Bash", r#"{"file_path":"/x"}"#), None);
        let long = format!(r#"{{"file_path":"{}"}}"#, "a".repeat(MAX_PATH + 1));
        assert_eq!(streamed_write_path("Write", &long), None);
        assert_eq!(streamed_write_path("Write", r#"{"file_path":"/esc"}"#).as_deref(), Some("/esc"));
    }
}
