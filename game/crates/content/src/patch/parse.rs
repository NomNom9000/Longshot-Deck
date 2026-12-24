//! Reading a patch file: its object's keys, its kind, and each op by its kind's rules (`host/mod_patch.c`'s
//! `mod_patch_parse` and the `read_*_op` functions). Every message is the C's.

use std::sync::Arc;

use strict_json::JsonError;

use super::value::{self, Value};
use super::{
    FLAG_TEXT, FLAG_VALUES, FlagKind, KEY_MAX, MAX, OPS, OpKind, PARTS, Patch, PatchError, PatchKind, PatchOp, Select,
};
use super::{flag_hash, name_ok, relative};
use crate::byml::kind;

/// What an op's reader refuses with: the message, which the caller puts after "op N: ".
type Why = String;

/// The first `max` bytes of `s` (cut back to a character's start), as the C's `%.Ns` showed a name.
fn cut(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// The types `"type"` may name.
pub(super) const TYPES: [(&str, u8); 9] = [
    ("bool", kind::BOOL),
    ("int", kind::INT),
    ("uint", kind::UINT),
    ("float", kind::FLOAT),
    ("int64", kind::INT64),
    ("uint64", kind::UINT64),
    ("double", kind::DOUBLE),
    ("string", kind::STRING),
    ("null", kind::NULL),
];
const TYPE_LIST: &str = "bool, int, uint, float, int64, uint64, double, string, null";

/// A key the file or an op may have beside its own: `"description"` and any starting with `$`.
fn allowed(key: &str, known: &[&str]) -> bool {
    key.starts_with('$') || key == "description" || known.contains(&key)
}

/// An object's members, or the C's refusal of an op that is not one.
fn members(o: &Value) -> Result<&[(String, Value)], Why> {
    match o {
        Value::Obj(m) => Ok(m),
        _ => Err("an op is not an object".to_owned()),
    }
}

/// Every key of an op one of `known` (or allowed beside them).
fn keys_only(o: &Value, known: &[&str], list: &str) -> Result<(), Why> {
    for (k, _) in members(o)? {
        if !allowed(k, known) {
            return Err(format!("an op has the key \"{}\", which is not one of {list}", cut(k, 60)));
        }
    }
    Ok(())
}

/// A path's parts, unescaped as a JSON pointer's.
pub(super) fn split_path(path: &str) -> Result<Vec<String>, Why> {
    let p = path.strip_prefix('/').unwrap_or(path);
    if p.is_empty() {
        return Err("an op's path is empty (the document's root cannot be set, added or removed)".to_owned());
    }
    let shown = cut(path, 80);
    let pieces: Vec<&str> = p.split('/').collect();
    let mut parts = Vec::with_capacity(pieces.len());
    for (i, piece) in pieces.iter().enumerate() {
        if piece.is_empty() {
            // (the last piece empty: the path ends with '/')
            return Err(if i + 1 == pieces.len() {
                format!("the path \"{shown}\" ends with '/'")
            } else {
                format!("the path \"{shown}\" has an empty part")
            });
        }
        if parts.len() == PARTS {
            return Err(format!("the path \"{shown}\" has more than {PARTS} parts"));
        }
        let mut part = String::with_capacity(piece.len());
        let mut chars = piece.chars();
        while let Some(c) = chars.next() {
            if c != '~' {
                part.push(c);
                continue;
            }
            match chars.next() {
                Some('0') => part.push('~'),
                Some('1') => part.push('/'),
                _ => return Err(format!("the path \"{shown}\" has a '~' that is not ~0 or ~1")),
            }
        }
        parts.push(part);
    }
    Ok(parts)
}

/// A keyed op's parts and path: the key (one part), then `sub`'s parts; the path's text the key escaped as a JSON
/// pointer's part, then "/" and `sub` as written (without a leading '/').
fn key_path(op: &mut PatchOp, key: &str, sub: Option<&str>) -> Result<(), Why> {
    let inner = match sub {
        Some(s) => split_path(s)?,
        None => Vec::new(),
    };
    let mut path = key.replace('~', "~0").replace('/', "~1");
    if let Some(s) = sub {
        path.push('/');
        path.push_str(s.strip_prefix('/').unwrap_or(s));
    }
    op.parts = std::iter::once(key.to_owned()).chain(inner).collect();
    op.path = path;
    op.key = Some(key.to_owned());
    Ok(())
}

fn new_op(op: OpKind) -> PatchOp {
    PatchOp {
        op,
        path: String::new(),
        parts: Vec::new(),
        value: None,
        value_type: None,
        flag: None,
        key: None,
        hash: 0,
        rail: None,
        link: None,
        from: None,
        select: None,
        relative: None,
        raw: None,
        sounds: None,
    }
}

fn set_value(op: &mut PatchOp, v: &Value) {
    op.value = Some(v.to_json());
    op.raw = Some(Arc::new(v.clone()));
}

/// `v` as a relative change, when it is an object with `"$add"`, `"$mul"` or `"$atLeast"`: then it is one of them, a
/// number.
fn relative_in(v: &Value) -> Result<Option<super::Relative>, Why> {
    let Value::Obj(m) = v else { return Ok(None) };
    if !m.iter().any(|(k, _)| matches!(k.as_str(), "$add" | "$mul" | "$atLeast")) {
        return Ok(None);
    }
    relative(v).map(Some).ok_or_else(|| {
        "a relative value is {\"$add\": n}, {\"$mul\": n} or {\"$atLeast\": n}, one of them, n a number".to_owned()
    })
}

/// A copy's `"set"` (a rows add's or a keys add's that copies): an object of paths inside the copy and their values, a
/// relative value allowed. `inside` names the copy in the error ("the row", "the copy").
fn copy_set(s: &Value, inside: &str) -> Result<(), Why> {
    let Value::Obj(m) = s else {
        return Err(format!("\"set\" is an object of paths inside {inside} and their values"));
    };
    for (k, v) in m {
        split_path(k)?;
        relative_in(v)?;
    }
    Ok(())
}

/// A set's or add's value: a relative change (`$add`, `$mul`, `$atLeast`) only of a set, and without a type.
fn op_value(op: &mut PatchOp, v: &Value) -> Result<(), Why> {
    set_value(op, v);
    op.relative = relative_in(v)?;
    if op.relative.is_some() && op.op != OpKind::Set {
        return Err("a relative value ($add, $mul, $atLeast) goes with a set op".to_owned());
    }
    Ok(())
}

/// A relative value keeps the type the value has: no `"type"` beside it.
fn relative_untyped(op: &PatchOp) -> Result<(), Why> {
    if op.relative.is_some() && op.value_type.is_some() {
        return Err("a relative value ($add, $mul, $atLeast) keeps the value's type: no \"type\"".to_owned());
    }
    Ok(())
}

/// Paths and values a `"where"` may name, at most.
const WHERE_FIELDS: usize = 64;

/// A keyed op's `"where"` ([`Select`]) in place of its key or hash: only on a set or a remove. Its names are
/// `name` (the glob), `has`, and `fields` (paths and values), each path under `under` (a placement's `Dynamic`).
fn read_where(o: &Value, op: OpKind, (name, fields): (&str, &str), under: Option<&str>) -> Result<Option<Select>, Why> {
    let Some(w) = o.get("where") else { return Ok(None) };
    if op == OpKind::Add {
        return Err("\"where\" goes with a set or remove op (an add names its own key)".to_owned());
    }
    let list = format!("{name}, has, {fields}");
    let shape = || format!("\"where\" is an object of {list}, one or more");
    let Value::Obj(m) = w else { return Err(shape()) };
    if m.is_empty() {
        return Err(shape());
    }
    for (k, _) in m {
        if k != name && k != "has" && k != fields {
            return Err(format!("\"where\" has the key \"{}\", which is not one of {list}", cut(k, 60)));
        }
    }
    let path = |p: &str| -> Result<Vec<String>, Why> {
        let mut parts: Vec<String> = under.into_iter().map(str::to_owned).collect();
        parts.extend(split_path(p)?);
        Ok(parts)
    };
    let mut sel = Select { name: None, has: None, fields: Vec::new() };
    if let Some(n) = w.get(name) {
        match n {
            Value::Str(n) if name_ok(n, KEY_MAX) => sel.name = Some(n.clone()),
            _ => {
                return Err(format!(
                    "\"where\"'s \"{name}\" is a name, '*' for any run of characters (1 to {} bytes of text)",
                    KEY_MAX - 1
                ));
            }
        }
    }
    if let Some(h) = w.get("has") {
        let Value::Str(h) = h else { return Err("\"where\"'s \"has\" is a path (text)".to_owned()) };
        sel.has = Some(path(h)?);
    }
    if let Some(f) = w.get(fields) {
        let Value::Obj(f) = f else {
            return Err(format!("\"where\"'s \"{fields}\" is an object of paths and their values"));
        };
        if f.len() > WHERE_FIELDS {
            return Err(format!("\"where\"'s \"{fields}\" names at most {WHERE_FIELDS} paths"));
        }
        for (k, v) in f {
            sel.fields.push((path(k)?, v.clone()));
        }
    }
    Ok(Some(sel))
}

/// The key a `"where"` op stands at: its path's first part, until it is applied.
const ANY: &str = "*";

/// The BYML type a `"type"` names.
fn type_named(t: &Value) -> Result<u8, Why> {
    let Value::Str(s) = t else { return Err("an op's type is not a string".to_owned()) };
    TYPES
        .iter()
        .find(|(n, _)| n == s)
        .map(|(_, k)| *k)
        .ok_or_else(|| format!("the type \"{}\" is not one of {TYPE_LIST}", cut(s, 40)))
}

/// A keyed kind's `"type"`: only on a set.
fn op_type(t: Option<&Value>, op: &mut PatchOp) -> Result<(), Why> {
    let Some(t) = t else { return Ok(()) };
    op.value_type = Some(type_named(t)?);
    if op.op != OpKind::Set {
        return Err("only a set op has a type".to_owned());
    }
    Ok(())
}

/// A keyed kind's `"op"`.
fn op_name(name: Option<&Value>, with_add: bool) -> Result<OpKind, Why> {
    let list = if with_add { "add, set or remove" } else { "set or remove" };
    let Some(Value::Str(s)) = name else { return Err(format!("an op without \"op\" ({list})")) };
    match s.as_str() {
        "add" if with_add => Ok(OpKind::Add),
        "set" => Ok(OpKind::Set),
        "remove" => Ok(OpKind::Remove),
        _ => Err(format!("the op \"{}\" is not {list}", cut(s, 40))),
    }
}

/// A keys op.
fn read_op(o: &Value) -> Result<PatchOp, Why> {
    for (k, _) in members(o)? {
        if !allowed(k, &["op", "path", "value", "from", "set", "type"]) {
            return Err(format!(
                "an op has the key \"{}\", which is not one of op, path, value, from, set, type",
                cut(k, 60)
            ));
        }
    }
    let Some(Value::Str(name)) = o.get("op") else {
        return Err("an op without \"op\" (set, add or remove)".to_owned());
    };
    let kind = match name.as_str() {
        "set" => OpKind::Set,
        "add" => OpKind::Add,
        "remove" => OpKind::Remove,
        _ => return Err(format!("the op \"{}\" is not set, add or remove", cut(name, 40))),
    };
    let Some(Value::Str(path)) = o.get("path") else { return Err("an op without \"path\" (a string)".to_owned()) };
    let mut op = new_op(kind);
    op.path.clone_from(path);
    op.parts = split_path(path)?;
    let val = o.get("value");
    if let Some(from) = o.get("from") {
        // (an add that copies what the file has at another path)
        let Value::Str(from) = from else { return Err("\"from\" is the path of what an add copies".to_owned()) };
        if kind != OpKind::Add || val.is_some() || o.get("type").is_some() {
            return Err("\"from\" goes with an add op alone, in place of a value and a type".to_owned());
        }
        split_path(from)?;
        op.from = Some(from.clone());
        // (its "set": paths inside the copy and their values, as a rows add that copies has)
        if let Some(s) = o.get("set") {
            copy_set(s, "the copy")?;
            set_value(&mut op, s);
        }
        return Ok(op);
    }
    if o.get("set").is_some() {
        return Err("\"set\" goes with \"from\"".to_owned());
    }
    match (kind, val) {
        (OpKind::Remove, Some(_)) => return Err("a remove op with a value".to_owned()),
        (OpKind::Set | OpKind::Add, None) => return Err(format!("a {name} op without a value")),
        (_, Some(v)) => op_value(&mut op, v)?,
        (OpKind::Remove, None) => {}
    }
    if let Some(t) = o.get("type") {
        op.value_type = Some(type_named(t)?);
        if kind == OpKind::Remove {
            return Err("a remove op with a type".to_owned());
        }
    }
    relative_untyped(&op)?;
    Ok(op)
}

/// A rows op.
fn read_row_op(o: &Value) -> Result<PatchOp, Why> {
    keys_only(
        o,
        &["op", "key", "where", "path", "value", "from", "set", "type"],
        "op, key, where, path, value, from, set, type",
    )?;
    let mut op = new_op(op_name(o.get("op"), true)?);
    op.select = read_where(o, op.op, ("key", "fields"), None)?;
    let key = match o.get("key") {
        _ if op.select.is_some() && o.get("key").is_some() => {
            return Err("an op has \"key\" or \"where\", one of them".to_owned());
        }
        _ if op.select.is_some() => ANY,
        Some(Value::Str(k)) if name_ok(k, KEY_MAX) => k.as_str(),
        _ => return Err(format!("an op without \"key\" (the row's key: 1 to {} bytes of text)", KEY_MAX - 1)),
    };
    keyed_op(o, &mut op, key, &ROW, |op| row_add(o, op, key))?;
    Ok(unkeyed(op))
}

/// A rows op's add: the whole row (`"value"`), or the row of `"from"` copied, with `"set"`'s paths and values changed.
fn row_add(o: &Value, op: &mut PatchOp, key: &str) -> Result<(), Why> {
    let (val, from, set) = (o.get("value"), o.get("from"), o.get("set"));
    if let Some(path) = o.get("path") {
        // (a path: a value added inside the row of the key, as a keys add does)
        let (Value::Str(path), Some(v)) = (path, val) else {
            return Err("an add op inside a row has \"path\" and \"value\"".to_owned());
        };
        if from.is_some() || set.is_some() {
            return Err("an add op has a path inside a row, or copies a row: one of them".to_owned());
        }
        set_value(op, v);
        return key_path(op, key, Some(path));
    }
    if val.is_some() == from.is_some() {
        return Err(
            "an add op has \"value\" (the row) or \"from\" (the key of the row it copies), one of them".to_owned()
        );
    }
    if val.is_some_and(|v| !matches!(v, Value::Obj(_))) {
        return Err("an add op's value is the row, an object".to_owned());
    }
    if set.is_some() && from.is_none() {
        return Err("\"set\" goes with \"from\"".to_owned());
    }
    if from.is_some() {
        let f = name_at(o, "from").ok_or("\"from\" is the key of a row (text)")?;
        op.from = Some(f.to_owned());
    }
    if let Some(s) = set {
        copy_set(s, "the row")?;
    }
    if let Some(v) = val {
        op_value(op, v)?;
    } else if let Some(s) = set {
        set_value(op, s);
    }
    key_path(op, key, None)
}

/// What a keyed kind's ops change: `thing` (a row, a placement, a rail), by its `id` (its key or hash), and the keys
/// only its add takes, with what a set that has one is told.
struct Keyed {
    thing: &'static str,
    id: &'static str,
    add_only: &'static [&'static str],
    add_only_why: &'static str,
}

