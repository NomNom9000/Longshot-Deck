//! JSON as mods write it: the tree of a file a mod brings (patches, the content stage's plan and declarations,
//! behaviour-tree changes), read by [`strict_json`]'s rules for them ([`strict_json::Rules::CONTENT`]), and a small
//! writer for the files this crate makes.

use std::fmt::{self, Write as _};

use strict_json::{JsonError, Kind, Node, Rules};

/// A JSON value. An object keeps its members in the text's order, each key once.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number, always finite.
    Number(f64),
    /// A string, never holding a NUL.
    String(String),
    /// An array.
    Array(Vec<Json>),
    /// An object: its keys and values in their order.
    Object(Vec<(String, Json)>),
}

/// The text's value, by [`Rules::CONTENT`].
pub fn parse(text: &[u8]) -> Result<Json, JsonError> {
    parse_with_members(text, strict_json::MEMBERS)
}

/// The most bytes a saved plan is read back from (the loader keeps one up to this).
pub const PLAN_MAX: usize = 16 << 20;

/// A saved plan's text read: [`parse_with_members`] with a plan's size, not a content file's 1 MiB.
pub fn parse_plan(text: &[u8], members: usize) -> Result<Json, JsonError> {
    strict_json::parse_bytes(text, Rules { members: Some(members), max_bytes: Some(PLAN_MAX), ..Rules::CONTENT })
        .map(Json::from)
}

/// [`parse`] with another cap of values in one array or object than [`strict_json::MEMBERS`].
pub fn parse_with_members(text: &[u8], members: usize) -> Result<Json, JsonError> {
    strict_json::parse_bytes(text, Rules { members: Some(members), ..Rules::CONTENT }).map(Json::from)
}

impl From<Node> for Json {
    fn from(n: Node) -> Json {
        match n.kind {
            Kind::Null => Json::Null,
            Kind::Bool(b) => Json::Bool(b),
            Kind::Number(v) => Json::Number(v),
            Kind::String(t) => Json::String(t),
            Kind::Array(v) => Json::Array(v.into_iter().map(Json::from).collect()),
            Kind::Object(m) => Json::Object(m.into_iter().map(|(k, v)| (k, Json::from(v))).collect()),
        }
    }
}

impl Json {
    /// An object's value of `key`, `None` for another key or a value that is no object.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Json> {
        self.as_object()?.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    /// A string's text.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        if let Json::String(s) = self { Some(s) } else { None }
    }
    /// A number's value.
    #[must_use]
    pub fn as_f64(&self) -> Option<f64> {
        if let Json::Number(n) = self { Some(*n) } else { None }
    }
    /// A bool's value.
    #[must_use]
    pub fn as_bool(&self) -> Option<bool> {
        if let Json::Bool(b) = self { Some(*b) } else { None }
    }
    /// An array's values.
    #[must_use]
    pub fn as_array(&self) -> Option<&[Json]> {
        if let Json::Array(v) = self { Some(v) } else { None }
    }
    /// An object's members, in their order.
    #[must_use]
    pub fn as_object(&self) -> Option<&[(String, Json)]> {
        if let Json::Object(v) = self { Some(v) } else { None }
    }
    /// Whether it is `null`.
    #[must_use]
    pub fn is_null(&self) -> bool {
        matches!(self, Json::Null)
    }
    /// The number when it is a whole number that fits an `i64` exactly (within 2^53 of 0).
    #[must_use]
    pub fn as_whole(&self) -> Option<i64> {
        let n = self.as_f64()?;
        (n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0).then_some(n as i64)
    }
    /// The value as compact JSON text.
    #[must_use]
    pub fn to_text(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for Json {
    /// Compact JSON: no white space, members in their order; a whole number within 2^53 as an integer, another
    /// number as serde_json writes a double (the shortest text that reads back as the same double).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Json::Null => f.write_str("null"),
            Json::Bool(b) => f.write_str(if *b { "true" } else { "false" }),
            Json::Number(n) => write_number(f, *n),
            Json::String(s) => write_string(f, s),
            Json::Array(v) => {
                f.write_char('[')?;
                for (i, x) in v.iter().enumerate() {
                    if i > 0 {
                        f.write_char(',')?;
                    }
                    write!(f, "{x}")?;
                }
                f.write_char(']')
            }
            Json::Object(v) => {
                f.write_char('{')?;
                for (i, (k, x)) in v.iter().enumerate() {
                    if i > 0 {
                        f.write_char(',')?;
                    }
                    write_string(f, k)?;
                    write!(f, ":{x}")?;
                }
                f.write_char('}')
            }
        }
    }
}

