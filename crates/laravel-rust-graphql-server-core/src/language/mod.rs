//! Translated from webonyx/graphql-php 15.54.6 (MIT).
use serde::Serialize;

/// A source token with character offsets.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct Token {
    /// Token class or punctuation.
    pub kind: String,
    /// Decoded token text.
    pub value: String,
    /// Zero-based first character.
    pub start: usize,
    /// Exclusive end.
    pub end: usize,
    /// One-based line.
    pub line: usize,
    /// One-based column.
    pub column: usize,
}
/// Parse or lex error in the original document.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct SyntaxError {
    /// Description including the syntax error prefix.
    pub message: String,
    /// Character offset.
    pub position: usize,
    /// One-based line.
    pub line: usize,
    /// One-based column.
    pub column: usize,
}
impl std::fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for SyntaxError {}
/// Dedent all lines after the first and strip empty outer lines.
pub fn dedent(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<_> = normalized.split('\n').collect();
    let indent = lines
        .iter()
        .skip(1)
        .filter_map(|s| {
            let v = s.trim_start_matches([' ', '\t']);
            (!v.is_empty()).then_some(s.len() - v.len())
        })
        .min()
        .unwrap_or(0);
    for line in lines.iter_mut().skip(1) {
        *line = &line[indent.min(line.len())..];
    }
    let mut slice = &lines[..];
    while slice
        .first()
        .is_some_and(|s| s.trim_matches([' ', '\t']).is_empty())
    {
        slice = &slice[1..]
    }
    while slice
        .last()
        .is_some_and(|s| s.trim_matches([' ', '\t']).is_empty())
    {
        slice = &slice[..slice.len() - 1]
    }
    slice.join("\n")
}
fn describe(c: Option<char>) -> String {
    match c {
        None => "<EOF>".into(),
        Some('/') => r#""\/""#.into(),
        Some(ch) if ch as u32 >= 127 => format!(r#""\u{:x}""#, ch as u32),
        Some(ch) => serde_json::json!(ch).to_string(),
    }
}
fn name(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphabetic()
}
#[derive(Clone, Copy)]
struct Cursor<'a> {
    src: &'a [char],
    i: usize,
    line: usize,
    base: usize,
}
impl Cursor<'_> {
    fn peek(&self) -> Option<char> {
        self.src.get(self.i).copied()
    }
    fn part(&self, n: usize) -> String {
        self.src[self.i..(self.i + n).min(self.src.len())]
            .iter()
            .collect()
    }
    fn err(&self, msg: impl std::fmt::Display) -> SyntaxError {
        SyntaxError {
            message: format!("Syntax Error: {msg}"),
            position: self.i,
            line: self.line,
            column: self.i - self.base + 1,
        }
    }
    fn advance(&mut self) {
        let Some(ch) = self.peek() else { return };
        if matches!(ch, '\r' | '\n') {
            if ch != '\n' || self.i == 0 || self.src[self.i - 1] != '\r' {
                self.line += 1
            }
            self.base = self.i + 1;
        }
        self.i += 1;
    }
    fn eat(&mut self, ch: char) -> bool {
        if self.peek() != Some(ch) {
            return false;
        };
        self.advance();
        true
    }
    fn digits(&mut self) -> Result<(), SyntaxError> {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        if self.i == start {
            return Err(self.number_error());
        }
        Ok(())
    }
    fn number_error(&self) -> SyntaxError {
        self.err(format!(
            "Invalid number, expected digit but got: {}",
            describe(self.peek())
        ))
    }
    fn number(&mut self) -> Result<&'static str, SyntaxError> {
        let mut kind = "Int";
        self.eat('-');
        if self.eat('0') {
            if self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                return Err(self.err(format!(
                    "Invalid number, unexpected digit after 0: {}",
                    describe(self.peek())
                )));
            }
        } else {
            self.digits()?
        }
        if self.eat('.') {
            kind = "Float";
            self.digits()?
        }
        if self.eat('e') || self.eat('E') {
            kind = "Float";
            if !self.eat('+') {
                self.eat('-');
            }
            self.digits()?
        }
        if self.peek().is_some_and(|ch| ch == '.' || name(ch)) {
            return Err(self.number_error());
        }
        Ok(kind)
    }
    fn unicode(&mut self) -> Result<char, SyntaxError> {
        let at = *self;
        self.advance();
        if self.eat('{') {
            let start = self.i;
            while self.i - start < 8 && self.peek().is_some_and(|ch| ch.is_ascii_hexdigit()) {
                self.i += 1
            }
            let raw: String = self.src[start..self.i].iter().collect();
            if let Some(ch) = u32::from_str_radix(&raw, 16).ok().and_then(char::from_u32)
                && self.eat('}')
            {
                return Ok(ch);
            }
            return Err(at.err(format!(
                r"Invalid character escape sequence: \u{{{raw}{}",
                self.part(1)
            )));
        }
        let raw = self.part(4);
        let invalid = || at.err(format!(r"Invalid character escape sequence: \u{raw}"));
        let decode = |s: &str| {
            if s.len() == 4 && s.bytes().all(|c| c.is_ascii_hexdigit()) {
                u32::from_str_radix(s, 16).ok()
            } else {
                None
            }
        };
        let n = decode(&raw).ok_or_else(invalid)?;
        self.i += 4;
        if (0xd800..=0xdbff).contains(&n) {
            let tail = self.part(6);
            let m = tail
                .strip_prefix(r"\u")
                .and_then(decode)
                .filter(|v| (0xdc00..=0xdfff).contains(v))
                .ok_or_else(|| {
                    let mut offset = at;
                    offset.i += 6;
                    offset.err(format!("Invalid UTF-16 trailing surrogate: {tail}"))
                })?;
            self.i += 6;
            return char::from_u32(0x10000 + (n - 0xd800) * 1024 + m - 0xdc00).ok_or_else(invalid);
        }
        char::from_u32(n).ok_or_else(invalid)
    }
    fn quoted(&mut self, block: bool) -> Result<String, SyntaxError> {
        self.i += if block { 3 } else { 1 };
        let mut value = String::new();
        while let Some(ch) = self.peek() {
            if block {
                if ch == '"' && self.part(3) == "\"\"\"" {
                    self.i += 3;
                    return Ok(dedent(&value));
                }
                if ch == '\\' && self.part(4) == "\\\"\"\"" {
                    self.i += 4;
                    value.push_str("\"\"\"");
                    continue;
                }
            } else {
                if self.eat('"') {
                    return Ok(value);
                }
                if matches!(ch, '\r' | '\n') {
                    break;
                }
                if self.eat('\\') {
                    if self.peek().is_none() {
                        break;
                    }
                    if self.peek() == Some('u') {
                        value.push(self.unicode()?);
                        continue;
                    }
                    value.push(match self.peek() {
                        Some(c @ ('"' | '\\' | '/')) => c,
                        Some('b') => '\x08',
                        Some('f') => '\x0c',
                        Some('n') => '\n',
                        Some('r') => '\r',
                        Some('t') => '\t',
                        _ => {
                            return Err(
                                self.err(format!(r"Invalid character escape sequence: \{}", self.part(1)))
                            );
                        }
                    });
                    self.advance();
                    continue;
                }
            }
            if ch < ' ' && !matches!(ch, '\t' | '\r' | '\n') {
                return Err(self.err(format!("Invalid character within String: {}", describe(Some(ch)))));
            }
            value.push(ch);
            self.advance();
        }
        Err(self.err("Unterminated string."))
    }
    fn next(&mut self) -> Result<Token, SyntaxError> {
        while matches!(self.peek(), Some(' ' | '\t' | '\r' | '\n' | ',' | '\u{feff}')) {
            self.advance()
        }
        let start = self.i;
        let line = self.line;
        let column = start - self.base + 1;
        let mut value = String::new();
        let kind = match self.peek() {
            None => "<EOF>".into(),
            Some('#') => {
                self.i += 1;
                while self.peek().is_some_and(|ch| ch >= ' ' || ch == '\t') {
                    self.i += 1
                }
                value = self.src[start + 1..(self.i + 1).min(self.src.len())]
                    .iter()
                    .collect();
                "Comment".into()
            }
            Some(ch) if name(ch) => {
                while self.peek().is_some_and(|ch| name(ch) || ch.is_ascii_digit()) {
                    self.i += 1
                }
                value = self.src[start..self.i].iter().collect();
                "Name".into()
            }
            Some('-' | '0'..='9') => {
                let k = self.number()?;
                value = self.src[start..self.i].iter().collect();
                k.into()
            }
            Some('"') => {
                let block = self.part(3) == "\"\"\"";
                value = self.quoted(block)?;
                if block { "BlockString" } else { "String" }.into()
            }
            Some(ch) if "!$&():=@[]{|}".contains(ch) => {
                self.i += 1;
                ch.to_string()
            }
            Some('.') if self.part(3) == "..." => {
                self.i += 3;
                "...".into()
            }
            Some(ch) if ch < ' ' => {
                return Err(self.err(format!(
                    "Cannot contain the invalid character {}",
                    describe(Some(ch))
                )));
            }
            Some('\'') => {
                return Err(self.err(
                    r#"Unexpected single quote character ('), did you mean to use a double quote (")?"#,
                ));
            }
            ch => return Err(self.err(format!("Cannot parse the unexpected character {}.", describe(ch)))),
        };
        Ok(Token {
            kind,
            value,
            start,
            end: self.i,
            line,
            column,
        })
    }
}
/// Scan comments, significant tokens and EOF. Zero selects the default 4096 token budget.
pub fn lex(source: &str, limit: usize) -> Result<Vec<Token>, SyntaxError> {
    let (tokens, err) = scan(source, limit, false);
    err.map_or(Ok(tokens), Err)
}
fn scan(source: &str, limit: usize, trusted: bool) -> (Vec<Token>, Option<SyntaxError>) {
    let limit = if limit == 0 { 4096 } else { limit.min(4096) };
    let mut c = Cursor {
        src: &[],
        i: 0,
        line: 1,
        base: 0,
    };
    if !trusted && source.len() > 65536 {
        return (vec![], Some(c.err("Request limit exceeded.")));
    }
    let chars: Vec<_> = source.chars().collect();
    c.src = &chars;
    let mut tokens = Vec::new();
    let mut count = 0;
    loop {
        let t = match c.next() {
            Ok(t) => t,
            Err(e) => return (tokens, Some(e)),
        };
        let eof = t.kind == "<EOF>";
        if !eof && t.kind != "Comment" {
            count += 1;
            if !trusted && count > limit {
                return (
                    tokens,
                    Some(SyntaxError {
                        message: format!(
                            "Syntax Error: Document contains more than {limit} tokens. Parsing aborted."
                        ),
                        position: t.start,
                        line: t.line,
                        column: t.column,
                    }),
                );
            }
        }
        tokens.push(t);
        if eof {
            return (tokens, None);
        }
    }
}
mod parser;
pub use parser::{Node, Options, parse, parse_schema, parse_type, parse_value};
mod printer;
pub use printer::{Action, print, print_block_string, strip_ignored_characters, visit};
mod depth;