const ROW: Keyed =
    Keyed { thing: "row", id: "key", add_only: &["from", "set"], add_only_why: "only an add op copies a row" };
const PLACEMENT: Keyed = Keyed { thing: "placement", id: "hash", add_only: &[], add_only_why: "" };
const RAIL: Keyed = Keyed { thing: "rail", id: "hash", add_only: &[], add_only_why: "" };

/// A keyed op's value and path at `key`: an add by `add` (its kind's own), a set's `"path"` inside the thing and its
/// `"value"`, a remove's nothing but its id; then its `"type"`.
fn keyed_op(
    o: &Value,
    op: &mut PatchOp,
    key: &str,
    k: &Keyed,
    add: impl FnOnce(&mut PatchOp) -> Result<(), Why>,
) -> Result<(), Why> {
    let (path, val) = (o.get("path"), o.get("value"));
    let add_only = k.add_only.iter().any(|a| o.get(a).is_some());
    match op.op {
        OpKind::Add => add(op)?,
        OpKind::Set => {
            let (Some(Value::Str(path)), Some(v)) = (path, val) else {
                return Err(format!("a set op has \"path\" inside the {} and \"value\"", k.thing));
            };
            if add_only {
                return Err(k.add_only_why.to_owned());
            }
            op_value(op, v)?;
            key_path(op, key, Some(path))?;
        }
        OpKind::Remove => {
            if path.is_some() || val.is_some() || add_only {
                return Err(format!("a remove op has only its {}", k.id));
            }
            key_path(op, key, None)?;
        }
    }
    op_type(o.get("type"), op)?;
    relative_untyped(op)
}

/// A placements or rails op's add: its `"value"`, the whole `thing` (an object `ok` takes), and no path.
fn add_whole(
    o: &Value,
    op: &mut PatchOp,
    key: &str,
    thing: &str,
    ok: impl FnOnce(&Value) -> Result<(), Why>,
) -> Result<(), Why> {
    let (None, Some(v @ Value::Obj(_))) = (o.get("path"), o.get("value")) else {
        return Err(format!("an add op has \"value\", the {thing} (an object), and no path"));
    };
    ok(v)?;
    op_value(op, v)?;
    key_path(op, key, None)
}

/// A 64-bit hash as written: `"0x"` and 1 to 16 hex digits.
pub(super) fn hash_text(s: &str) -> Option<u64> {
    let digits = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))?;
    if digits.is_empty() || digits.len() > 16 || !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(digits, 16).ok()
}

/// A placements op.
fn read_place_op(o: &Value) -> Result<PatchOp, Why> {
    keys_only(
        o,
        &["op", "hash", "where", "path", "value", "type", "rail", "link"],
        "op, hash, where, path, value, type, rail, link",
    )?;
    let (path, val, rail, link) = (o.get("path"), o.get("value"), o.get("rail"), o.get("link"));
    let mut op = new_op(op_name(o.get("op"), true)?);
    op.select = read_where(o, op.op, ("actor", "params"), Some("Dynamic"))?;
    let key =
        keyed_hash(o, &mut op, "an op without \"hash\" (the placement's: \"0x\" and up to 16 hex digits)", false)?;
    if let Some(rail) = rail {
        // (the placement follows a rail of the file: its Rails and MoveRadius, made by the applier)
        if op.op != OpKind::Set || path.is_some() || val.is_some() || o.get("type").is_some() {
            return Err("\"rail\" goes with a set op, in place of its path, value and type".to_owned());
        }
        let hash = rail
            .as_str()
            .and_then(hash_text)
            .filter(|h| *h != 0)
            .ok_or("\"rail\" is the hash of a rail of the file: \"0x\" and up to 16 hex digits")?;
        if link.is_some() {
            return Err("an op has \"rail\" or \"link\", one of them".to_owned());
        }
        op.rail = Some(hash);
        set_value(&mut op, &Value::Str(format!("0x{hash:016x}")));
        key_path(&mut op, &key, Some("Rails"))?;
        return Ok(unkeyed(op));
    }
    if let Some(link) = link {
        // (the placement is linked to another of the file: its Links and MoveRadius, made by the applier)
        if op.op != OpKind::Set || path.is_some() || val.is_some() || o.get("type").is_some() {
            return Err("\"link\" goes with a set op, in place of its path, value and type".to_owned());
        }
        let hash = link
            .as_str()
            .and_then(hash_text)
            .filter(|h| *h != 0 && *h != op.hash)
            .ok_or("\"link\" is the hash of another placement of the file: \"0x\" and up to 16 hex digits")?;
        op.link = Some(hash);
        let to = format!("0x{hash:016x}");
        set_value(&mut op, &Value::Str(to.clone()));
        key_path(&mut op, &key, Some(&format!("Links/{to}")))?;
        return Ok(unkeyed(op));
    }
    keyed_op(o, &mut op, &key, &PLACEMENT, |op| add_whole(o, op, &key, "placement", |_| Ok(())))?;
    Ok(unkeyed(op))
}