/// A number as JSON text: see [`Json`]'s `Display`. A number that is not finite is written `null`, as JSON has none.
pub fn write_number(out: &mut impl fmt::Write, n: f64) -> fmt::Result {
    if !n.is_finite() {
        return out.write_str("null");
    }
    if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 {
        return write!(out, "{}", n as i64);
    }
    match serde_json::Number::from_f64(n) {
        Some(x) => write!(out, "{x}"),
        None => out.write_str("null"),
    }
}

/// A string as a JSON string, as [`Escapes::Short`] writes it.
pub fn write_string(out: &mut impl fmt::Write, s: &str) -> fmt::Result {
    out.write_str(&string(s.as_bytes(), Escapes::Short))
}

/// How a string is written as JSON beyond `"` and `\\` escaped and a control character as `\u00xx`: each writer of
/// the C's had its own, and files and caches are made of what they write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Escapes {
    /// The line break, return, tab, backspace and form feed as `\n`, `\r`, `\t`, `\b`, `\f` ([`Json`]'s text).
    Short,
    /// The line break alone as `\n` (the content stage's plan writer).
    LineBreak,
    /// No short form, and each byte that does not start a UTF-8 sequence as the escape `\ufffd` (the C's `put_str`,
    /// `content.read`'s answers). The others keep such a byte as it is.
    Unicode,
}

