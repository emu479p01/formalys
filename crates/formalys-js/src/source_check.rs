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
    Class {
        /// The body of a class expression: a value once it closes.
        value: bool,
    },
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
    /// Each `class` read here whose body has not opened yet, the latest last:
    /// whether it is an expression.
    classes: Vec<bool>,
    /// The same for the `function` of an expression.
    function: bool,
}

fn frame(open: Open) -> Frame {
    Frame {
        open,
        ternaries: 0,
        classes: Vec::new(),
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

/// Whether a `function` or `class` read after these tokens is an expression and not a
/// declaration of its own.
fn expression_follows(last: &Last<'_>, mut newline: bool) -> bool {
    let mut skip = 0;
    // `async` belongs to the function when both are on one line.
    if let Some((token, _)) = last[0]
        && !newline
        && token.text == "async"
    {
        skip = 1;
        newline = token.newline;
    }
    let Some((previous, within)) = last[skip] else {
        return false;
    };
    match previous.kind {
        Kind::Value => false,
        Kind::Word => {
            // `for (x of ...)`: directly in the head, `of` after the binding is the
            // keyword. Elsewhere it may be a name that ends its line.
            let of = previous.text == "of"
                && within == Open::Paren { condition: true }
                && last[skip + 1].is_some_and(|(t, _)| t.kind == Kind::Word || t.operand);
            (of || BEFORE_VALUE.contains(&previous.text))
                && !(newline && matches!(previous.text, "return" | "yield"))
                && !last[skip + 1].is_some_and(|(t, _)| matches!(t.text, "." | "?."))
        }
        Kind::Punct => match previous.text {
            ";" | "{" | "}" | ")" | "]" | "++" | "--" => false,
            // A label or `case` starts a statement; a value otherwise.
            ":" => previous.ternary || !matches!(within, Open::Block | Open::Function),
            _ => true,
        },
    }
}

/// The last three tokens, the latest first.
type Last<'a> = [Option<(Token<'a>, Open)>; 3];

/// Reads the tokens of the code one at a time, without comments and the literal
/// text of templates. Each comes with the bracket it sits in. It keeps the open
/// brackets and the last three tokens, however long the code is.
struct Tokens<'a> {
    code: &'a str,
    at: usize,
    stack: Vec<Frame>,
    last: Last<'a>,
}

fn tokens(code: &str) -> Tokens<'_> {
    Tokens {
        code,
        at: 0,
        stack: vec![frame(Open::Block)],
        last: [None; 3],
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = (Token<'a>, Open);

    fn next(&mut self) -> Option<Self::Item> {
        let Tokens {
            code,
            ref mut at,
            ref mut stack,
            ref mut last,
        } = *self;
        let mut newline = false;
        while *at < code.len() {
            let rest = &code[*at..];
            let c = rest.chars().next().expect("not at the end");
            if space(c) {
                newline |= matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
                *at += c.len_utf8();
            } else if rest.starts_with("//") {
                *at += rest.find(['\n', '\r']).unwrap_or(rest.len());
            } else if let Some(comment) = rest.strip_prefix("/*") {
                let length = comment.find("*/").map_or(rest.len(), |end| end + 4);
                newline |= rest[..length].contains(['\n', '\r']);
                *at += length;
            } else {
                break;
            }
        }
        if *at >= code.len() {
            return None;
        }
        let rest = &code[*at..];
        let c = rest.chars().next().expect("not at the end");
        let previous = last[0].map(|(t, _)| t);
        let before = previous.map_or("", |t| t.text);
        // `of` and the other keywords are property names after a dot.
        let keyword = previous.is_some_and(|t| t.kind == Kind::Word)
            && !last[1].is_some_and(|(t, _)| matches!(t.text, "." | "?."));
        let inside = stack.last().expect("the outer block").open;
        let mut kind = Kind::Punct;
        let mut operand = false;
        let mut ternary = false;
        // The `extends` of a class: elsewhere it is only a name.
        let mut heritage = false;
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
            // The keyword follows `class` or the class's name, and reads as
            // punctuation.
            let class = |i: usize| last[i].is_some_and(|(t, _)| t.text == "class");
            if word == "extends"
                && !matches!(before, "." | "?.")
                && !stack.last().expect("the outer block").classes.is_empty()
                && (class(0) || class(1))
            {
                heritage = true;
                kind = Kind::Punct;
                operand = false;
            }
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
                        || (before == "await" && last[1].is_some_and(|(t, _)| t.text == "for")),
                })),
                "[" => stack.push(frame(Open::Bracket)),
                "{" => {
                    let top = stack.last_mut().expect("the outer block");
                    // `extends {` starts the object that is extended.
                    let extended =
                        previous.is_some_and(|t| t.kind == Kind::Punct) && before == "extends";
                    let open = if before == ")" && std::mem::take(&mut top.function) {
                        Open::Function
                    } else if let Some(value) = (!extended).then(|| top.classes.pop()).flatten() {
                        Open::Class { value }
                    } else if match previous {
                        None => false,
                        Some(t) if t.kind == Kind::Word => {
                            keyword && (BEFORE_VALUE.contains(&before) || before == "of")
                        }
                        Some(t) if t.kind == Kind::Value => false,
                        Some(_) if matches!(before, ")" | "]" | "{" | "}" | ";" | "=>") => false,
                        // A label or `case` opens a block; a value otherwise.
                        Some(_) if before == ":" => last[0].is_some_and(|(t, within)| {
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
                        Some(Open::Block) => false,
                        Some(Open::Class { value }) => value,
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
            start: *at,
            newline,
            operand,
            ternary,
        };
        let property = matches!(before, "." | "?.");
        // `class` with no name, `extends` or body after it is a member's name.
        if keyword && before == "class" && kind != Kind::Word && token.text != "{" && !heritage {
            let outer = usize::from(matches!(token.text, "(" | "["));
            let at = stack.len() - 1 - outer;
            stack[at].classes.pop();
        }
        // Where a member of a class body starts, `class` can only be its name.
        // The same holds after a field without a value that is named like a keyword:
        // the name began a member itself.
        let bare_field = newline
            && previous.is_some_and(|name| {
                name.kind == Kind::Word
                    && last[1].is_some_and(|(t, _)| {
                        // After a value, also one that a `}` closes, `in` and
                        // `instanceof` go on with it.
                        let operator = t.operand && matches!(name.text, "in" | "instanceof");
                        matches!(t.text, "{" | ";" | "static")
                            || (t.text == "}" && !operator)
                            || (name.newline && t.operand && !operator)
                    })
            });
        let member = matches!(inside, Open::Class { .. })
            && (matches!(before, "{" | "}" | ";" | "static")
                || (newline && previous.is_some_and(|t| t.operand))
                || bare_field);
        if kind == Kind::Word && token.text == "class" && !property && !member {
            let value = expression_follows(last, newline);
            stack
                .last_mut()
                .expect("the outer block")
                .classes
                .push(value);
        } else if kind == Kind::Word && token.text == "function" && !property {
            stack.last_mut().expect("the outer block").function = expression_follows(last, newline);
        } else if token.text == ":" {
            // `{ function: 1 }` opens no function.
            stack.last_mut().expect("the outer block").function = false;
        }
        // The bracket a token sits in: the outer one for an opening or closing one.
        let within = match token.text {
            "(" | "[" | "{" => inside,
            ")" | "]" | "}" => stack.last().expect("the outer block").open,
            _ => inside,
        };
        last.rotate_right(1);
        last[0] = Some((token, within));
        *at += length;
        Some((token, within))
    }
}

/// The words that may stand before the name of a method.
fn modifier(text: &str) -> bool {
    matches!(text, "get" | "set" | "static" | "async" | "*")
}

/// Where a member that could end at a token begins: the token before it and its
/// `get`, `set`, `static`, `async` and `*`, and whether a line starts it.
#[derive(Clone, Copy)]
struct Start<'a> {
    after: Option<Token<'a>>,
    newline: bool,
}

