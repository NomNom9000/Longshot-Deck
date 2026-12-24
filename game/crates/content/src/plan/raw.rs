//! Where each value of a JSON text is: the outputs copy a declaration's values as the mod wrote them (a number as
//! `3.50`, a list with its own spacing), as the C did with its reader's byte offsets. [`crate::json`] gives values, not
//! offsets, so this scans the same text once more for each value's span; the text was read by [`crate::json::parse`]
//! already, so the scan trusts its shape and only finds where each value starts and ends.
//!
//! The span tree has the shape of the [`Json`] tree read from the same text, child for child, so a value is found by
//! walking both together until the walk reaches it (by address: the value is one of that tree's own).

use crate::json::Json;

/// One value's place in the text, `[start, end)`, and its children's (an array's values, an object's values).
#[derive(Debug, Clone, Default)]
pub(super) struct Span {
    start: usize,
    end: usize,
    children: Vec<Span>,
}

/// The spans of the one value of `text` (a byte order mark and white space before it skipped), `None` when it is not
/// JSON this scan follows (a text [`crate::json::parse`] took always is).
pub(super) fn spans(text: &[u8]) -> Option<Span> {
    let mut i = if text.starts_with(b"\xEF\xBB\xBF") { 3 } else { 0 };
    value(text, &mut i)
}

fn space(b: &[u8], i: &mut usize) {
    while b.get(*i).is_some_and(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n')) {
        *i += 1;
    }
}

fn string(b: &[u8], i: &mut usize) -> Option<()> {
    if b.get(*i) != Some(&b'"') {
        return None;
    }
    *i += 1;
    loop {
        match *b.get(*i)? {
            b'"' => {
                *i += 1;
                return Some(());
            }
            b'\\' => *i += 2,
            _ => *i += 1,
        }
    }
}

fn value(b: &[u8], i: &mut usize) -> Option<Span> {
    space(b, i);
    let start = *i;
    let mut children = Vec::new();
    match *b.get(*i)? {
        open @ (b'{' | b'[') => {
            let close = if open == b'{' { b'}' } else { b']' };
            *i += 1;
            space(b, i);
            if b.get(*i) == Some(&close) {
                *i += 1;
            } else {
                loop {
                    if open == b'{' {
                        space(b, i);
                        string(b, i)?;
                        space(b, i);
                        if b.get(*i) != Some(&b':') {
                            return None;
                        }
                        *i += 1;
                    }
                    children.push(value(b, i)?);
                    space(b, i);
                    match *b.get(*i)? {
                        b',' => *i += 1,
                        c if c == close => {
                            *i += 1;
                            break;
                        }
                        _ => return None,
                    }
                }
            }
        }
        b'"' => string(b, i)?,
        _ => {
            // (a number, true, false or null)
            while b.get(*i).is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'+' | b'.')) {
                *i += 1;
            }
            if *i == start {
                return None;
            }
        }
    }
    Some(Span { start, end: *i, children })
}

/// A JSON text, the tree read from it and its spans: where a declaration's values are copied from.
#[derive(Clone, Copy)]
pub(super) struct Src<'a> {
    pub(super) text: &'a str,
    pub(super) json: &'a Json,
    pub(super) spans: &'a Span,
}

impl<'a> Src<'a> {
    /// The text of `v` (a value of `json`) as written; `null` for a value that is not one of its own (never asked).
    pub(super) fn raw(&self, v: &Json) -> &'a str {
        find(self.text, self.json, self.spans, v).unwrap_or("null")
    }
}

/// The span of `target`, one of `json`'s own values (not one deeper): found without a walk of what the others hold.
pub(super) fn child<'s>(json: &Json, span: &'s Span, target: &Json) -> Option<&'s Span> {
    let at = match json {
        Json::Array(v) => v.iter().position(|j| std::ptr::eq(j, target)),
        Json::Object(m) => m.iter().position(|(_, j)| std::ptr::eq(j, target)),
        _ => None,
    };
    span.children.get(at?)
}

impl Span {
    /// Its `i`-th value's.
    pub(super) fn at(&self, i: usize) -> Option<&Span> {
        self.children.get(i)
    }

    /// Its bytes in `text`, the text it was read from.
    pub(super) fn of<'t>(&self, text: &'t [u8]) -> Option<&'t [u8]> {
        text.get(self.start..self.end)
    }
}

/// The text of `target` as `text` wrote it.
pub(super) fn find<'t>(text: &'t str, root: &Json, span: &Span, target: &Json) -> Option<&'t str> {
    let s = locate(root, span, target)?;
    text.get(s.start..s.end)
}

fn locate<'s>(json: &Json, span: &'s Span, target: &Json) -> Option<&'s Span> {
    if std::ptr::eq(json, target) {
        return Some(span);
    }
    let kids: Vec<&Json> = match json {
        Json::Array(v) => v.iter().collect(),
        Json::Object(m) => m.iter().map(|(_, v)| v).collect(),
        _ => return None,
    };
    kids.into_iter().zip(&span.children).find_map(|(j, s)| locate(j, s, target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_each_value_as_written() {
        let text = "\u{feff} { \"a\" : [ 1.50 , {\"b\":\"x\\\"}\"} ] , \"c\":true,\"d\": {} }";
        let root = crate::json::parse(text.as_bytes()).unwrap();
        let sp = spans(text.as_bytes()).unwrap();
        let a = root.get("a").unwrap();
        assert_eq!(find(text, &root, &sp, a), Some("[ 1.50 , {\"b\":\"x\\\"}\"} ]"));
        assert_eq!(find(text, &root, &sp, &a.as_array().unwrap()[0]), Some("1.50"));
        assert_eq!(find(text, &root, &sp, root.get("c").unwrap()), Some("true"));
        assert_eq!(find(text, &root, &sp, root.get("d").unwrap()), Some("{}"));
        let list = child(&root, &sp, a).expect("a value of its own");
        assert_eq!(list.at(1).and_then(|s| s.of(text.as_bytes())), Some(&b"{\"b\":\"x\\\"}\"}"[..]));
        assert!(child(&root, &sp, &a.as_array().unwrap()[0]).is_none(), "one deeper");
        let other = Json::Null;
        assert_eq!(find(text, &root, &sp, &other), None, "a value of another tree");
    }
}