/// Indexed UTF-8 source, following GraphQL character positions.
pub struct Source<'a> {
    body: &'a str,
    /// Name used in diagnostics.
    pub name: &'a str,
    starts: Vec<usize>,
    bytes: Vec<usize>,
}
impl<'a> Source<'a> {
    /// Index line terminators once. CRLF counts as one terminator.
    pub fn new(body: &'a str, name: &'a str) -> Self {
        let mut starts = vec![0];
        let mut bytes = vec![0];
        let mut chars = body.char_indices().enumerate().peekable();
        while let Some((i, (b, ch))) = chars.next() {
            if ch == '\n' || ch == '\r' && !matches!(chars.peek(), Some((_, (_, '\n')))) {
                starts.push(i + 1);
                bytes.push(b + 1)
            }
        }
        Self {
            body,
            name: if name.is_empty() { "GraphQL request" } else { name },
            starts,
            bytes,
        }
    }
    /// One-based line and column for a character offset.
    pub fn location(&self, offset: usize) -> (usize, usize) {
        let line = self.starts.partition_point(|i| *i <= offset);
        (line, (offset - self.starts[line - 1]).saturating_add(1))
    }
}

impl Source<'_> {
    /// Get one source line without its terminator.
    pub fn line(&self, n: usize) -> Option<&str> {
        let start = *self.bytes.get(n.checked_sub(1)?)?;

        let end = self.bytes.get(n).copied().unwrap_or(self.body.len());
        Some(self.body[start..end].trim_end_matches(['\r', '\n']))
    }
}

