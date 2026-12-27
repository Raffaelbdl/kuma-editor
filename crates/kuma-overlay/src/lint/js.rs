//! What each byte of an overlay's script is: enough of JavaScript's grammar to tell code from text.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Code,
    /// A quoted string or a regular expression.
    Str,
    /// Inside a template literal, the code of its `${…}` included.
    Tmpl,
    Comment,
}

/// `js` with its comments blanked.
pub(super) fn strip_comments(js: &str) -> String {
    let kind = kinds(js);
    js.char_indices().map(|(i, c)| if kind[i] == Kind::Comment { ' ' } else { c }).collect()
}

pub(super) fn kinds(src: &str) -> Vec<Kind> {
    // A stack, since a template's `${…}` is code that may open templates of its own.
    enum Frame {
        Code { depth: usize },
        Tmpl,
    }
    let b = src.as_bytes();
    let n = b.len();
    let mut kind = vec![Kind::Code; n];
    let mut stack = vec![Frame::Code { depth: 0 }];
    let mut i = 0;
    // Where the code before `i` ends, spaces and comments aside.
    let mut code_end = 0;
    while i < n {
        let from = i;
        let in_template = stack.len() > 1;
        let mut what = Kind::Code;
        match stack.last_mut().expect("the bottom frame is never popped") {
            Frame::Code { depth } => match b[i] {
                q @ (b'"' | b'\'') => {
                    what = Kind::Str;
                    i += 1;
                    while i < n && b[i] != q && b[i] != b'\n' {
                        i += if b[i] == b'\\' { 2 } else { 1 };
                    }
                    i += 1;
                }
                b'/' if b.get(i + 1) == Some(&b'/') => {
                    what = Kind::Comment;
                    i = src[i..].find('\n').map_or(n, |k| i + k);
                }
                b'/' if b.get(i + 1) == Some(&b'*') => {
                    what = Kind::Comment;
                    i = src[i + 2..].find("*/").map_or(n, |k| i + 2 + k + 2);
                }
                b'/' if !ends_a_value(&src[..code_end]) => match regex_len(&b[i..]) {
                    Some(len) => {
                        what = Kind::Str;
                        i += len;
                    }
                    None => i += 1,
                },
                b'`' => {
                    stack.push(Frame::Tmpl);
                    i += 1;
                }
                b'{' => {
                    *depth += 1;
                    i += 1;
                }
                b'}' if *depth > 0 => {
                    *depth -= 1;
                    i += 1;
                }
                b'}' if in_template => {
                    stack.pop();
                    i += 1;
                }
                _ => i += 1,
            },
            Frame::Tmpl => match b[i] {
                b'\\' => i += 2,
                b'`' => {
                    stack.pop();
                    i += 1;
                }
                b'$' if b.get(i + 1) == Some(&b'{') => {
                    stack.push(Frame::Code { depth: 0 });
                    i += 2;
                }
                _ => i += 1,
            },
        }
        i = i.min(n);
        if what != Kind::Comment {
            if !b[from].is_ascii_whitespace() {
                code_end = i;
            }
            if in_template || stack.len() > 1 {
                what = Kind::Tmpl;
            }
        }
        kind[from..i].fill(what);
    }
    kind
}

/// Whether `code` ends in a value, which a `/` divides; after anything else it opens a regular
/// expression.
fn ends_a_value(code: &str) -> bool {
    let word = &code[code.bytes().rposition(|c| !is_ident(c) && c.is_ascii()).map_or(0, |i| i + 1)..];
    if word.is_empty() {
        // A `/` ending what came before closed a regular expression of its own.
        return code.ends_with([')', ']', '"', '\'', '`', '/']) || code.ends_with("++") || code.ends_with("--");
    }
    !matches!(word, "return" | "typeof" | "case" | "in" | "of" | "do" | "else" | "void" | "delete" | "throw" | "new" | "instanceof" | "yield" | "await")
}

/// The length of the regular expression `b` opens with, flags aside; `None` when its line ends first.
fn regex_len(b: &[u8]) -> Option<usize> {
    let (mut i, mut class) = (1, false);
    loop {
        match *b.get(i)? {
            b'\n' => return None,
            b'\\' => i += 1,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return Some(i + 1),
            _ => {}
        }
        i += 1;
    }
}

pub(super) fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$'
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A comment goes; what only looks like one, or like the start of a string, stays.
    #[test]
    fn only_comments_are_blanked() {
        for (js, kept) in [
            (r#"s.replace(/"/g, ''); // gone"#, r#"s.replace(/"/g, '');"#),
            (r"x = /[/'*]+\//; /* gone */ y", r"x = /[/'*]+\//;            y"),
            ("return /'/.test(s) // gone", "return /'/.test(s)"),
            ("a = b / c; // it's gone", "a = b / c;"),
            ("a = f(x) / 2 + i++ / 2; // it's gone", "a = f(x) / 2 + i++ / 2;"),
            ("a = `${`'${b /* gone */}`} // kept`; // gone", "a = `${`'${b           }`} // kept`;"),
            (r#"u = "https://x/*"; // gone"#, r#"u = "https://x/*";"#),
            ("é = 'é\\é'; // gône", "é = 'é\\é';"),
            ("a /* never closed", "a"),
        ] {
            assert_eq!(strip_comments(js).trim_end(), kept, "{js}");
        }
    }
}