/// `s` as a JSON string written `e`'s way, put after `out`.
pub fn put_string(out: &mut Vec<u8>, s: &[u8], e: Escapes) {
    out.push(b'"');
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        let short = match c {
            b'\n' if e != Escapes::Unicode => Some(b'n'),
            b'\r' if e == Escapes::Short => Some(b'r'),
            b'\t' if e == Escapes::Short => Some(b't'),
            0x08 if e == Escapes::Short => Some(b'b'),
            0x0c if e == Escapes::Short => Some(b'f'),
            b'"' | b'\\' => Some(c),
            _ => None,
        };
        if let Some(x) = short {
            out.extend_from_slice(&[b'\\', x]);
        } else if c < 0x20 {
            out.extend_from_slice(format!("\\u{c:04x}").as_bytes());
        } else if c >= 0x80 && e == Escapes::Unicode {
            match crate::bin::utf8_at(&s[i..]) {
                Some((k, _)) => {
                    out.extend_from_slice(&s[i..i + k]);
                    i += k;
                    continue;
                }
                None => out.extend_from_slice(b"\\ufffd"),
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    out.push(b'"');
}

/// [`put_string`] as text: a byte that does not start a UTF-8 sequence, which [`Escapes::Unicode`] alone escapes, made
/// U+FFFD.
#[must_use]
pub fn string(s: &[u8], e: Escapes) -> String {
    let mut out = Vec::with_capacity(s.len() + 2);
    put_string(&mut out, s, e);
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// A number as C's `%.<digits>g` writes it: `digits` significant digits, trailing zeros dropped, the exponent form
/// (`e+05`, at least two digits) when the exponent is below -4 or at least `digits`. `v` is finite.
pub(crate) fn fmt_g(v: f64, digits: usize) -> String {
    let e = format!("{:.*e}", digits - 1, v);
    let (mant, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let x: i32 = exp.parse().unwrap_or(0);
    let trim = |s: &str| -> String {
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s.to_owned() }
    };
    if x < -4 || x >= digits as i32 {
        format!("{}e{}{:02}", trim(mant), if x < 0 { '-' } else { '+' }, x.unsigned_abs())
    } else {
        trim(&format!("{:.*}", (digits as i32 - 1 - x) as usize, v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nested(depth: usize) -> String {
        "[".repeat(depth) + &"]".repeat(depth)
    }

    #[test]
    fn reads_values_in_order() {
        let v = parse(r#"{"b": [1, 2.5, -3e2], "a": "xé😀", "c": null, "d": true}"#.as_bytes()).unwrap();
        let o = v.as_object().unwrap();
        assert_eq!(o.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["b", "a", "c", "d"]);
        assert_eq!(v.get("b").unwrap().as_array().unwrap()[2], Json::Number(-300.0));
        assert_eq!(v.get("a").unwrap().as_str(), Some("x\u{e9}\u{1F600}"));
        assert!(v.get("c").unwrap().is_null());
        assert_eq!(v.get("d").unwrap().as_bool(), Some(true));
    }

    #[test]
    fn takes_a_byte_order_mark() {
        assert_eq!(parse(b"\xEF\xBB\xBF 1 ").unwrap(), Json::Number(1.0));
    }

    /// What `text` is refused for.
    fn why(text: &[u8]) -> String {
        parse(text).unwrap_err().what
    }

    #[test]
    fn refuses_a_key_twice() {
        assert_eq!(why(br#"{"a": 1, "b": 2, "a": 3}"#), "the key \"a\" twice in one object");
    }

    #[test]
    fn refuses_nul_and_lone_surrogates() {
        assert_eq!(why(br#""a\u0000b""#), "\\u0000 in a string");
        assert_eq!(why(br#"{"a\u0000": 1}"#), "\\u0000 in a string");
        assert_eq!(why(br#""\ud800""#), "a lone surrogate");
        assert_eq!(why(br#""\udc00""#), "a lone surrogate");
        assert_eq!(why(b"\"\xff\""), "text that is not UTF-8");
        assert_eq!(why(b"\"a\nb\""), "a control character in a string");
    }

    #[test]
    fn keeps_the_depth_limit() {
        assert!(parse(nested(strict_json::DEPTH).as_bytes()).is_ok());
        assert_eq!(why(nested(strict_json::DEPTH + 1).as_bytes()), "nested deeper than 64");
    }

    #[test]
    fn keeps_the_members_limit() {
        let three = b"[1,2,3]";
        assert!(parse_with_members(three, 3).is_ok());
        assert_eq!(parse_with_members(three, 2).unwrap_err().what, "more than 2 values in one array");
        assert_eq!(parse_with_members(br#"{"a":1,"b":2}"#, 1).unwrap_err().what, "more than 1 values in one object");
    }

    #[test]
    fn takes_a_number_of_any_length() {
        let long = format!("1{}", "0".repeat(70));
        assert_eq!(parse(long.as_bytes()).unwrap(), Json::Number(1e70));
    }

    #[test]
    fn refuses_text_after_the_value_and_says_where() {
        let e = parse(b"{}\n  x").unwrap_err();
        assert_eq!((e.what.as_str(), e.line, e.column), ("text after the value", 2, 3), "{e}");
        assert!(parse(b"").is_err());
        assert!(parse(b"01").is_err());
        assert!(parse(b"1.").is_err());
        assert_eq!(why(b"1e999"), "a number too large");
    }

    #[test]
    fn writes_strings_each_writers_way() {
        let s = b"q\"\\\n\r\t\x08\x0c\x01\xc3\xa9\xff";
        assert_eq!(string(s, Escapes::Short), concat!(r#""q\"\\\n\r\t\b\f\u0001é"#, "\u{fffd}\""));
        assert_eq!(string(s, Escapes::LineBreak), concat!(r#""q\"\\\n\u000d\u0009\u0008\u000c\u0001é"#, "\u{fffd}\""));
        assert_eq!(string(s, Escapes::Unicode), r#""q\"\\\u000a\u000d\u0009\u0008\u000c\u0001é\ufffd""#);
    }

    #[test]
    fn writes_back_what_it_read() {
        // (1e300 is past 2^53, so it is written as serde_json writes a double: "1e+300", as JavaScript's JSON.stringify)
        let text = r#"{"a":[1,2.5,-0.125,1e+300],"b":"q\"\\\n\u0001é","c":{},"d":[],"e":null,"f":false}"#;
        let v = parse(text.as_bytes()).unwrap();
        assert_eq!(v.to_text(), text);
        assert_eq!(parse(v.to_text().as_bytes()).unwrap(), v);
    }
}