/// Significant token stream with one-token lookahead.
pub struct Lexer {
    tokens: Vec<Token>,
    index: usize,
    err: Option<SyntaxError>,
}
impl Lexer {
    /// Scan a document with a token budget.
    pub fn new(source: &str, limit: usize) -> Self {
        let (mut tokens, err) = scan(source, limit, false);
        tokens.retain(|t| t.kind != "Comment");
        Self {
            tokens,
            index: 0,
            err,
        }
    }
    /// Read the next token without consuming it.
    pub fn lookahead(&self) -> Result<&Token, &SyntaxError> {
        match self.tokens.get(self.index) {
            Some(t) => Ok(t),
            None => match &self.err {
                Some(e) => Err(e),
                None => unreachable!("a successful scan ends in EOF"),
            },
        }
    }
    /// Consume one token, stopping at EOF.
    pub fn advance(&mut self) -> Result<&Token, &SyntaxError> {
        if self.tokens.get(self.index).is_some_and(|t| t.kind != "<EOF>") {
            self.index += 1;
            return Ok(&self.tokens[self.index - 1]);
        }
        self.lookahead()
    }
}

/// Reconstruct the named properties of a PHP AST array.
pub fn from_array(value: &serde_json::Value) -> Result<Node, String> {
    fn build(value: &serde_json::Value, role: &'static str, depth: usize) -> Result<Node, String> {
        if depth > 128 {
            return Err("Invalid AST depth".into());
        }
        let kind = value["kind"].as_str().ok_or("Missing node kind")?;
        let mut n = Node {
            kind: kind.to_owned(),
            role,
            value: String::new(),
            loc: None,
            children: vec![],
            block: value["block"] == true,
            repeatable: value["repeatable"] == true,
        };
        for key in [
            "operation",
            "description",
            "alias",
            "name",
            "variableDefinitions",
            "variable",
            "typeCondition",
            "type",
            "interfaces",
            "arguments",
            "defaultValue",
            "directives",
            "selectionSet",
            "selections",
            "value",
            "values",
            "fields",
            "definitions",
            "operationTypes",
            "types",
            "locations",
        ] {
            let Some(v) = value.get(key) else { continue };
            if v.is_null() {
                continue;
            }
            if let Some(list) = v.as_array() {
                for child in list {
                    n.children.push(build(child, key, depth + 1)?)
                }
            } else if v.is_object() {
                n.children.push(build(v, key, depth + 1)?)
            } else if matches!(key, "value" | "operation") {
                n.value = v.as_str().map_or_else(|| v.to_string(), str::to_owned)
            }
        }
        Ok(n)
    }
    build(value, "", 0)
}
/// Visitor callback used by [visit_in_parallel].
pub type Visitor<'a> = &'a mut dyn FnMut(&mut Node, bool) -> Action;
/// Walk once while each visitor can independently skip or stop.
pub fn visit_in_parallel(root: Node, visitors: &mut [Visitor<'_>]) -> Option<Node> {
    let mut skipped = vec![None; visitors.len()];
    let mut stopped = vec![false; visitors.len()];
    visit(root, |n, leave| {
        let id = std::ptr::from_ref(n) as usize;
        for (i, callback) in visitors.iter_mut().enumerate() {
            if stopped[i] {
                continue;
            }
            if skipped[i].is_some() {
                if leave && skipped[i] == Some(id) {
                    skipped[i] = None
                }
                continue;
            }
            match callback(n, leave) {
                Action::Stop => stopped[i] = true,
                Action::Skip if !leave => skipped[i] = Some(id),
                Action::Remove => {
                    for x in &mut skipped {
                        if *x == Some(id) {
                            *x = None
                        }
                    }
                    return Action::Remove;
                }
                _ => {}
            }
        }
        Action::Continue
    })
}