/// A placements or rails op's `"hash"` (a rail's not 0), or its `"where"` in its place: the key its path starts with.
fn keyed_hash(o: &Value, op: &mut PatchOp, without: &str, nonzero: bool) -> Result<String, Why> {
    if op.select.is_some() {
        if o.get("hash").is_some() {
            return Err("an op has \"hash\" or \"where\", one of them".to_owned());
        }
        return Ok(ANY.to_owned());
    }
    op.hash =
        o.get("hash").and_then(Value::as_str).and_then(hash_text).filter(|h| !nonzero || *h != 0).ok_or(without)?;
    Ok(format!("0x{:016x}", op.hash))
}

/// A `"where"` op has no key of its own until it is applied.
fn unkeyed(mut op: PatchOp) -> PatchOp {
    if op.select.is_some() {
        op.key = None;
    }
    op
}

/// A rails op.
fn read_rail_op(o: &Value) -> Result<PatchOp, Why> {
    keys_only(o, &["op", "hash", "where", "path", "value", "type"], "op, hash, where, path, value, type")?;
    let mut op = new_op(op_name(o.get("op"), true)?);
    op.select = read_where(o, op.op, ("gyaml", "fields"), None)?;
    let key =
        keyed_hash(o, &mut op, "an op without \"hash\" (the rail's: \"0x\" and up to 16 hex digits, not 0)", true)?;
    keyed_op(o, &mut op, &key, &RAIL, |op| add_whole(o, op, &key, "rail", rail_ok))?;
    Ok(unkeyed(op))
}

/// Points of one rail, at most.
pub(super) const RAIL_POINTS: usize = 256;
/// The keys of a rail's point that are three numbers.
pub(super) const POINT_VECTORS: [&str; 4] = ["Translate", "Control0", "Control1", "Rotate"];
/// The keys of a rail's point that are one number.
pub(super) const POINT_NUMBERS: [&str; 2] = ["NextDistance", "PrevDistance"];

/// A point's `Hash` as a rail's add writes it: `"0x..."`, or a whole number from 1.
pub(super) fn point_hash(v: &Value) -> Option<u64> {
    match v {
        Value::Str(s) => hash_text(s),
        Value::Num(n) => n.int.filter(|(neg, _)| !*neg).map(|(_, mag)| mag),
        _ => None,
    }
    .filter(|h| *h != 0)
}

/// A rail as an add gives it: its `Points`, each with its own `Hash` and a `Translate`, every vector three numbers.
fn rail_ok(rail: &Value) -> Result<(), Why> {
    let points = match rail.get("Points") {
        Some(Value::Arr(p)) if (2..=RAIL_POINTS).contains(&p.len()) => p,
        _ => return Err(format!("a rail has \"Points\", a list of 2 to {RAIL_POINTS} points")),
    };
    let mut hashes = Vec::with_capacity(points.len());
    for (i, p) in points.iter().enumerate() {
        let n = i + 1;
        if !matches!(p, Value::Obj(_)) {
            return Err(format!("the rail's point {n} is not an object"));
        }
        let hash = p.get("Hash").and_then(point_hash).ok_or_else(|| {
            format!("the rail's point {n} has no \"Hash\" (its own: \"0x...\" or a whole number, not 0)")
        })?;
        if hashes.contains(&hash) {
            return Err(format!("the rail's point {n} has the Hash of an earlier point"));
        }
        hashes.push(hash);
        if p.get("Translate").is_none() {
            return Err(format!("the rail's point {n} has no \"Translate\" ([x, y, z])"));
        }
        for key in POINT_VECTORS {
            let ok = match p.get(key) {
                None => true,
                Some(Value::Arr(v)) => v.len() == 3 && v.iter().all(|x| x.as_f64().is_some_and(f64::is_finite)),
                Some(_) => false,
            };
            if !ok {
                return Err(format!("the rail's point {n}: \"{key}\" is [x, y, z]"));
            }
        }
        for key in POINT_NUMBERS {
            if p.get(key).is_some_and(|d| !d.as_f64().is_some_and(|d| d.is_finite() && d >= 0.0)) {
                return Err(format!("the rail's point {n}: \"{key}\" is a distance (a number from 0)"));
            }
        }
    }
    if rail.get("IsClosed").is_some_and(|c| !matches!(c, Value::Bool(_))) {
        return Err("a rail's \"IsClosed\" is true or false".to_owned());
    }
    Ok(())
}

/// A flow op's text member: a name of the flow's (an event, an actor, an action, a flag), as a patch names one.
fn flow_name(o: &Value, key: &str) -> bool {
    name_at(o, key).is_some()
}

/// `o`'s `key` when it is a name (1 to [`KEY_MAX`] - 1 bytes of text).
fn name_at<'v>(o: &'v Value, key: &str) -> Option<&'v str> {
    o.get(key).and_then(Value::as_str).filter(|s| name_ok(s, KEY_MAX))
}

/// A flow op's params, as an `action` op gives them or a `params` op sets them (`what`: "an action op's params", "a
/// params op's \"set\""): at most 32, each named, a bool, a number (a whole one fits 32 bits) or text; `least` of them
/// at least.
/// (`whole32`: a whole number must fit 32 bits, an action op's, whose number's form gives its param's type; a params
/// op's takes any number, the event's param saying its type as it is applied)
fn flow_params(v: &Value, what: &str, least: usize, whole32: bool) -> Result<(), Why> {
    let size = || {
        let n = if least == 0 { "at most 32".to_owned() } else { format!("{least} to 32") };
        format!("{what} is an object of {n} values")
    };
    let Value::Obj(m) = v else { return Err(size()) };
    if m.len() < least || m.len() > 32 {
        return Err(size());
    }
    for (k, v) in m {
        let fits = match v {
            Value::Bool(_) | Value::Str(_) => true,
            Value::Num(n) => !whole32 || n.int.is_none() || (-2_147_483_648.0..=2_147_483_647.0).contains(&n.value),
            _ => false,
        };
        if !name_ok(k, KEY_MAX) || !fits {
            let number = if whole32 { "a number (a whole one fits 32 bits)" } else { "a number" };
            return Err(format!("{what} are named, each a bool, {number} or text: \"{}\" is not", cut(k, 60)));
        }
    }
    Ok(())
}

/// The flow ops, each with the keys it takes: another op's is refused, so none is written and silently unused.
const FLOW_OPS: [(&str, &str, &[&str]); 7] = [
    ("action", "an", &["op", "id", "actor", "instance", "create", "action", "params", "next"]),
    ("branch", "a", &["op", "id", "before", "flag", "then"]),
    ("params", "a", &["op", "event", "set"]),
    ("switch", "a", &["op", "id", "actor", "instance", "create", "query", "params", "cases"]),
    ("subflow", "a", &["op", "id", "flowchart", "entry", "params", "next"]),
    ("entry", "an", &["op", "id", "entry", "to"]),
    ("actor", "an", &["op", "id", "actor", "instance", "create", "actions", "queries"]),
];

/// A flow op ([`crate::evfl`]): its keys, and each one's type and text, checked; its id is its path (a params op's:
/// the event it changes). What the flow has (its events, actors, actions, an event's params) is checked as it is
/// applied.
fn read_flow_op(o: &Value) -> Result<PatchOp, Why> {
    const KEYS: [&str; 20] = [
        "op",
        "id",
        "actor",
        "instance",
        "create",
        "action",
        "params",
        "next",
        "before",
        "flag",
        "then",
        "event",
        "set",
        "entry",
        "to",
        "actions",
        "queries",
        "query",
        "cases",
        "flowchart",
    ];
    keys_only(o, &KEYS, &KEYS.join(", "))?;
    let name = o.get("op").and_then(Value::as_str).unwrap_or("");
    let Some(&(op, a, own)) = FLOW_OPS.iter().find(|(op, ..)| *op == name) else {
        return Err("a flow op is \"action\" (a new action event), \"branch\" (a flag checked before an event), \
                    \"params\" (an event's params changed), \"switch\" (a query's answer choosing the next event), \
                    \"subflow\" (a call of another flow's entry point), \"entry\" (where an entry point starts) or \
                    \"actor\" (an actor the flow's events can name)"
            .to_owned());
    };
    if let Some(other) = KEYS.iter().find(|k| !own.contains(k) && o.get(k).is_some()) {
        return Err(format!("{a} {op} op has no \"{other}\""));
    }
    let id = o.get("id").and_then(Value::as_str).unwrap_or("");
    if op != "params" && !crate::plan::id_ok(id) {
        return Err(
            "a flow op's \"id\" is the mod's own name for its event: a letter, then letters and digits, at most 24"
                .to_owned(),
        );
    }
    if o.get("instance").is_some() && !flow_name(o, "instance") {
        return Err(format!("{a} {op} op's \"instance\" is the actor's own name in the scene (text)"));
    }
    if !matches!(o.get("create"), None | Some(Value::Bool(_))) {
        return Err(format!(
            "{a} {op} op's \"create\" is true or false: whether the game makes the actor when it is not there"
        ));
    }
    if o.get("next").is_some() && !flow_name(o, "next") {
        return Err(format!("{a} {op} op's \"next\" is an event's name or an id (text)"));
    }
    match op {
        "params" => return read_params_op(o),
        "action" => {
            if !flow_name(o, "actor") || !flow_name(o, "action") {
                return Err(
                    "an action op names its \"actor\" and its \"action\", as the flow names them (text)".to_owned()
                );
            }
            if let Some(params) = o.get("params") {
                flow_params(params, "an action op's params", 0, true)?;
            }
        }
        "branch" => {
            if !flow_name(o, "before") || !flow_name(o, "then") || !flow_name(o, "flag") {
                return Err(
                    "a branch op names \"before\" and \"then\" (events' names or ids) and its \"flag\" (a bool \
                            flag's name)"
                        .to_owned(),
                );
            }
        }
        "switch" => check_switch_op(o)?,
        "subflow" => check_subflow_op(o)?,
        "entry" => {
            if !flow_name(o, "entry") || !flow_name(o, "to") {
                return Err(
                    "an entry op names its \"entry\" (an entry point of the flow) and \"to\" (an event's name or an id)"
                        .to_owned(),
                );
            }
        }
        _ => check_actor_op(o)?,
    }
    let mut op = new_op(OpKind::Add);
    set_value(&mut op, o);
    key_path(&mut op, id, None)?;
    Ok(op)
}

