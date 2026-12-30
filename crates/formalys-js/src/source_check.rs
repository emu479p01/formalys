//! The words the script runtime does not offer, found in code before it is
//! published. This is a courtesy that names the line early: a worker simply does
//! not have these globals. It reads enough of JavaScript to tell a use of a word
//! from a property name, a method name, a string or a regular expression.

const REFUSED: [&str; 21] = [
    "require",
    "process",
    "module",
    "exports",
    "import",
    "fetch",
    "XMLHttpRequest",
    "WebSocket",
    "fs",
    "Buffer",
    "setTimeout",
    "setInterval",
    "Intl",
    "TextEncoder",
    "TextDecoder",
    "structuredClone",
    "crypto",
    "eval",
    "Function",
    "globalThis",
    "kernel",
];

/// Keywords after which a `/` starts a regular expression and a `{` an object.
const BEFORE_VALUE: [&str; 11] = [
    "return",
    "typeof",
    "delete",
    "void",
    "instanceof",
    "in",
    "new",
    "throw",
    "case",
    "yield",
    "await",
];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// An identifier or keyword.
    Word,
    Punct,
    /// A number, string, template or regular expression.
    Value,
}

#[derive(Clone, Copy)]
struct Token<'a> {
    kind: Kind,
    text: &'a str,
    start: usize,
    /// A line break comes before it.
    newline: bool,
    /// A `/` after it divides.
    operand: bool,
    /// The `:` of `a ? b : c`.
    ternary: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Open {
    Block,
    /// The body of a function expression: a value once it closes.
    Function,
    Object,
    Class,
    Paren {
        /// The parentheses of `if`, `while`, `for` or `with`.
        condition: bool,
    },
    Bracket,
    /// The code of a `${...}`.
    Substitution,
}

struct Frame {
    open: Open,
    /// `?` still waiting for their `:`.
    ternaries: u32,
    /// `class` was read here and its body has not opened yet.
    class: bool,
    /// The same for the `function` of an expression.
    function: bool,
}

fn frame(open: Open) -> Frame {
    Frame {
        open,
        ternaries: 0,
        class: false,
        function: false,
    }
}

fn word_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == '$' || c == '\\' || !c.is_ascii()
}

fn word_part(c: char) -> bool {
    word_start(c) || c.is_ascii_digit()
}

fn space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// The bytes of the word, number or flags at the start of `rest`.
fn word_length(rest: &str, part: impl Fn(char) -> bool) -> usize {
    rest.find(|c| space(c) || !part(c)).unwrap_or(rest.len())
}

/// The length of the string at the start of `rest`, if its quote closes it.
fn string_length(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let mut at = 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' if bytes.get(at + 1) == Some(&b'\r') && bytes.get(at + 2) == Some(&b'\n') => {
                at += 3;
            }
            b'\\' => at += 2,
            b'\n' | b'\r' => return None,
            byte if byte == bytes[0] => return Some(at + 1),
            _ => at += 1,
        }
    }
    None
}

/// The length of the regular expression at the start of `rest`, with its flags.
fn regex_length(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let mut class = false;
    let mut at = 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 1,
            b'\n' | b'\r' => return None,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => {
                return Some(at + 1 + word_length(&rest[at + 1..], word_part));
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// The length of template text from `rest` up to its end or the next `${`, and
/// whether a substitution opens there.
fn template_length(rest: &str) -> Option<(usize, bool)> {
    let bytes = rest.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 1,
            b'`' => return Some((at + 1, false)),
            b'$' if bytes.get(at + 1) == Some(&b'{') => return Some((at + 2, true)),
            _ => {}
        }
        at += 1;
    }
    None
}