/// Whether this word names a member of an object literal or class.
fn member_name(token: Token<'_>, within: Open, start: Start<'_>, next: &str) -> bool {
    if !matches!(within, Open::Object | Open::Class { .. }) {
        return false;
    }
    let starts = match start.after {
        None => false,
        Some(p) if within == Open::Object => matches!(p.text, "{" | ","),
        // A class member ends with `;`, a `}` or its line.
        Some(p) => {
            matches!(p.text, "{" | "}" | ";") || ((start.newline || token.newline) && p.operand)
        }
    };
    // In an object literal `{ name }` reads the word; only a method does not.
    starts && (matches!(within, Open::Class { .. }) || next == "(")
}

/// The first refused word of the code, as `line N: word`.
pub(crate) fn check(code: &str) -> Option<String> {
    let mut source = tokens(code);
    // The token at hand and the two after it.
    let mut ahead = [source.next(), source.next(), source.next()];
    let mut previous: Option<Token<'_>> = None;
    // Set while the tokens before this one are modifiers.
    let mut modified: Option<Start<'_>> = None;
    while let Some((token, within)) = ahead[0] {
        let before = previous.map_or("", |t| t.text);
        let text = |i: usize| ahead[i].map_or("", |(t, _)| t.text);
        let next = text(1);
        let start = modified.unwrap_or(Start {
            after: previous,
            newline: token.newline,
        });
        if token.kind == Kind::Word
            && REFUSED.contains(&token.text)
            // `row.URL`, `row?.URL` and `{ URL: 1 }` only name a property.
            && !matches!(before, "." | "?.")
            && !(next == ":" && matches!(before, "{" | ","))
            && !member_name(token, within, start, next)
        {
            let mut name = Some(token.text.to_owned());
            if token.text == "kernel" && next == "." {
                let member = text(2);
                name = (!matches!(member, "actions" | "events" | "hooks"))
                    .then(|| format!("kernel.{member}"));
            }
            if let Some(name) = name {
                let before = &code[..token.start];
                let line = 1 + before.matches('\n').count() + before.matches('\r').count()
                    - before.matches("\r\n").count();
                return Some(format!("line {line}: {name}"));
            }
        }
        modified = modifier(token.text).then_some(start);
        previous = Some(token);
        ahead = [ahead[1], ahead[2], source.next()];
    }
    None
}
