//! LGP1 line layout. All integers little endian. Header: "LGP1", u16
//! version, u16 zero, u32 UTF-8 bytes, u32 run count. Inert source bytes,
//! then packed (u32 UTF-16 start, u32 UTF-16 length, u8 palette) records.
//! Runs partition the text, never crossing a line. Final u32 CRC32C covers
//! everything preceding it. Keep the wire fixture in sync with render-segment.ts.
use super::stream_pages::utf16_len_simd;
use crate::memory_release::governor::{MemoryClass, MemoryGovernor, GOVERNOR};

pub const MAX_INPUT_BYTES: usize = 1 << 20;
pub const MAX_RUNS: usize = 1 << 16;
const HEADER: usize = 16;
const RUN: usize = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Rust,
    TypeScript,
    JavaScript,
    Python,
    Json,
    Css,
    Html,
    Diff,
    Shell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Token {
    Plain = 0,
    Keyword = 1,
    String = 2,
    Number = 3,
    Comment = 4,
    Operator = 5,
    Type = 6,
    Tag = 7,
    Attribute = 8,
    Added = 9,
    Removed = 10,
    Hunk = 11,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Code,
    Block(u32),
    Quote { delimiter: u8, triple: bool },
    Raw(u8),
    HtmlComment,
}

/// Save this small value at line boundaries. On edit, re-lex from the
/// first dirty line until the outgoing state agrees with the cached one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lexer {
    language: Language,
    mode: Mode,
    inside_tag: bool,
}

struct Frame {
    bytes: Vec<u8>,
    records: usize,
    cursor: u32,
    line_start: bool,
}

impl Frame {
    fn new(text: &str, capacity: usize) -> Self {
        let mut bytes = Vec::with_capacity(capacity);
        bytes.extend_from_slice(b"LGP1");
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&(text.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(text.as_bytes());
        Self {
            bytes,
            records: 0,
            cursor: 0,
            line_start: true,
        }
    }

    fn push(&mut self, text: &str, token: Token) -> Result<(), &'static str> {
        let len = utf16_len_simd(text.as_bytes()) as u32;
        let n = self.bytes.len();
        if !self.line_start && (self.bytes[n - 1] == token as u8 || text == "\n") {
            let old = u32::from_le_bytes(self.bytes[n - 5..n - 1].try_into().unwrap());
            self.bytes[n - 5..n - 1].copy_from_slice(&(old + len).to_le_bytes());
        } else {
            if self.records == MAX_RUNS {
                return Err("LGP1 run limit");
            }
            self.bytes.extend_from_slice(&self.cursor.to_le_bytes());
            self.bytes.extend_from_slice(&len.to_le_bytes());
            self.bytes.push(token as u8);
            self.records += 1;
        }
        self.cursor += len;
        self.line_start = text.ends_with('\n');
        Ok(())
    }

    fn finish(mut self) -> Vec<u8> {
        self.bytes[12..16].copy_from_slice(&(self.records as u32).to_le_bytes());
        self.bytes
            .extend_from_slice(&crc32c(&self.bytes).to_le_bytes());
        self.bytes
    }
}

pub fn compile(language: Language, text: &str) -> Result<Vec<u8>, &'static str> {
    Lexer::new(language).compile_lines(text)
}

impl Lexer {
    pub fn new(language: Language) -> Self {
        Self {
            language,
            mode: Mode::Code,
            inside_tag: false,
        }
    }