/// Whether a `function` read after these tokens is an expression and not a
/// declaration of its own.
fn expression_follows(out: &[(Token<'_>, Open)], mut newline: bool) -> bool {
    let mut end = out.len();
    // `async` belongs to the function when both are on one line.
    if !newline && end > 0 && out[end - 1].0.text == "async" {
        end -= 1;
        newline = out[end].0.newline;
    }
    let Some(&(previous, within)) = out[..end].last() else {
        return false;
    };
    match previous.kind {
        Kind::Value => false,
        Kind::Word => {
            BEFORE_VALUE.contains(&previous.text)
                && !(newline && matches!(previous.text, "return" | "yield"))
                && !(end > 1 && matches!(out[end - 2].0.text, "." | "?."))
        }
        Kind::Punct => match previous.text {
            ";" | "{" | "}" | ")" | "]" | "++" | "--" => false,
            // A label or `case` starts a statement; a value otherwise.
            ":" => previous.ternary || !matches!(within, Open::Block | Open::Function),
            _ => true,
        },
    }
}

/// The tokens of the code, without comments and the literal text of templates.
/// Each comes with the bracket it sits in.
fn tokens(code: &str) -> Vec<(Token<'_>, Open)> {
    let mut out: Vec<(Token<'_>, Open)> = Vec::new();
    let mut stack = vec![frame(Open::Block)];
    let mut newline = false;
    let mut at = 0;
    while at < code.len() {
        let rest = &code[at..];
        let c = rest.chars().next().expect("not at the end");
        if space(c) {
            newline |= matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
            at += c.len_utf8();
            continue;
        }
        if rest.starts_with("//") {
            at += rest.find(['\n', '\r']).unwrap_or(rest.len());
            continue;
        }
        if let Some(comment) = rest.strip_prefix("/*") {
            let length = comment.find("*/").map_or(rest.len(), |end| end + 4);
            newline |= rest[..length].contains(['\n', '\r']);
            at += length;
            continue;
        }
        let previous = out.last().map(|(t, _)| *t);
        let before = previous.map_or("", |t| t.text);
        // `of` and the other keywords are property names after a dot.
        let keyword = previous.is_some_and(|t| t.kind == Kind::Word)
            && out
                .len()
                .checked_sub(2)
                .is_none_or(|i| !matches!(out[i].0.text, "." | "?."));
        let inside = stack.last().expect("the outer block").open;
        let mut kind = Kind::Punct;
        let mut operand = false;
        let mut ternary = false;
        let mut length = c.len_utf8();

        if word_start(c) {
            kind = Kind::Word;
            length = 0;
            while length < rest.len() {
                // `\u{61}` is part of a name, its braces included.
                if let Some(escape) = rest[length..].strip_prefix("\\u{") {
                    length += 3 + escape.find('}').map_or(escape.len(), |end| end + 1);
                    continue;
                }
                match rest[length..].chars().next() {
                    Some(next) if word_part(next) && !space(next) => length += next.len_utf8(),
                    _ => break,
                }
            }
            let word = &rest[..length];
            // A new line after `break`, `continue` or their label starts a
            // statement, which may be a regular expression.
            let jump = |text: &str| matches!(text, "break" | "continue");
            let label = keyword && jump(before) && !newline;
            operand = !(BEFORE_VALUE.contains(&word)
                || matches!(word, "else" | "do")
                || jump(word)
                || label
                || (word == "of" && previous.is_some_and(|t| t.kind == Kind::Word || t.operand)))
                || matches!(before, "." | "?.");
        } else if c == '#' {
            kind = Kind::Word;
            operand = true;
            length = 1 + word_length(&rest[1..], word_part);
        } else if c.is_ascii_digit()
            || (c == '.' && rest[1..].starts_with(|d: char| d.is_ascii_digit()))
        {
            kind = Kind::Value;
            operand = true;
            let digits = |from: &str| word_length(from, |d| d.is_ascii_alphanumeric() || d == '_');
            length = digits(rest);
            if rest[length..].starts_with('.') {
                length += 1;
                length += digits(&rest[length..]);
            }
        } else if c == '"' || c == '\'' {
            if let Some(found) = string_length(rest) {
                kind = Kind::Value;
                operand = true;
                length = found;
            }
        } else if c == '`' || (c == '}' && inside == Open::Substitution) {
            if c == '}' {
                stack.pop();
            }
            // Text that nothing closes is not a template: read on after it.
            if let Some((found, substitution)) = template_length(&rest[1..]) {
                length += found;
                if substitution {
                    stack.push(frame(Open::Substitution));
                } else {
                    kind = Kind::Value;
                    operand = true;
                }
            }
        } else if c == '/' && !previous.is_some_and(|t| t.operand) {
            if let Some(found) = regex_length(rest) {
                kind = Kind::Value;
                operand = true;
                length = found;
            }
        } else {
            if let Some(long) = ["...", "?.", "??", "=>", "++", "--"]
                .into_iter()
                .find(|p| rest.starts_with(p))
            {
                length = long.len();
            }
            match &rest[..length] {
                "++" | "--" => operand = previous.is_some_and(|t| t.operand),
                "(" => stack.push(frame(Open::Paren {
                    condition: (keyword && matches!(before, "if" | "while" | "for" | "with"))
                        || (before == "await"
                            && out.len() > 1
                            && out[out.len() - 2].0.text == "for"),
                })),
                "[" => stack.push(frame(Open::Bracket)),
                "{" => {
                    let top = stack.last_mut().expect("the outer block");
                    let open = if std::mem::take(&mut top.class) {
                        Open::Class
                    } else if before == ")" && std::mem::take(&mut top.function) {
                        Open::Function
                    } else if match previous {
                        None => false,
                        Some(t) if t.kind == Kind::Word => {
                            keyword && (BEFORE_VALUE.contains(&before) || before == "of")
                        }
                        Some(t) if t.kind == Kind::Value => false,
                        Some(_) if matches!(before, ")" | "]" | "{" | "}" | ";" | "=>") => false,
                        // A label or `case` opens a block; a value otherwise.
                        Some(_) if before == ":" => out.last().is_some_and(|(t, within)| {
                            t.ternary || !matches!(within, Open::Block | Open::Function)
                        }),
                        Some(_) => true,
                    } {
                        Open::Object
                    } else {
                        Open::Block
                    };
                    stack.push(frame(open));
                }
                ")" | "]" | "}" => {
                    let closed = (stack.len() > 1).then(|| stack.pop().expect("open").open);
                    operand = match closed {
                        Some(Open::Paren { condition }) => !condition,
                        Some(Open::Block | Open::Class) => false,
                        Some(Open::Function) => true,
                        _ => true,
                    };
                }
                "?" => stack.last_mut().expect("the outer block").ternaries += 1,
                ":" => {
                    let top = stack.last_mut().expect("the outer block");
                    if top.ternaries > 0 {
                        top.ternaries -= 1;
                        ternary = true;
                    }
                }
                _ => {}
            }
        }

        let token = Token {
            kind,
            text: &rest[..length],
            start: at,
            newline,
            operand,
            ternary,
        };
        let property = matches!(before, "." | "?.");
        if kind == Kind::Word && token.text == "class" && !property {
            stack.last_mut().expect("the outer block").class = true;
        } else if kind == Kind::Word && token.text == "function" && !property {
            stack.last_mut().expect("the outer block").function = expression_follows(&out, newline);
        } else if token.text == ":" {
            // `{ class: 1 }` opens no class.
            let top = stack.last_mut().expect("the outer block");
            top.class = false;
            top.function = false;
        }
        newline = false;
        // The bracket a token sits in: the outer one for an opening or closing one.
        let within = match token.text {
            "(" | "[" | "{" => inside,
            ")" | "]" | "}" => stack.last().expect("the outer block").open,
            _ => inside,
        };
        out.push((token, within));
        at += length;
    }
    out
}

/// Whether the word at `i` names a member of an object literal or class.
fn member_name(source: &[(Token<'_>, Open)], i: usize) -> bool {
    let (token, within) = source[i];
    let next = source.get(i + 1).map_or("", |(t, _)| t.text);
    if !matches!(within, Open::Object | Open::Class) {
        return false;
    }
    // Back over `get`, `set`, `static`, `async` and `*`.
    let mut first = i;
    while first > 0
        && matches!(
            source[first - 1].0.text,
            "get" | "set" | "static" | "async" | "*"
        )
    {
        first -= 1;
    }
    let starts = match first.checked_sub(1).map(|p| source[p].0) {
        None => false,
        Some(p) if within == Open::Object => matches!(p.text, "{" | ","),
        // A class member ends with `;`, a `}` or its line.
        Some(p) => {
            matches!(p.text, "{" | "}" | ";")
                || ((source[first].0.newline || token.newline) && p.operand)
        }
    };
    // In an object literal `{ name }` reads the word; only a method does not.
    starts && (within == Open::Class || next == "(")
}

/// The first refused word of the code, as `line N: word`.
pub(crate) fn check(code: &str) -> Option<String> {
    let source = tokens(code);
    let text = |i: usize| source.get(i).map_or("", |(t, _)| t.text);
    for (i, (token, _)) in source.iter().enumerate() {
        if token.kind != Kind::Word || !REFUSED.contains(&token.text) {
            continue;
        }
        let before = i.checked_sub(1).map_or("", text);
        let next = text(i + 1);
        // `row.URL`, `row?.URL` and `{ URL: 1 }` only name a property.
        if matches!(before, "." | "?.")
            || (next == ":" && matches!(before, "{" | ","))
            || member_name(&source, i)
        {
            continue;
        }
        let mut name = token.text.to_owned();
        if name == "kernel" {
            let member = text(i + 2);
            if next == "." {
                if matches!(member, "actions" | "events" | "hooks") {
                    continue;
                }
                name = format!("kernel.{member}");
            }
        }
        let before = &code[..token.start];
        let line = 1 + before.matches('\n').count() + before.matches('\r').count()
            - before.matches("\r\n").count();
        return Some(format!("line {line}: {name}"));
    }
    None
}