/// A params op: an event of the flow (an action, a switch, a subflow) by its name, and the values `set` gives some of
/// its params. It adds no event, so it has no id; its path is the event's name.
fn read_params_op(o: &Value) -> Result<PatchOp, Why> {
    let Some(event) = name_at(o, "event") else {
        return Err("a params op names its \"event\", as the flow names it (text)".to_owned());
    };
    flow_params(o.get("set").unwrap_or(&Value::Null), "a params op's \"set\"", 1, false)?;
    let mut op = new_op(OpKind::Set);
    set_value(&mut op, o);
    key_path(&mut op, event, None)?;
    Ok(op)
}

/// Each flow op's problem with a number its params op's `set` has, as the file wrote it (`value::Num::lossy`): a
/// value keeps only an f64, which loses a whole number past 64 bits (18446744073709551617 reads as 2^64), rounds a
/// whole number past 2^53 however it is written (9007199254740993.0 reads as 2^53, which a float holds) and makes a
/// nonzero number under f64's least 0 (1e-400), so a param would get a number its op did not write. `None` for an op
/// with no such number (any other op, one that is not an object: the op's own reader says why). Of several, the first
/// key's in its letters' order.
fn params_numbers(flow: &[Value]) -> Vec<Option<Why>> {
    flow.iter()
        .map(|op| {
            if op.get("op").and_then(Value::as_str) != Some("params") {
                return None;
            }
            let Some(Value::Obj(set)) = op.get("set") else { return None };
            let mut lost: Vec<(&str, &str)> = set
                .iter()
                .filter_map(|(k, v)| match v {
                    Value::Num(n) => n.lossy.map(|why| (k.as_str(), why)),
                    _ => None,
                })
                .collect();
            lost.sort_unstable();
            lost.first().map(|(k, why)| format!("a params op's \"set\": \"{}\" is {why}", cut(k, 60)))
        })
        .collect()
}

/// A links op: `{"op": "fallback", "user": <set>, "use": <set>, "own"?, "voices"?, "keep"?, "drop"?, "skip"?, "map"?}`,
/// the set `user` playing the sounds of the set `use`, its own where that set has none ([`crate::xlink`],
/// [`super::OwnSounds`]). Its key is the set changed, its value the set it uses.
fn read_links_op(o: &Value) -> Result<PatchOp, Why> {
    keys_only(
        o,
        &["op", "user", "use", "own", "voices", "keep", "drop", "skip", "map"],
        "op, user, use, own, voices, keep, drop, skip, map",
    )?;
    if o.get("op").and_then(Value::as_str) != Some("fallback") {
        return Err("a links op is \"fallback\" (a sound set given another's sounds, its own where that set has none)"
            .to_owned());
    }
    let set = o.get("use").filter(|v| v.as_str().is_some_and(|s| name_ok(s, KEY_MAX)));
    let (Some(user), Some(set)) = (name_at(o, "user"), set) else {
        return Err("a fallback op names its \"user\" (the sound set changed) and \"use\" (the set whose sounds it \
                    plays), each a sound set's name"
            .to_owned());
    };
    if Some(user) == set.as_str() {
        return Err("a fallback op's \"use\" is another set than its \"user\"".to_owned());
    }
    let mut op = new_op(OpKind::Set);
    set_value(&mut op, set);
    key_path(&mut op, user, None)?;
    op.sounds = own_sounds(o)?.map(Box::new);
    Ok(op)
}

/// A links op's `"own"`, `"voices"`, `"keep"`, `"drop"`, `"skip"` and `"map"` (`None` when it has none of them).
fn own_sounds(o: &Value) -> Result<Option<super::OwnSounds>, Why> {
    if ["own", "voices", "keep", "drop", "skip", "map"].iter().all(|k| o.get(k).is_none()) {
        return Ok(None);
    }
    let own = match o.get("own") {
        None => super::Own::default(),
        Some(v) => v.as_str().and_then(super::Own::of).ok_or_else(|| {
            "a fallback op's \"own\" is \"moves\" (its own sounds for the moments the used set has none for), \"all\" \
             (for every trigger it lacks) or \"none\""
                .to_owned()
        })?,
    };
    let voices = match o.get("voices") {
        None => super::Voices::default(),
        Some(v) => v.as_str().and_then(super::Voices::of).ok_or_else(|| {
            "a fallback op's \"voices\" is \"own\" (its own voice lines as \"own\" plays its sounds) or \"theirs\" \
             (only the used set's, but those \"keep\" or \"map\" names)"
                .to_owned()
        })?,
    };
    let names = |k: &str| -> Result<Vec<String>, Why> {
        let Some(v) = o.get(k) else { return Ok(Vec::new()) };
        let bad = || {
            format!(
                "a fallback op's \"{k}\" is a list of at most {} sound names (1 to {KEY_MAX} bytes each, no control \
                 character; `*` stands for any run of characters)",
                super::SOUND_NAMES_MAX
            )
        };
        let Value::Arr(items) = v else { return Err(bad()) };
        if items.len() > super::SOUND_NAMES_MAX {
            return Err(bad());
        }
        (items.iter())
            .map(|x| match x {
                Value::Str(s) if super::sound_name_ok(s) => Ok(s.clone()),
                _ => Err(bad()),
            })
            .collect()
    };
    let map = match o.get("map") {
        None => Vec::new(),
        Some(v) => {
            let bad = || {
                format!(
                    "a fallback op's \"map\" is an object of at most {} of its own sound names (`*` any run of \
                     characters), each with the used set's sound it plays in its place (a name, no `*`), 1 to \
                     {KEY_MAX} bytes each, no control character",
                    super::SOUND_NAMES_MAX
                )
            };
            let Value::Obj(m) = v else { return Err(bad()) };
            if m.len() > super::SOUND_NAMES_MAX {
                return Err(bad());
            }
            (m.iter())
                .map(|(k, t)| match t {
                    Value::Str(t) if super::sound_name_ok(k) && super::sound_name_ok(t) && !t.contains('*') => {
                        Ok((k.clone(), t.clone()))
                    }
                    _ => Err(bad()),
                })
                .collect::<Result<_, _>>()?
        }
    };
    Ok(Some(super::OwnSounds { own, voices, keep: names("keep")?, drop: names("drop")?, skip: names("skip")?, map }))
}

/// A subflow op's `params`: as an action's ([`flow_params`]), and an actor it passes, `{ "actor": name, "sub"?: name }`.
fn check_subflow_params(params: &Value) -> Result<(), Why> {
    let m = match params {
        Value::Obj(m) if m.len() <= 32 => m,
        _ => return Err("a subflow op's \"params\" is an object of at most 32 values".to_owned()),
    };
    for (k, v) in m {
        let fits = match v {
            Value::Bool(_) | Value::Str(_) => true,
            Value::Num(n) => n.int.is_none() || (-2_147_483_648.0..=2_147_483_647.0).contains(&n.value),
            Value::Obj(a) => {
                a.iter().all(|(k, _)| k == "actor" || k == "sub")
                    && a.iter().all(|(_, v)| v.as_str().is_some_and(|s| s.is_empty() || name_ok(s, KEY_MAX)))
                    && a.iter().any(|(k, v)| k == "actor" && v.as_str().is_some_and(|s| !s.is_empty()))
            }
            _ => false,
        };
        if !name_ok(k, KEY_MAX) || !fits {
            return Err(format!(
                "a subflow op's params are named, each a bool, a number (a whole one fits 32 bits) or text (or an actor \
                 it passes, {{ \"actor\": name, \"sub\"?: name }}): \"{}\" is not",
                cut(k, 60)
            ));
        }
    }
    Ok(())
}

/// A switch op: a query of an actor the flow has (`GameSystemActor`'s `EventQueryTalkChoice2`), its params, and the
/// event each answer goes to (`cases`, answer 0 first: 2 to 8 events' names or ids).
fn check_switch_op(o: &Value) -> Result<(), Why> {
    if !flow_name(o, "actor") || !flow_name(o, "query") {
        return Err("a switch op names its \"actor\" and its \"query\", as the flow names them (text)".to_owned());
    }
    match o.get("cases") {
        Some(Value::Arr(a))
            if (2..=8).contains(&a.len()) && a.iter().all(|v| v.as_str().is_some_and(|s| name_ok(s, KEY_MAX))) => {}
        _ => {
            return Err(
                "a switch op's \"cases\" are the events its answers go to, answer 0 first: 2 to 8 events' names or ids"
                    .to_owned(),
            );
        }
    }
    o.get("params").map_or(Ok(()), |p| flow_params(p, "a switch op's params", 0, true))
}

/// A subflow op: a call of an entry point of a flow (`flowchart`, the flow's own name or another's: `Dm_SY_GetInEvent`;
/// `entry`, its entry point), its params (what the called entry point reads, an actor it binds as
/// `{ "actor": "Npc_EventStarter" }`), then `next` (none: the branch ends there).
fn check_subflow_op(o: &Value) -> Result<(), Why> {
    if !flow_name(o, "flowchart") || !flow_name(o, "entry") {
        return Err(
            "a subflow op names the \"flowchart\" it calls (a flow's name) and its \"entry\" (an entry point of it)"
                .to_owned(),
        );
    }
    o.get("params").map_or(Ok(()), check_subflow_params)
}