    /// Each nonfinal chunk ends at LF. The last line may be unterminated.
    /// Errors leave the caller's checkpoint intact.
    pub fn compile_lines(&mut self, text: &str) -> Result<Vec<u8>, &'static str> {
        self.compile_with_budget(text, &GOVERNOR)
    }

    fn compile_with_budget(
        &mut self,
        text: &str,
        governor: &MemoryGovernor,
    ) -> Result<Vec<u8>, &'static str> {
        if text.len() > MAX_INPUT_BYTES {
            return Err("LGP1 input limit");
        }
        // Every run consumes at least one source byte. Pre-size the packed
        // frame so Vec growth cannot overshoot the reservation.
        let capacity = HEADER + text.len() + RUN * text.len().min(MAX_RUNS) + 4;
        let _lease = governor
            .try_acquire(MemoryClass::RenderCache, text.len() + capacity)
            .ok_or("LGP1 memory budget")?;
        let mut next = *self;
        let mut frame = Frame::new(text, capacity);
        for mut line in text.split_inclusive('\n') {
            while !line.is_empty() {
                let (len, token) = next.lex(line);
                debug_assert!(len > 0 && line.is_char_boundary(len));
                frame.push(&line[..len], token)?;
                line = &line[len..];
            }
        }
        *self = next;
        Ok(frame.finish())
    }

    fn lex(&mut self, s: &str) -> (usize, Token) {
        use Language::*;
        use Token::*;
        let bytes = s.as_bytes();
        let b = bytes[0];
        let lang = self.language;
        if self.mode != Mode::Code {
            return self.resume(s, 0);
        }
        if lang == Diff {
            let token = if s.starts_with("@@")
                || s.starts_with("diff ")
                || s.starts_with("+++ ")
                || s.starts_with("--- ")
            {
                Hunk
            } else if b == b'+' {
                Added
            } else if b == b'-' {
                Removed
            } else {
                Plain
            };
            return (s.len(), token);
        }
        if lang == Html {
            if s.starts_with("<!--") {
                self.mode = Mode::HtmlComment;
                return self.resume(s, 4);
            }
            if b == b'<' {
                self.inside_tag = true;
                let prefix = if s.starts_with("</") || s.starts_with("<!") {
                    2
                } else {
                    1
                };
                return (prefix + word_len(&bytes[prefix..], true), Tag);
            }
            if !self.inside_tag {
                return (s.find('<').unwrap_or(s.len()), Plain);
            }
            if b == b'>' || s.starts_with("/>") {
                self.inside_tag = false;
                return (if b == b'>' { 1 } else { 2 }, Tag);
            }
        }
        let c_style = matches!(lang, Rust | TypeScript | JavaScript | Css);
        if (matches!(lang, Python | Shell) && b == b'#')
            || (c_style && lang != Css && s.starts_with("//"))
        {
            return (s.len(), Comment);
        }
        if c_style && s.starts_with("/*") {
            self.mode = Mode::Block(1);
            return self.resume(s, 2);
        }
        if lang == Rust && b == b'r' {
            let hashes = bytes[1..].iter().take_while(|&&c| c == b'#').count();
            if hashes <= 255 && bytes.get(1 + hashes) == Some(&b'"') {
                self.mode = Mode::Raw(hashes as u8);
                return self.resume(s, hashes + 2);
            }
        }
        if lang == Rust
            && b == 39
            && bytes.get(1).is_some_and(u8::is_ascii_alphabetic)
            && bytes.get(2) != Some(&39)
        {
            return (1 + word_len(&bytes[1..], false), Type);
        }
        if b == b'"'
            || (b == 39 && lang != Json)
            || (b == 96 && matches!(lang, JavaScript | TypeScript | Shell))
        {
            let triple = lang == Python && bytes.starts_with(&[b; 3]);
            self.mode = Mode::Quote {
                delimiter: b,
                triple,
            };
            return self.resume(s, if triple { 3 } else { 1 });
        }
        if b.is_ascii_digit()
            || (lang == Json && b == b'-' && bytes.get(1).is_some_and(u8::is_ascii_digit))
        {
            return (number_len(bytes), Number);
        }
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' || b >= 128 {
            let len = word_len(bytes, matches!(lang, Html | Css));
            let word = &s[..len];
            let palette = if lang == Html || (lang == Css && bytes.get(len) == Some(&b':')) {
                Attribute
            } else if keyword(lang, word) {
                Keyword
            } else if b.is_ascii_uppercase()
                && matches!(lang, Rust | TypeScript | JavaScript | Python)
            {
                Type
            } else {
                Plain
            };
            return (len, palette);
        }
        if b.is_ascii_whitespace() {
            return (
                bytes.iter().take_while(|c| c.is_ascii_whitespace()).count(),
                Plain,
            );
        }
        (1, Operator)
    }

    fn resume(&mut self, s: &str, mut i: usize) -> (usize, Token) {
        let bytes = s.as_bytes();
        let (end, token) = match self.mode {
            Mode::Code => unreachable!(),
            Mode::HtmlComment => (s[i..].find("-->").map(|n| i + n + 3), Token::Comment),
            Mode::Block(mut depth) => {
                while i < bytes.len() {
                    if bytes[i..].starts_with(b"*/") {
                        i += 2;
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    } else if self.language == Language::Rust && bytes[i..].starts_with(b"/*") {
                        depth = depth.saturating_add(1);
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                self.mode = Mode::Block(depth);
                ((depth == 0).then_some(i), Token::Comment)
            }
            Mode::Raw(hashes) => {
                let mut end = None;
                while i < bytes.len() {
                    let close = i + 1 + hashes as usize;
                    if bytes[i] == b'"'
                        && bytes
                            .get(i + 1..close)
                            .is_some_and(|suffix| suffix.iter().all(|&b| b == b'#'))
                    {
                        end = Some(close);
                        break;
                    }
                    i += 1;
                }
                (end, Token::String)
            }
            Mode::Quote { delimiter, triple } => {
                let mut end = None;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && !(self.language == Language::Shell && delimiter == 39) {
                        i += 2;
                    } else if bytes[i] == delimiter
                        && (!triple || bytes[i..].starts_with(&[delimiter; 3]))
                    {
                        end = Some(i + if triple { 3 } else { 1 });
                        break;
                    } else {
                        if bytes[i] == b'\n'
                            && !triple
                            && delimiter != 96
                            && !matches!(
                                self.language,
                                Language::Rust | Language::Shell | Language::Html
                            )
                        {
                            end = Some(i + 1);
                            break;
                        }
                        i += 1;
                    }
                }
                (end, Token::String)
            }
        };
        if end.is_some() {
            self.mode = Mode::Code;
        }
        (end.unwrap_or(bytes.len()), token)
    }
}

fn word_len(bytes: &[u8], hyphen: bool) -> usize {
    bytes
        .iter()
        .take_while(|&&b| {
            b.is_ascii_alphanumeric()
                || b >= 128
                || matches!(b, b'_' | b'$')
                || (hyphen && b == b'-')
        })
        .count()
}

fn number_len(bytes: &[u8]) -> usize {
    let mut n = 1;
    while let Some(&b) = bytes.get(n) {
        if !(b.is_ascii_alphanumeric()
            || matches!(b, b'_' | b'.')
            || (matches!(b, b'+' | b'-') && matches!(bytes[n - 1], b'e' | b'E')))
        {
            break;
        }
        n += 1;
    }
    n
}

fn keyword(lang: Language, word: &str) -> bool {
    use Language::*;
    match lang {
        Rust => matches!(
            word,
            "as" | "async"
                | "await"
                | "break"
                | "const"
                | "continue"
                | "crate"
                | "dyn"
                | "else"
                | "enum"
                | "extern"
                | "false"
                | "fn"
                | "for"
                | "if"
                | "impl"
                | "in"
                | "let"
                | "loop"
                | "match"
                | "mod"
                | "move"
                | "mut"
                | "pub"
                | "ref"
                | "return"
                | "self"
                | "static"
                | "struct"
                | "super"
                | "trait"
                | "true"
                | "type"
                | "unsafe"
                | "use"
                | "where"
                | "while"
        ),
        TypeScript | JavaScript => matches!(
            word,
            "as" | "async"
                | "await"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "continue"
                | "default"
                | "delete"
                | "do"
                | "else"
                | "enum"
                | "export"
                | "extends"
                | "false"
                | "finally"
                | "for"
                | "from"
                | "function"
                | "if"
                | "import"
                | "in"
                | "instanceof"
                | "interface"
                | "let"
                | "new"
                | "null"
                | "of"
                | "return"
                | "static"
                | "switch"
                | "this"
                | "throw"
                | "true"
                | "try"
                | "type"
                | "typeof"
                | "undefined"
                | "var"
                | "while"
                | "yield"
        ),
        Python => matches!(
            word,
            "False"
                | "None"
                | "True"
                | "and"
                | "as"
                | "assert"
                | "async"
                | "await"
                | "break"
                | "class"
                | "continue"
                | "def"
                | "del"
                | "elif"
                | "else"
                | "except"
                | "finally"
                | "for"
                | "from"
                | "global"
                | "if"
                | "import"
                | "in"
                | "is"
                | "lambda"
                | "nonlocal"
                | "not"
                | "or"
                | "pass"
                | "raise"
                | "return"
                | "try"
                | "while"
                | "with"
                | "yield"
        ),
        Json => matches!(word, "true" | "false" | "null"),
        Shell => matches!(
            word,
            "if" | "then"
                | "else"
                | "elif"
                | "fi"
                | "do"
                | "done"
                | "case"
                | "esac"
                | "for"
                | "in"
                | "while"
                | "until"
                | "function"
                | "export"
                | "local"
                | "return"
        ),
        Css => matches!(
            word,
            "media" | "import" | "supports" | "important" | "keyframes"
        ),
        Html | Diff => false,
    }
}