/// An actor op: the actor the flow names (`ChallengeSystemActor`), and the actions and queries its events may call, added
/// to it (the flow's own actor) or with it (a new one). At most 16 of each.
fn check_actor_op(o: &Value) -> Result<(), Why> {
    let why = "an actor op names its \"actor\" and lists the \"actions\" and \"queries\" its events call (names, \
               at most 16 of each, one at least)";
    if !flow_name(o, "actor") {
        return Err(why.to_owned());
    }
    let mut n = 0;
    for key in ["actions", "queries"] {
        match o.get(key) {
            None => {}
            Some(Value::Arr(a))
                if a.len() <= 16 && a.iter().all(|v| v.as_str().is_some_and(|s| name_ok(s, KEY_MAX))) =>
            {
                n += a.len();
            }
            Some(_) => return Err(why.to_owned()),
        }
    }
    if n == 0 { Err(why.to_owned()) } else { Ok(()) }
}

/// A texts op.
fn read_text_op(o: &Value) -> Result<PatchOp, Why> {
    keys_only(o, &["op", "label", "text"], "op, label, text")?;
    let mut op = new_op(op_name(o.get("op"), false)?);
    let Some(label) = name_at(o, "label").filter(|l| l.len() <= 255) else {
        return Err("an op without \"label\" (1 to 255 bytes of text)".to_owned());
    };
    let text = o.get("text");
    if op.op == OpKind::Set {
        let Some(t @ Value::Str(s)) = text else { return Err("a set op has \"text\", a string".to_owned()) };
        if s.len() > 16384 {
            return Err("a text is at most 16384 bytes".to_owned());
        }
        // (control characters but the line break: a tag is written {...}, crate::text)
        if s.bytes().any(|c| (c < 0x20 && c != b'\n') || c == 0x7F) {
            return Err("a text holds a control character (only line breaks)".to_owned());
        }
        set_value(&mut op, t);
    } else if text.is_some() {
        return Err("a remove op has only its label".to_owned());
    }
    key_path(&mut op, label, None)?;
    Ok(op)
}

/// Whether `v` is a whole number from `lo` to `hi` (by its value: 2.0 is the whole number 2).
fn whole(v: &Value, lo: f64, hi: f64) -> bool {
    v.as_f64().is_some_and(|n| n >= lo && n <= hi && n.fract() == 0.0)
}

/// A flag's default of its kind.
fn flag_value_ok(kind: FlagKind, v: &Value, values: Option<&Value>) -> Result<(), Why> {
    let ok = match kind {
        FlagKind::Bool => {
            if matches!(v, Value::Bool(_)) {
                return Ok(());
            }
            "a bool flag's default is true or false"
        }
        FlagKind::Int => {
            if whole(v, -2_147_483_648.0, 2_147_483_647.0) {
                return Ok(());
            }
            "an int flag's default is a whole number of 32 bits (-2147483648 to 2147483647)"
        }
        FlagKind::UInt => {
            if whole(v, 0.0, 4_294_967_295.0) {
                return Ok(());
            }
            "a uint flag's default is a whole number from 0 to 4294967295"
        }
        FlagKind::Float => {
            if v.as_f64().is_some_and(|n| n.abs() <= f64::from(f32::MAX)) {
                return Ok(());
            }
            "a float flag's default is a number a float holds"
        }
        FlagKind::String => {
            let Value::Str(s) = v else {
                return Err(format!("a string flag's default is text of at most {} bytes", FLAG_TEXT - 1));
            };
            if s.len() >= FLAG_TEXT {
                return Err(format!("a string flag's default is text of at most {} bytes", FLAG_TEXT - 1));
            }
            if s.bytes().any(|c| c < 0x20 || c == 0x7F) {
                return Err("a string flag's default holds a control character".to_owned());
            }
            return Ok(());
        }
        FlagKind::Enum | FlagKind::Bool64 => {
            if let (Value::Str(s), Some(Value::Arr(vs))) = (v, values)
                && vs.iter().any(|x| x.as_str() == Some(s))
            {
                return Ok(());
            }
            "an enum flag's default is one of its \"values\""
        }
    };
    Err(ok.to_owned())
}

/// `"reset"`: the game's ResetTypeValue bits.
fn reset_ok(reset: Option<&Value>) -> Result<(), Why> {
    match reset {
        Some(r) if !whole(r, 0.0, 2_147_483_647.0) => {
            Err("\"reset\" is the game's ResetTypeValue bits, a whole number from 0 to 2147483647".to_owned())
        }
        _ => Ok(()),
    }
}

/// A flags op.
fn read_flag_op(o: &Value) -> Result<PatchOp, Why> {
    keys_only(
        o,
        &["op", "name", "kind", "default", "values", "reset", "saved"],
        "op, name, kind, default, values, reset, saved",
    )?;
    let (dflt, values, reset, saved) = (o.get("default"), o.get("values"), o.get("reset"), o.get("saved"));
    if o.get("op").and_then(Value::as_str) != Some("add") {
        return Err("a flag is only added (\"op\": \"add\"; the game's own are not changed or removed)".to_owned());
    }
    let mut op = new_op(OpKind::Add);
    let Some(name) = name_at(o, "name") else {
        return Err(format!("an op without \"name\" (the flag's name: 1 to {} bytes of text)", KEY_MAX - 1));
    };
    let kind = o
        .get("kind")
        .and_then(Value::as_str)
        .and_then(FlagKind::from_name)
        .ok_or("an op without \"kind\" (bool, int, float, uint, enum, string or bool64)")?;
    op.flag = Some(kind);
    if saved.is_some_and(|s| *s != Value::Bool(true)) {
        return Err("\"saved\" is true, or left out (a flag of the session)".to_owned());
    }
    if kind == FlagKind::Bool64 {
        // (a placement's done flag: the one kind saved yet)
        if saved.is_none() {
            return Err("a bool64 flag is kept in the save, as the game's own are: it says \"saved\": true".to_owned());
        }
        if dflt.is_some() || values.is_some() {
            return Err("a bool64 flag has no \"default\" or \"values\" (it starts not set)".to_owned());
        }
        op.hash = Some(name)
            .filter(|n| n.len() == 18)
            .and_then(hash_text)
            .ok_or("a bool64 flag's \"name\" is its 64-bit key: \"0x\" and 16 hex digits (a placement's id)")?;
        reset_ok(reset)?;
        set_value(&mut op, o);
        key_path(&mut op, name, None)?;
        return Ok(op);
    }
    if saved.is_some() {
        return Err(
            "only a bool64 flag is saved yet: a saved flag of another kind would move the offsets of the save \
                    (docs/dev/reference/content.md#new-flags-in-the-games-list)"
                .to_owned(),
        );
    }
    if kind == FlagKind::Enum {
        let vs = match values {
            Some(Value::Arr(vs)) if !vs.is_empty() && vs.len() <= FLAG_VALUES => vs,
            _ => return Err(format!("an enum flag has \"values\", a list of 1 to {FLAG_VALUES} names")),
        };
        let mut hashes = Vec::with_capacity(vs.len());
        for v in vs {
            let s = match v {
                Value::Str(s) if name_ok(s, KEY_MAX) => s,
                _ => return Err(format!("an enum flag's values are names of 1 to {} bytes of text", KEY_MAX - 1)),
            };
            let h = flag_hash(s.as_bytes());
            if hashes.contains(&h) {
                return Err(format!("an enum flag's values are named twice (\"{}\")", cut(s, 60)));
            }
            hashes.push(h);
        }
    } else if values.is_some() {
        return Err("only an enum flag has \"values\"".to_owned());
    }
    if let Some(d) = dflt {
        flag_value_ok(kind, d, values)?;
    }
    reset_ok(reset)?;
    op.hash = u64::from(flag_hash(name.as_bytes()));
    set_value(&mut op, o);
    key_path(&mut op, name, None)?;
    Ok(op)
}

/// A target stays inside the RomFS: parts between '/', none empty, "." or "..", no '\\', ':' or control character; no
/// leading '/'.
fn target_ok(t: &str) -> bool {
    !t.is_empty()
        && t.split('/').all(|p| {
            !p.is_empty()
                && p != "."
                && p != ".."
                && !p.bytes().any(|c| c < 0x20 || c == 0x7F || c == b'\\' || c == b':')
        })
}

/// A JSON error as the C's patch reader gave it: its line, and its message without the place.
fn json_error(e: &JsonError) -> PatchError {
    PatchError::Json { line: e.line, message: e.what.clone() }
}

/// A patch file's text without the UTF-8 byte order mark it may start with: what [`parse`] and
/// [`super::head_of`] read, so a file one of them takes the other takes too.
pub(super) fn without_bom(text: &[u8]) -> &[u8] {
    text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(text)
}

pub(super) fn parse(text: &[u8]) -> Result<Patch, PatchError> {
    if text.len() >= MAX {
        return Err(PatchError::TooLarge { max: MAX });
    }
    let root = value::read(text).map_err(|e| json_error(&e))?;
    // (the C's reader stood at the end of the text for the file's own checks)
    let line = 1 + text.iter().filter(|&&c| c == b'\n').count();
    let file = |why: String| PatchError::File { line, why };
    let Value::Obj(m) = &root else { return Err(file("the file is not one JSON object".to_owned())) };
    const KNOWN: [&str; 14] = [
        "target",
        "from",
        "ops",
        "rows",
        "placements",
        "texts",
        "flags",
        "rails",
        "flow",
        "links",
        "column",
        "file",
        "create",
        "replace",
    ];
    for (k, _) in m {
        if !allowed(k, &KNOWN) {
            return Err(file(format!(
                "the key \"{}\" is not target, from, ops, rows, placements, texts, flags, rails, flow, links, column, \
                 file, create or replace",
                cut(k, 60)
            )));
        }
    }
    let kinds = [
        PatchKind::Keys,
        PatchKind::Rows,
        PatchKind::Placements,
        PatchKind::Texts,
        PatchKind::Flags,
        PatchKind::Rails,
        PatchKind::Flow,
        PatchKind::Links,
    ];
    let present: Vec<PatchKind> = kinds.into_iter().filter(|k| root.get(k.key()).is_some()).collect();
    if present.len() > 1 {
        return Err(file(
            "one kind of ops a file: ops, rows, placements, texts, flags, rails, flow or links".to_owned(),
        ));
    }
    let kind = present.first().copied().unwrap_or(PatchKind::Keys);
    let ops = root.get(kind.key());
    let column = root.get("column");
    if let Some(c) = column
        && (kind != PatchKind::Rows || !c.as_str().is_some_and(|c| name_ok(c, KEY_MAX)))
    {
        return Err(file("\"column\" is the key column of \"rows\" (text)".to_owned()));
    }
    let file_member = root.get("file");
    let file_bad = if kind == PatchKind::Texts {
        !file_member.and_then(Value::as_str).is_some_and(target_ok)
    } else {
        file_member.is_some()
    };
    if file_bad {
        return Err(file(
            "\"file\" names the message file inside the text archive of \"texts\" (and only of texts)".to_owned(),
        ));
    }
    let create = root.get("create");
    if create.is_some_and(|c| kind != PatchKind::Texts || !matches!(c, Value::Bool(_))) {
        return Err(file(
            "\"create\" (true or false) goes with \"texts\": the message file made when the archive lacks it"
                .to_owned(),
        ));
    }
    let replace = root.get("replace");
    if replace.is_some_and(|c| kind != PatchKind::Texts || !matches!(c, Value::Bool(_))) {
        return Err(file(
            "\"replace\" (true or false) goes with \"texts\": its sets change only the labels the file has".to_owned(),
        ));
    }
    let target = match root.get("target") {
        Some(Value::Str(t)) if !t.is_empty() => t,
        _ => return Err(file("no \"target\" (the file's path, a string)".to_owned())),
    };
    if !target_ok(target) {
        return Err(file(format!(
            "the target \"{}\" is not a path inside the RomFS (no leading '/', '\\', ':', empty, \".\" or \"..\" part)",
            cut(target, 80)
        )));
    }
    let from = match root.get("from") {
        None => None,
        Some(Value::Str(f)) if target_ok(f) && kind != PatchKind::Texts && f != target => Some(f.clone()),
        Some(_) => {
            return Err(file(
                "\"from\" is the file (a RomFS path, not the target's) the target is made from when neither the game nor \
                 a mod has it (not with texts: \"create\" makes a message file)"
                    .to_owned(),
            ));
        }
    };
    let ops = match ops {
        Some(Value::Arr(v)) if !v.is_empty() => v,
        _ => return Err(file(format!("no \"{}\" (an array of one op or more)", kind.key()))),
    };
    if ops.len() > OPS {
        return Err(file(format!("more than {OPS} ops")));
    }
    let numbers = if kind == PatchKind::Flow { params_numbers(ops) } else { Vec::new() };
    let mut out = Vec::with_capacity(ops.len());
    for (i, o) in ops.iter().enumerate() {
        let op = match kind {
            PatchKind::Keys => read_op(o),
            PatchKind::Rows => read_row_op(o),
            PatchKind::Placements => read_place_op(o),
            PatchKind::Texts => read_text_op(o),
            PatchKind::Flags => read_flag_op(o),
            PatchKind::Rails => read_rail_op(o),
            PatchKind::Flow => read_flow_op(o),
            PatchKind::Links => read_links_op(o),
        }
        .map_err(|why| PatchError::Op { op: i + 1, why })?;
        if let Some(Some(why)) = numbers.get(i) {
            return Err(PatchError::Op { op: i + 1, why: why.clone() });
        }
        out.push(op);
    }
    let column = match column {
        Some(c) => c.as_str().map(str::to_owned),
        None => (kind == PatchKind::Rows).then(|| "__RowId".to_owned()),
    };
    Ok(Patch {
        target: target.clone(),
        from,
        ops: out,
        kind,
        column,
        file: file_member.and_then(Value::as_str).map(str::to_owned),
        create: create == Some(&Value::Bool(true)),
        replace: replace == Some(&Value::Bool(true)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::Json;

    fn err(text: &str) -> String {
        parse(text.as_bytes()).unwrap_err().to_string()
    }

    #[test]
    fn reads_keys_ops() {
        let p = parse(
            br#"{"target": "A/b.bgyml", "description": "x", "$note": 1, "ops": [
              {"op": "set", "path": "/Life", "value": 12},
              {"op": "add", "path": "a~1b/c~0d/-", "value": {"N": 1}},
              {"op": "remove", "path": "Unused"},
              {"op": "set", "path": "Speed", "value": 1, "type": "float"}]}"#,
        )
        .unwrap();
        assert_eq!(p.kind, PatchKind::Keys);
        assert_eq!(p.target, "A/b.bgyml");
        assert_eq!(p.ops.len(), 4);
        assert_eq!(p.ops[0].path, "/Life");
        assert_eq!(p.ops[0].parts, ["Life"]);
        assert_eq!(p.ops[1].parts, ["a/b", "c~d", "-"]);
        assert_eq!(p.ops[2].op, OpKind::Remove);
        assert!(p.ops[2].value.is_none());
        assert_eq!(p.ops[3].value_type, Some(kind::FLOAT));
        assert_eq!(p.ops[0].value, Some(Json::Number(12.0)));
    }

    #[test]
    fn reads_a_params_op_by_its_event_and_refuses_one_without_its_values() {
        let p = parse(
            br#"{"target": "Event/EventFlow/A.bfevfl.zs", "flow": [
              {"op": "params", "event": "Event171", "set": {"ActorName": "Item_B", "Count": 2, "On": true, "Rate": 0.5}}]}"#,
        )
        .unwrap();
        assert_eq!((p.kind, p.ops[0].op), (PatchKind::Flow, OpKind::Set));
        assert_eq!((p.ops[0].key.as_deref(), p.ops[0].path.as_str()), (Some("Event171"), "Event171"), "its event");
        let flow = |op: &str| err(&format!(r#"{{"target": "a", "flow": [{op}]}}"#));
        for (op, why) in [
            (r#"{"op": "params", "event": "E", "set": {"N": 1}, "before": "X"}"#, "a params op has no \"before\""),
            (r#"{"op": "params", "event": 3, "set": {"N": 1}}"#, "a params op names its \"event\""),
            (r#"{"op": "params", "event": "E", "set": [1]}"#, "a params op's \"set\" is an object of 1 to 32 values"),
            (r#"{"op": "params", "event": "E", "set": {"N": [1]}}"#, "\"N\" is not"),
            (r#"{"op": "params", "event": "E", "set": {"N": null}}"#, "\"N\" is not"),
            (r#"{"op": "params", "event": "E", "set": {"N": [1]}}"#, "each a bool, a number or text"),
            (
                r#"{"op": "action", "id": "A", "actor": "X", "action": "Y", "params": {"N": 4294967296}}"#,
                "a whole one fits 32 bits",
            ),
            (
                r#"{"op": "branch", "id": "A", "before": "T", "flag": "X", "then": "B", "event": "E"}"#,
                "a branch op has no \"event\"",
            ),
        ] {
            assert!(flow(op).contains(why), "{op}: {}", flow(op));
        }
        // (a params op takes any number: the event's param says its type, as the op is applied)
        let any = r#"{"target": "a", "flow": [{"op": "params", "event": "E", "set": {"N": 4294967296, "M": 1e40}}]}"#;
        assert!(parse(any.as_bytes()).is_ok());
        // (a number a value cannot keep as written: a whole one past 64 bits, a nonzero one f64 reads as 0)
        for (v, why) in [("18446744073709551617", "past 64 bits"), ("1e-400", "reads as 0")] {
            let text = format!(r#"{{"target": "a", "flow": [{{"op": "params", "event": "E", "set": {{"N": {v}}}}}]}}"#);
            assert!(
                parse(text.as_bytes()).is_err_and(|e| e.to_string().contains(why)),
                "{v}: {:?}",
                parse(text.as_bytes())
            );
        }
        // (a whole number a double rounds, written any way: past i64's least, or past 2^53 with a fraction or an
        // exponent, where the double it reads as is one a float holds; and a params op whose "op" is written with an
        // escape is a params op all the same)
        for (op, v, why) in [
            ("params", "-9223372036854775809", "past 64 bits"),
            ("params", "9007199254740993.0", "a double does not hold exactly"),
            ("params", "18446744073709551615", "a double does not hold exactly"),
            ("params", "9.007199254740993e15", "a double does not hold exactly"),
            ("params", "340282366920938463463374607431768211455.0", "a double does not hold exactly"),
            ("p\\u0061rams", "18446744073709551617", "past 64 bits"),
        ] {
            let text = format!(r#"{{"target": "a", "flow": [{{"op": "{op}", "event": "E", "set": {{"N": {v}}}}}]}}"#);
            assert!(
                parse(text.as_bytes()).is_err_and(|e| e.to_string().contains(why)),
                "{op} {v}: {:?}",
                parse(text.as_bytes())
            );
        }
        let zeros = r#"{"target": "a", "flow": [{"op": "params", "event": "E", "set": {"N": 0.0, "M": -0e5, "L": -9223372036854775808, "J": 9007199254740992.0, "I": 1e40, "H": 0.1}}]}"#;
        assert!(parse(zeros.as_bytes()).is_ok(), "{:?}", parse(zeros.as_bytes()));
        let many: Vec<String> = (0..33).map(|i| format!(r#""P{i}": {i}"#)).collect();
        let op = format!(r#"{{"op": "params", "event": "E", "set": {{{}}}}}"#, many.join(", "));
        assert!(flow(&op).contains("1 to 32 values"), "{}", flow(&op));
    }

    #[test]
    fn refuses_with_the_cs_words() {
        assert_eq!(err("[1]"), "line 1: the file is not one JSON object");
        assert_eq!(
            err("{\"target\": \"a\",\n \"x\": 1}"),
            "line 2: the key \"x\" is not target, from, ops, rows, placements, texts, flags, rails, flow, links, column, \
             file, create or replace"
        );
        assert_eq!(
            err(r#"{"target": "a", "ops": [], "rows": []}"#),
            "line 1: one kind of ops a file: ops, rows, placements, texts, flags, rails, flow or links"
        );
        assert_eq!(err(r#"{"target": "/a", "ops": [1]}"#).split(':').next(), Some("line 1"));
        assert_eq!(
            err(r#"{"target": "a/../b", "ops": [1]}"#),
            "line 1: the target \"a/../b\" is not a path inside the RomFS (no leading '/', '\\', ':', empty, \".\" or \"..\" part)"
        );
        assert_eq!(err(r#"{"target": "a", "ops": []}"#), "line 1: no \"ops\" (an array of one op or more)");
        assert_eq!(err(r#"{"target": "a", "ops": [{"op": "set", "path": "x"}]}"#), "op 1: a set op without a value");
        assert_eq!(
            err(r#"{"target": "a", "ops": [{"op": "remove", "path": "x", "type": "int"}]}"#),
            "op 1: a remove op with a type"
        );
        assert_eq!(
            err(r#"{"target": "a", "ops": [{"op": "set", "path": "x/", "value": 1}]}"#),
            "op 1: the path \"x/\" ends with '/'"
        );
        assert_eq!(
            err(r#"{"target": "a", "ops": [{"op": "set", "path": "x//y", "value": 1}]}"#),
            "op 1: the path \"x//y\" has an empty part"
        );
        assert_eq!(
            err(r#"{"target": "a", "ops": [{"op": "set", "path": "x~2", "value": 1}]}"#),
            "op 1: the path \"x~2\" has a '~' that is not ~0 or ~1"
        );
        assert_eq!(
            err(r#"{"target": "a", "ops": [{"op": "set", "path": "/", "value": 1}]}"#),
            "op 1: an op's path is empty (the document's root cannot be set, added or removed)"
        );
        assert_eq!(
            err(r#"{"target": "a", "ops": [{"op": "set", "path": "x", "value": 1, "type": "word"}]}"#),
            "op 1: the type \"word\" is not one of bool, int, uint, float, int64, uint64, double, string, null"
        );
        assert!(
            err(r#"{"target": "a", "ops": [{"op": "set", "path": "x", "value": 1, "value": 2}]}"#)
                .starts_with("line 1: the key \"value\" twice")
        );
        let too_many = "/a".repeat(PARTS + 1);
        assert!(
            err(&format!(r#"{{"target": "a", "ops": [{{"op": "remove", "path": "{too_many}"}}]}}"#))
                .contains("more than 64 parts")
        );
        assert_eq!(parse(&vec![b' '; MAX]).unwrap_err(), PatchError::TooLarge { max: MAX });
    }

    #[test]
    fn reads_rows_ops() {
        let p = parse(
            br#"{"target": "RSDB/ActorInfo.Product.1.rstbl.byml.zs", "rows": [
              {"op": "add", "key": "Obj_New", "from": "Obj_Old", "set": {"A/B": 3.0}},
              {"op": "set", "key": "a/b", "path": "Life", "value": 1},
              {"op": "remove", "key": "Obj_Gone"}]}"#,
        )
        .unwrap();
        assert_eq!(p.kind, PatchKind::Rows);
        assert_eq!(p.column.as_deref(), Some("__RowId"));
        assert_eq!(p.ops[0].from.as_deref(), Some("Obj_Old"));
        let copy = br#"{"target": "t", "ops": [{"op": "add", "path": "B/-", "from": "A/0"}]}"#;
        assert_eq!(Patch::parse(copy).unwrap().ops[0].from.as_deref(), Some("A/0"));
        for bad in
            [r#"{"op": "set", "path": "B", "from": "A"}"#, r#"{"op": "add", "path": "B", "from": "A", "value": 1}"#]
        {
            let e = Patch::parse(format!(r#"{{"target": "t", "ops": [{bad}]}}"#).as_bytes()).unwrap_err();
            assert!(e.to_string().contains("\"from\" goes with an add op alone"), "{e}");
        }
        let copy = br#"{"target": "t", "ops": [{"op": "add", "path": "B", "from": "A", "set": {"C/0": {"$add": 1}}}]}"#;
        assert!(Patch::parse(copy).unwrap().ops[0].value.is_some(), "the set object is the op's value");
        for (bad, why) in [
            (r#"{"op": "add", "path": "B", "value": {}, "set": {"C": 1}}"#, "\"set\" goes with \"from\""),
            (r#"{"op": "add", "path": "B", "from": "A", "set": [1]}"#, "\"set\" is an object of paths inside the copy"),
            (r#"{"op": "add", "path": "B", "from": "A", "set": {"C//D": 1}}"#, "has an empty part"),
        ] {
            let e = Patch::parse(format!(r#"{{"target": "t", "ops": [{bad}]}}"#).as_bytes()).unwrap_err();
            assert!(e.to_string().contains(why), "{e}");
        }
        assert_eq!(p.ops[0].path, "Obj_New");
        assert_eq!(p.ops[1].path, "a~1b/Life");
        assert_eq!(p.ops[1].parts, ["a/b", "Life"]);
        assert_eq!(p.ops[2].key.as_deref(), Some("Obj_Gone"));
        assert_eq!(
            err(r#"{"target": "t", "rows": [{"op": "add", "key": "k", "path": "a/-"}]}"#),
            "op 1: an add op inside a row has \"path\" and \"value\""
        );
        assert_eq!(
            err(r#"{"target": "t", "rows": [{"op": "add", "key": "k", "path": "a/-", "value": 1, "from": "j"}]}"#),
            "op 1: an add op has a path inside a row, or copies a row: one of them"
        );
        assert_eq!(
            err(r#"{"target": "t", "rows": [{"op": "add", "key": "k", "value": {}, "from": "j"}]}"#),
            "op 1: an add op has \"value\" (the row) or \"from\" (the key of the row it copies), one of them"
        );
        assert_eq!(
            err(r#"{"target": "t", "rows": [{"op": "remove", "key": "k", "type": "int"}]}"#),
            "op 1: only a set op has a type"
        );
    }

    #[test]
    fn reads_placements_and_texts_ops() {
        let p = parse(
            br#"{"target": "Banc/a.bcett.byml.zs", "placements": [
              {"op": "set", "hash": "0xAB", "path": "Translate", "value": [1, 2, 3]}]}"#,
        )
        .unwrap();
        assert_eq!(p.ops[0].hash, 0xAB);
        assert_eq!(p.ops[0].path, "0x00000000000000ab/Translate");
        assert_eq!(
            err(r#"{"target": "t", "placements": [{"op": "remove", "hash": "0x12345678901234567"}]}"#),
            "op 1: an op without \"hash\" (the placement's: \"0x\" and up to 16 hex digits)"
        );
        let t = parse(
            br#"{"target": "Mals/USen.Product.1.sarc.zs", "file": "ActorMsg/X.msbt", "create": true, "texts": [
              {"op": "set", "label": "Name", "text": "Seven\nRupee"}, {"op": "remove", "label": "Old"}]}"#,
        )
        .unwrap();
        assert_eq!(t.kind, PatchKind::Texts);
        assert_eq!(t.file.as_deref(), Some("ActorMsg/X.msbt"));
        assert!(t.create);
        assert!(!t.replace);
        let r = parse(
            br#"{"target": "Mals/USen.Product.1.sarc.zs", "file": "A.msbt", "replace": true, "texts": [
              {"op": "set", "label": "Name", "text": "x"}]}"#,
        )
        .unwrap();
        assert!(r.replace);
        assert!(
            err(r#"{"target": "t", "replace": true, "ops": [{"op": "set", "path": "a", "value": 1}]}"#)
                .contains("\"replace\" (true or false) goes with \"texts\"")
        );
        assert_eq!(t.ops[0].key.as_deref(), Some("Name"));
        assert_eq!(t.ops[0].value, Some(Json::String("Seven\nRupee".to_owned())));
        assert!(t.ops[1].value.is_none());
        assert_eq!(
            err(r#"{"target": "t", "file": "a.msbt", "texts": [{"op": "set", "label": "L", "text": "a\tb"}]}"#),
            "op 1: a text holds a control character (only line breaks)"
        );
        assert_eq!(
            err(r#"{"target": "t", "texts": [{"op": "remove", "label": "L"}]}"#),
            "line 1: \"file\" names the message file inside the text archive of \"texts\" (and only of texts)"
        );
    }

    #[test]
    fn reads_rails_ops_and_a_placements_rail() {
        let p = parse(
            br#"{"target": "Banc/a_Static.bcett.byml.zs", "rails": [
              {"op": "add", "hash": "0x9000000000000001", "value": {"Gyaml": "Guide", "IsClosed": true, "Points": [
                {"Hash": "0x1", "Translate": [0, 0, 0]}, {"Hash": 2, "Translate": [4, 0.5, 0], "NextDistance": 4}]}},
              {"op": "set", "hash": "0x9000000000000001", "path": "IsClosed", "value": false},
              {"op": "remove", "hash": "0x7"}]}"#,
        )
        .unwrap();
        assert_eq!(p.kind, PatchKind::Rails);
        assert_eq!(p.ops[0].hash, 0x9000_0000_0000_0001);
        assert_eq!(p.ops[0].path, "0x9000000000000001");
        assert_eq!(p.ops[1].path, "0x9000000000000001/IsClosed");
        assert_eq!(p.ops[2].parts, ["0x0000000000000007"]);
        let bad = |op: &str| err(&format!(r#"{{"target": "t", "rails": [{op}]}}"#));
        assert_eq!(
            bad(r#"{"op": "add", "hash": "0x0", "value": {}}"#),
            "op 1: an op without \"hash\" (the rail's: \"0x\" and up to 16 hex digits, not 0)"
        );
        assert_eq!(
            bad(r#"{"op": "add", "hash": "0x1", "value": {"Points": [{"Hash": 1, "Translate": [0, 0, 0]}]}}"#),
            "op 1: a rail has \"Points\", a list of 2 to 256 points"
        );
        assert_eq!(
            bad(r#"{"op": "add", "hash": "0x1", "value": {"Points": [{"Hash": 1, "Translate": [0, 0, 0]},
                {"Hash": 1, "Translate": [1, 0, 0]}]}}"#),
            "op 1: the rail's point 2 has the Hash of an earlier point"
        );
        assert_eq!(
            bad(r#"{"op": "add", "hash": "0x1", "value": {"Points": [{"Hash": 1, "Translate": [0, 0, 0]},
                {"Hash": 2, "Translate": [1, 0, 0], "Control0": [1, 2]}]}}"#),
            "op 1: the rail's point 2: \"Control0\" is [x, y, z]"
        );
        assert_eq!(
            bad(r#"{"op": "add", "hash": "0x1", "value": {"Points": [{"Hash": 1, "Translate": [0, 0, 0]},
                {"Translate": [1, 0, 0]}]}}"#),
            "op 1: the rail's point 2 has no \"Hash\" (its own: \"0x...\" or a whole number, not 0)"
        );
        let p = parse(
            br#"{"target": "Banc/a_Static.bcett.byml.zs", "placements": [
              {"op": "set", "hash": "0xAB", "rail": "0x9000000000000001"}]}"#,
        )
        .unwrap();
        assert_eq!(p.ops[0].rail, Some(0x9000_0000_0000_0001));
        assert_eq!(p.ops[0].path, "0x00000000000000ab/Rails");
        assert_eq!(p.ops[0].parts, ["0x00000000000000ab", "Rails"]);
        let bad = |op: &str| err(&format!(r#"{{"target": "t", "placements": [{op}]}}"#));
        assert_eq!(
            bad(r#"{"op": "add", "hash": "0x1", "rail": "0x2"}"#),
            "op 1: \"rail\" goes with a set op, in place of its path, value and type"
        );
        assert_eq!(
            bad(r#"{"op": "set", "hash": "0x1", "rail": "0x2", "path": "Rails"}"#),
            "op 1: \"rail\" goes with a set op, in place of its path, value and type"
        );
        assert_eq!(
            bad(r#"{"op": "set", "hash": "0x1", "rail": 2}"#),
            "op 1: \"rail\" is the hash of a rail of the file: \"0x\" and up to 16 hex digits"
        );
        let p = parse(
            br#"{"target": "Banc/a_Static.bcett.byml.zs", "placements": [
              {"op": "set", "hash": "0xAB", "link": "0xCD"}]}"#,
        )
        .unwrap();
        assert_eq!(p.ops[0].link, Some(0xCD));
        assert_eq!(p.ops[0].path, "0x00000000000000ab/Links/0x00000000000000cd");
        assert_eq!(
            bad(r#"{"op": "set", "hash": "0x1", "link": "0x1"}"#),
            "op 1: \"link\" is the hash of another placement of the file: \"0x\" and up to 16 hex digits"
        );
        assert_eq!(
            bad(r#"{"op": "set", "hash": "0x1", "rail": "0x2", "link": "0x3"}"#),
            "op 1: an op has \"rail\" or \"link\", one of them"
        );
        assert_eq!(
            bad(r#"{"op": "remove", "hash": "0x1", "link": "0x3"}"#),
            "op 1: \"link\" goes with a set op, in place of its path, value and type"
        );
    }

    #[test]
    fn reads_where_and_relative_values() {
        let p = parse(
            br#"{"target": "Banc/a_Dynamic.bcett.byml.zs", "placements": [
              {"op": "set", "where": {"actor": "Obj_Pot*", "has": "Drop__DropActor", "params": {"Drop__DropActor": "Obj_Rupee_Red"}},
               "path": "Translate/1", "value": {"$add": 60}},
              {"op": "remove", "where": {"actor": "Obj_Rock"}}]}"#,
        )
        .unwrap();
        let sel = p.ops[0].select.as_ref().unwrap();
        assert_eq!(sel.name.as_deref(), Some("Obj_Pot*"));
        assert_eq!(sel.has.as_deref(), Some(&["Dynamic".to_owned(), "Drop__DropActor".to_owned()][..]));
        assert_eq!(sel.fields[0].0, ["Dynamic", "Drop__DropActor"]);
        assert_eq!(p.ops[0].relative, Some(super::super::Relative::Add(super::super::Operand::from(60.0))));
        assert_eq!(p.ops[0].path, "*/Translate/1");
        assert_eq!(p.ops[0].parts, ["*", "Translate", "1"]);
        assert!(p.ops[0].key.is_none());
        assert_eq!(p.ops[1].path, "*");
        let r = parse(
            br#"{"target": "RSDB/X.rstbl.byml.zs", "rows": [
              {"op": "set", "where": {"key": "Enemy_*", "fields": {"Category": "Enemy"}}, "path": "Life", "value": {"$mul": 2}},
              {"op": "set", "key": "Obj_A", "path": "Life", "value": {"$add": -1}},
              {"op": "add", "key": "Obj_B", "from": "Obj_A", "set": {"Life": {"$mul": 3}}}]}"#,
        )
        .unwrap();
        assert_eq!(r.ops[0].select.as_ref().unwrap().fields[0].0, ["Category"]);
        assert_eq!(r.ops[1].relative, Some(super::super::Relative::Add(super::super::Operand::from(-1.0))));
        let k = parse(br#"{"target": "t", "ops": [{"op": "set", "path": "Life", "value": {"$mul": 0.5}}]}"#).unwrap();
        assert_eq!(k.ops[0].relative, Some(super::super::Relative::Mul(super::super::Operand::from(0.5))));
        let rails = parse(
            br#"{"target": "t", "rails": [{"op": "set", "where": {"gyaml": "Guide"}, "path": "IsClosed", "value": true}]}"#,
        )
        .unwrap();
        assert_eq!(rails.ops[0].select.as_ref().unwrap().name.as_deref(), Some("Guide"));
        let bad = |kind: &str, op: &str| err(&format!(r#"{{"target": "t", "{kind}": [{op}]}}"#));
        assert_eq!(
            bad("placements", r#"{"op": "add", "where": {"actor": "A"}, "value": {}}"#),
            "op 1: \"where\" goes with a set or remove op (an add names its own key)"
        );
        assert_eq!(
            bad("placements", r#"{"op": "remove", "hash": "0x1", "where": {"actor": "A"}}"#),
            "op 1: an op has \"hash\" or \"where\", one of them"
        );
        assert_eq!(
            bad("rows", r#"{"op": "remove", "key": "A", "where": {"key": "A"}}"#),
            "op 1: an op has \"key\" or \"where\", one of them"
        );
        assert_eq!(
            bad("placements", r#"{"op": "remove", "where": {}}"#),
            "op 1: \"where\" is an object of actor, has, params, one or more"
        );
        assert_eq!(
            bad("placements", r#"{"op": "remove", "where": {"key": "A"}}"#),
            "op 1: \"where\" has the key \"key\", which is not one of actor, has, params"
        );
        assert_eq!(
            bad("rows", r#"{"op": "set", "key": "A", "path": "L", "value": {"$add": "1"}}"#),
            "op 1: a relative value is {\"$add\": n}, {\"$mul\": n} or {\"$atLeast\": n}, one of them, n a number"
        );
        assert_eq!(
            bad("ops", r#"{"op": "set", "path": "L", "value": {"$add": 1, "$mul": 2}}"#),
            "op 1: a relative value is {\"$add\": n}, {\"$mul\": n} or {\"$atLeast\": n}, one of them, n a number"
        );
        assert_eq!(
            bad("ops", r#"{"op": "add", "path": "L", "value": {"$add": 1}}"#),
            "op 1: a relative value ($add, $mul, $atLeast) goes with a set op"
        );
        assert_eq!(
            bad("ops", r#"{"op": "set", "path": "L", "value": {"$add": 1}, "type": "int"}"#),
            "op 1: a relative value ($add, $mul, $atLeast) keeps the value's type: no \"type\""
        );
    }

    #[test]
    fn reads_flags_ops() {
        let p = parse(
            br#"{"target": "GameData/GameDataList.Product.1.byml.zs", "flags": [
              {"op": "add", "name": "M1a2b3c4d.Count", "kind": "int", "default": 2.0, "reset": 1},
              {"op": "add", "name": "M1a2b3c4d.Mode", "kind": "enum", "values": ["A", "B"], "default": "B"},
              {"op": "add", "name": "0x1a2b3c4d5e6f7081", "kind": "bool64", "saved": true}]}"#,
        )
        .unwrap();
        assert_eq!(p.ops[0].flag, Some(FlagKind::Int));
        assert_eq!(p.ops[0].hash, u64::from(flag_hash(b"M1a2b3c4d.Count")));
        assert_eq!(p.ops[2].hash, 0x1a2b_3c4d_5e6f_7081);
        let bad = |op: &str| err(&format!(r#"{{"target": "t", "flags": [{op}]}}"#));
        assert_eq!(
            bad(r#"{"op": "set", "name": "x", "kind": "bool"}"#),
            "op 1: a flag is only added (\"op\": \"add\"; the game's own are not changed or removed)"
        );
        assert_eq!(
            bad(r#"{"op": "add", "name": "x", "kind": "int", "default": 1.5}"#),
            "op 1: an int flag's default is a whole number of 32 bits (-2147483648 to 2147483647)"
        );
        assert_eq!(bad(r#"{"op": "add", "name": "x", "kind": "bool", "saved": true}"#).split(':').next(), Some("op 1"));
        assert_eq!(
            bad(r#"{"op": "add", "name": "x", "kind": "enum", "values": ["A", "A"]}"#),
            "op 1: an enum flag's values are named twice (\"A\")"
        );
        assert_eq!(
            bad(r#"{"op": "add", "name": "x", "kind": "enum", "values": ["A"], "default": "C"}"#),
            "op 1: an enum flag's default is one of its \"values\""
        );
        assert_eq!(
            bad(r#"{"op": "add", "name": "0x1", "kind": "bool64", "saved": true}"#),
            "op 1: a bool64 flag's \"name\" is its 64-bit key: \"0x\" and 16 hex digits (a placement's id)"
        );
        assert_eq!(
            bad(
                r#"{"op": "add", "name": "x", "kind": "string", "default": "0123456789012345678901234567890123456789012345678901234567890123"}"#
            ),
            "op 1: a string flag's default is text of at most 63 bytes"
        );
        assert_eq!(
            bad(r#"{"op": "add", "name": "x", "kind": "bool", "reset": -1}"#),
            "op 1: \"reset\" is the game's ResetTypeValue bits, a whole number from 0 to 2147483647"
        );
    }
}