fn crc32c(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut v = i as u32;
            let mut n = 0;
            while n < 8 {
                v = if v & 1 == 1 {
                    (v >> 1) ^ 0x82f63b78
                } else {
                    v >> 1
                };
                n += 1;
            }
            table[i] = v;
            i += 1;
        }
        table
    };
    !data.iter().fold(!0u32, |crc, &b| {
        (crc >> 8) ^ TABLE[((crc as u8) ^ b) as usize]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Language::*;
    use Token::*;

    fn unpack(frame: &[u8], text: &str) -> Vec<(std::string::String, u8)> {
        let read = |slice: &[u8]| u32::from_le_bytes(slice[..4].try_into().unwrap());
        assert_eq!(&frame[..8], b"LGP1\x01\0\0\0");
        assert_eq!(read(&frame[8..]) as usize, text.len());
        let start = HEADER + text.len();
        assert_eq!(&frame[HEADER..start], text.as_bytes());
        let end = frame.len() - 4;
        assert_eq!(read(&frame[end..]), crc32c(&frame[..end]));
        assert_eq!(end - start, read(&frame[12..]) as usize * RUN);
        let units = text.encode_utf16().collect::<Vec<_>>();
        let mut cursor = 0;
        let mut runs = Vec::new();
        for record in frame[start..end].as_chunks::<RUN>().0 {
            assert_eq!(read(record) as usize, cursor);
            let n = read(&record[4..]) as usize;
            assert!(n > 0);
            let s = std::string::String::from_utf16(&units[cursor..cursor + n]).unwrap();
            assert!(!s.strip_suffix('\n').unwrap_or(&s).contains('\n'));
            assert!(record[8] <= Hunk as u8);
            runs.push((s, record[8]));
            cursor += n;
        }
        assert_eq!(cursor, units.len());
        runs
    }

    #[test]
    fn golden_wire_and_crc() {
        assert_eq!(crc32c(b"123456789"), 0xe3069283);
        let frame = compile(Json, "\"é\"\n").unwrap();
        assert_eq!(
            frame,
            [
                76, 71, 80, 49, 1, 0, 0, 0, 5, 0, 0, 0, 1, 0, 0, 0, 34, 195, 169, 34, 10, 0, 0, 0,
                0, 4, 0, 0, 0, 2, 60, 158, 235, 146
            ]
        );
        assert!(unpack(&compile(Json, "").unwrap(), "").is_empty());
    }

    #[test]
    fn all_languages_restart_at_line_checkpoints() {
        for (lang, source, needle, token) in [
            (
                Rust,
                "/* a /* b\n*/ 🌏 */ fn run() { let x = r#\"\n\"#; }",
                "*/ 🌏 */",
                Comment,
            ),
            (
                TypeScript,
                "interface T {\nx: number; }",
                "interface",
                Keyword,
            ),
            (JavaScript, "const x = `hello\n🌎`; // done", "🌎`", String),
            (
                Python,
                "def f():\n  '''🌏\nabc'''\n  pass",
                "abc'''\n",
                String,
            ),
            (Json, "{\"🌏\": -1.25e+3,\n\"a\": true}", "-1.25e+3", Number),
            (Css, "/* css */\n.x { color: #fff }", "color", Attribute),
            (
                Html,
                "<!-- hello\n--> <b title=\"hi\">🌏</b>",
                "title",
                Attribute,
            ),
            (Diff, "@@ -1 +1 @@\n-old\n+new\n", "-old\n", Removed),
            (Shell, "#!/bin/sh\nexport A='v' # note", "export", Keyword),
        ] {
            let expected = unpack(&compile(lang, source).unwrap(), source);
            assert!(
                expected.contains(&(needle.into(), token as u8)),
                "{lang:?}: {expected:?}"
            );
            let mut lexer = Lexer::new(lang);
            let mut actual = Vec::new();
            for line in source.split_inclusive('\n') {
                actual.extend(unpack(&lexer.compile_lines(line).unwrap(), line));
            }
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn pressure_rejects_before_lexing_and_preserves_checkpoint() {
        let g = MemoryGovernor::standard();
        let mut lexer = Lexer::new(Rust);
        let before = lexer;
        let text = "/*\n";
        let required = text.len() * 2 + HEADER + RUN * text.len() + 4;
        let mut held = g
            .try_acquire(MemoryClass::RenderCache, 64 * 1024 * 1024)
            .unwrap();
        assert_eq!(
            lexer.compile_with_budget(text, &g),
            Err("LGP1 memory budget")
        );
        held.shrink(64 * 1024 * 1024 - required + 1);
        assert_eq!(
            lexer.compile_with_budget(text, &g),
            Err("LGP1 memory budget")
        );
        assert_eq!(lexer, before);
        drop(held);
        assert!(lexer.compile_with_budget(text, &g).is_ok());
        assert_ne!(lexer, before);
        assert_eq!(g.snapshot().used, 0);
    }

    #[test]
    fn bounded_frames_are_atomic() {
        let mut lexer = Lexer::new(Rust);
        let before = lexer;
        assert_eq!(
            lexer.compile_lines(&" ".repeat(MAX_INPUT_BYTES + 1)),
            Err("LGP1 input limit")
        );
        let large = format!("/*{}", "\n".repeat(MAX_RUNS + 1));
        assert_eq!(lexer.compile_lines(&large), Err("LGP1 run limit"));
        assert_eq!(lexer, before);
    }
}
