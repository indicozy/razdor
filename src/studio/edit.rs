//! Format-preserving edits of a map file (`maps/<id>/map.toml`) and the byte spans of its tables.
//!
//! The studio writes a map by changing one key of one table in the file's `toml_edit` document
//! and printing the document back: comments, blank lines, key order, inline-table layout and the
//! `# --- generated … ---` blocks survive, because only the touched value is replaced. A table is
//! found by its `id` when it has one, else by its index among the tables of its kind (the order
//! of the file). Keys the format does not have are refused: the allow-lists are the format's
//! (`docs/reference/rzpack-format.md`, «Maps»).

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use toml_edit::{Array, Document, DocumentMut, Item, Table, TomlError, Value};

/// The kinds of table a map file holds that the studio edits or selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// `[hero]`: one table.
    Hero,
    /// `[[building]]`.
    Building,
    /// `[[army]]`.
    Army,
    /// `[[point]]`, a lantern.
    Point,
    /// `[[object]]`, a terrain object.
    Object,
}

impl Kind {
    /// The key of the map file's table (`hero`, `building` …).
    pub fn key(self) -> &'static str {
        match self {
            Kind::Hero => "hero",
            Kind::Building => "building",
            Kind::Army => "army",
            Kind::Point => "point",
            Kind::Object => "object",
        }
    }

    /// The keys the format has in this table. An edit names one of these, or it is refused.
    pub fn keys(self) -> &'static [&'static str] {
        match self {
            Kind::Hero => &["cell", "classes", "gold", "mana", "troops"],
            Kind::Building => &["id", "type", "name", "description", "cell", "size", "faction", "income", "gold_max", "garrison", "recruit"],
            Kind::Army => &["id", "name", "cell", "faction", "model", "ship", "gold", "troops", "leader", "battle"],
            Kind::Point => &["id", "cell", "radius", "active"],
            Kind::Object => &["kind", "cell", "sprite"],
        }
    }
}

/// Which table of which file: the file (package-relative), the kind, the `id` when the table has
/// one, and the index among the tables of its kind (0-based, file order). `index` is used when
/// `id` is `None`; the hero's is always 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Locator {
    pub file: String,
    pub kind: Kind,
    pub id: Option<String>,
    pub index: usize,
}

impl Locator {
    /// The table's name for a message: `hero`, `army toll`, `point #2`.
    pub fn name(&self) -> String {
        match (&self.kind, &self.id) {
            (Kind::Hero, _) => "hero".to_string(),
            (kind, Some(id)) => format!("{} {id}", kind.key()),
            (kind, None) => format!("{} #{}", kind.key(), self.index + 1),
        }
    }
}

/// One change to a map file's table. Each is one undo step.
#[derive(Clone, Debug)]
pub enum Edit {
    /// Moves the table's `cell` (the building's is its footprint's bottom-right cell).
    SetCell { at: Locator, cell: (i32, i32) },
    /// Sets one key of the table, which the format has (`Kind::keys`).
    SetValue { at: Locator, key: String, value: Value },
    /// Replaces an array value whole (`troops`, `garrison`, `recruit`, `classes`) with `items`: inline
    /// tables or strings. The array is written one item to a line when the old one was written so.
    SetArray { at: Locator, key: String, items: Vec<Value> },
    /// Removes an optional key of the table (its line).
    RemoveKey { at: Locator, key: String },
    /// Appends a new table of `at.kind` after the last table of that kind (at the end of the file
    /// when there is none). `fragment` is its TOML text, header included; `at.id` names it.
    Insert { at: Locator, fragment: String },
    /// Removes a table: its lines go, the comment lines above it stay. A hero cannot be removed.
    Remove { at: Locator },
}

impl Edit {
    /// The table the edit changes (for an insert, the table it adds).
    pub fn locator(&self) -> &Locator {
        match self {
            Edit::SetCell { at, .. } | Edit::SetValue { at, .. } | Edit::SetArray { at, .. } | Edit::RemoveKey { at, .. } => at,
            Edit::Insert { at, .. } | Edit::Remove { at } => at,
        }
    }

    /// The undo label: `move army toll`, `set gold of hero`, `add building village_2`.
    pub fn label(&self) -> String {
        match self {
            Edit::SetCell { at, .. } => format!("move {}", at.name()),
            Edit::SetValue { at, key, .. } | Edit::SetArray { at, key, .. } => format!("set {key} of {}", at.name()),
            Edit::RemoveKey { at, key } => format!("remove {key} from {}", at.name()),
            Edit::Insert { at, .. } => format!("add {} {}", at.kind.key(), at.id.as_deref().unwrap_or("")),
            Edit::Remove { at } => format!("delete {}", at.name()),
        }
    }
}

/// Where a TOML text stops parsing: the 1-based line and the parser's message. `None` when the
/// text parses.
pub fn parse_error(text: &str) -> Option<(u32, String)> {
    match text.parse::<DocumentMut>() {
        Ok(_) => None,
        Err(e) => Some((error_line(text, &e), e.message().to_string())),
    }
}

fn error_line(text: &str, e: &TomlError) -> u32 {
    e.span().map_or(1, |s| crate::pack::load::line_of(text, s.start))
}

/// The table of `at` in `doc`: the `[hero]` table, or the `[[kind]]` entry with the locator's id
/// (or its index when it has none).
fn table_mut<'d>(doc: &'d mut DocumentMut, at: &Locator) -> Result<&'d mut Table, String> {
    let key = at.kind.key();
    if at.kind == Kind::Hero {
        return match doc.get_mut(key) {
            Some(Item::Table(t)) => Ok(t),
            Some(_) => Err("[hero] is not a table".to_string()),
            None => Err("the map has no [hero] table".to_string()),
        };
    }
    let Some(Item::ArrayOfTables(entries)) = doc.get_mut(key) else {
        return Err(format!("the map has no [[{key}]] entries"));
    };
    let pos = match &at.id {
        Some(id) => entries
            .iter()
            .position(|t| t.get("id").and_then(Item::as_str) == Some(id.as_str()))
            .ok_or_else(|| format!("no [[{key}]] with id \"{id}\""))?,
        None => at.index,
    };
    entries.get_mut(pos).ok_or_else(|| format!("no [[{key}]] entry {}", pos + 1))
}

/// Replaces the value of `key` in `t`, keeping the old value's layout (its spacing and a
/// trailing comment), or adds the key at the end of the table when it is not there.
fn put(t: &mut Table, key: &str, mut new: Value) {
    match t.get_mut(key) {
        Some(item) => {
            if let Some(old) = item.as_value() {
                *new.decor_mut() = old.decor().clone();
            }
            *item = Item::Value(new);
        }
        None => {
            t.insert(key, Item::Value(new));
        }
    }
}

/// `[x, y]` as a TOML array.
fn cell_value(x: i32, y: i32) -> Value {
    let mut a = Array::new();
    a.push(i64::from(x));
    a.push(i64::from(y));
    Value::Array(a)
}

/// The edit applied to the text of its map file. The text must parse (see [`parse_error`]); the
/// result is the new text. An edit that names a key the format does not have, a table that is
/// not there, or a negative cell is an error, and the text is not changed.
pub fn apply_to_text(text: &str, edit: &Edit) -> Result<String, String> {
    if let Edit::Insert { at, fragment } = edit {
        return insert_table(text, at, fragment);
    }
    if let Edit::Remove { at } = edit {
        if at.kind == Kind::Hero {
            return Err("the hero cannot be removed: every map has one".to_string());
        }
        let r = find_span(text, at)?;
        return Ok(remove_lines(text, r));
    }
    let mut doc: DocumentMut = text.parse().map_err(|e: TomlError| format!("line {}: {}", error_line(text, &e), e.message()))?;
    match edit {
        Edit::SetCell { at, cell: (x, y) } => {
            if *x < 0 || *y < 0 {
                return Err(format!("cell [{x}, {y}] is outside the map"));
            }
            let t = table_mut(&mut doc, at)?;
            put(t, "cell", cell_value(*x, *y));
        }
        Edit::SetValue { at, key, value } => {
            if !at.kind.keys().contains(&key.as_str()) {
                return Err(format!("[[{}]] has no key `{key}`", at.kind.key()));
            }
            let t = table_mut(&mut doc, at)?;
            put(t, key, value.clone());
        }
        Edit::SetArray { at, key, items } => {
            if !at.kind.keys().contains(&key.as_str()) {
                return Err(format!("[[{}]] has no key `{key}`", at.kind.key()));
            }
            let t = table_mut(&mut doc, at)?;
            let multiline = t.get(key).and_then(Item::as_array).is_some_and(|a| a.to_string().contains('\n'));
            put(t, key, array_value(items.clone(), multiline));
        }
        Edit::RemoveKey { at, key } => {
            if !at.kind.keys().contains(&key.as_str()) {
                return Err(format!("[[{}]] has no key `{key}`", at.kind.key()));
            }
            // Removed as text, not through the document: `toml_edit` would drop the comment lines
            // above the key with it.
            return remove_key_lines(text, at, key);
        }
        Edit::Insert { .. } | Edit::Remove { .. } => unreachable!("handled above"),
    }
    Ok(doc.to_string())
}

/// The text without the lines of `key` in the table `at` (the comment lines above it stay).
fn remove_key_lines(text: &str, at: &Locator, key: &str) -> Result<String, String> {
    let doc = Document::parse(text).map_err(|e| format!("line {}: {}", error_line(text, &e), e.message()))?;
    let t = table_ref(&doc, at)?;
    let (k, item) = t.get_key_value(key).ok_or_else(|| format!("{} has no `{key}`", at.name()))?;
    let (Some(ks), Some(is)) = (k.span(), item.span()) else {
        return Err(format!("`{key}` of {} has no place in the file", at.name()));
    };
    let start = text[..ks.start].rfind('\n').map_or(0, |i| i + 1);
    let end = line_end(text, is.end.max(ks.end));
    Ok(format!("{}{}", &text[..start], &text[end..]))
}

/// The table `at` of a parsed map file (the read-only twin of `table_mut`).
pub fn table_ref<'d, S>(doc: &'d Document<S>, at: &Locator) -> Result<&'d Table, String> {
    let key = at.kind.key();
    if at.kind == Kind::Hero {
        return match doc.get(key) {
            Some(Item::Table(t)) => Ok(t),
            _ => Err("the map has no [hero] table".to_string()),
        };
    }
    let Some(Item::ArrayOfTables(entries)) = doc.get(key) else {
        return Err(format!("the map has no [[{key}]] entries"));
    };
    let pos = match &at.id {
        Some(id) => entries
            .iter()
            .position(|t| t.get("id").and_then(Item::as_str) == Some(id.as_str()))
            .ok_or_else(|| format!("no [[{key}]] with id \"{id}\""))?,
        None => at.index,
    };
    entries.get(pos).ok_or_else(|| format!("no [[{key}]] entry {}", pos + 1))
}

/// An array of `items`, one item to a line (four spaces in, a trailing comma) when `multiline`.
pub fn array_value(items: Vec<Value>, multiline: bool) -> Value {
    let mut a = Array::new();
    for item in items {
        a.push(item);
    }
    if multiline && !a.is_empty() {
        for item in a.iter_mut() {
            item.decor_mut().set_prefix("\n    ");
        }
        a.set_trailing_comma(true);
        a.set_trailing("\n");
    }
    Value::Array(a)
}

/// The byte offset just after the line that holds `pos` (the text's end when it is the last line).
fn line_end(text: &str, pos: usize) -> usize {
    text[pos.min(text.len())..].find('\n').map_or(text.len(), |i| pos + i + 1)
}

/// The byte range of the table `at` in `text`: the span of its header through its last value.
fn find_span(text: &str, at: &Locator) -> Result<Range<usize>, String> {
    let all = spans(&at.file, text)?;
    span_index(&all, at).map(|i| all[i].1.clone()).ok_or_else(|| format!("{} is not in the file", at.name()))
}

/// The text without the lines of `r`: from the line of its start through the line of its end. A blank
/// line that stood above the table and one below it are not both kept.
fn remove_lines(text: &str, r: Range<usize>) -> String {
    let lines = removed_lines(text, r);
    format!("{}{}", &text[..lines.start], &text[lines.end..])
}

/// The byte range [`remove_lines`] takes out for the table range `r`.
fn removed_lines(text: &str, r: Range<usize>) -> Range<usize> {
    let start = text[..r.start].rfind('\n').map_or(0, |i| i + 1);
    let mut end = line_end(text, r.end);
    if text[..start].ends_with("\n\n") && text[end..].starts_with('\n') {
        end += 1;
    }
    start..end
}

/// The text with `fragment` appended after the last table of the kind of `at` (after its line, and
/// after a `# --- end generated ---` line that follows it). A table of the kind must not be missing
/// its place: with no table of the kind the fragment goes at the end of the file.
fn insert_table(text: &str, at: &Locator, fragment: &str) -> Result<String, String> {
    if at.kind == Kind::Hero {
        return Err("the hero is not added: every map has one".to_string());
    }
    let all = spans(&at.file, text)?;
    splice_table(text, &all, at, &with_eol(text, fragment)).map(|s| s.text)
}

/// The line ending of a text: `\r\n` when it has one, else `\n`.
fn eol_of(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// `fragment` with the line ends of `text`, so an inserted table does not leave `\n` lines in a CRLF file.
fn with_eol(text: &str, fragment: &str) -> String {
    let lf = fragment.replace("\r\n", "\n");
    match eol_of(text) {
        "\r\n" => lf.replace('\n', "\r\n"),
        _ => lf,
    }
}

/// The text `insert_table` makes, from the spans of `text`, and where it put things: the offset
/// `at_end` the fragment's text was spliced in at (in `text`), and `fragment_at` where the fragment
/// starts in the new text.
struct Splice {
    text: String,
    at_end: usize,
    fragment_at: usize,
}

fn splice_table(text: &str, all: &[(Locator, Range<usize>)], at: &Locator, fragment: &str) -> Result<Splice, String> {
    if at.kind == Kind::Hero {
        return Err("the hero is not added: every map has one".to_string());
    }
    let last = all.iter().filter(|(l, _)| l.kind == at.kind).map(|(_, r)| r.end).max();
    let mut pos = match last {
        Some(end) => {
            let after = line_end(text, end);
            if text[after..].lines().next().is_some_and(|l| l.trim_start().starts_with("# --- end generated")) {
                line_end(text, after)
            } else {
                after
            }
        }
        None => text.len(),
    };
    if pos > text.len() {
        pos = text.len();
    }
    // The fragment's line ends are the text's (see `with_eol`): the separators are too.
    let eol = eol_of(text);
    let mut out = String::with_capacity(text.len() + fragment.len() + 4);
    out.push_str(&text[..pos]);
    if !out.is_empty() {
        if !out.ends_with('\n') {
            out.push_str(eol);
        }
        if !out.ends_with(&format!("{eol}{eol}")) {
            out.push_str(eol);
        }
    }
    let fragment_at = out.len();
    out.push_str(fragment);
    if !fragment.ends_with('\n') {
        out.push_str(eol);
    }
    let rest = &text[pos..];
    if !rest.is_empty() && !rest.starts_with('\n') && !rest.starts_with("\r\n") {
        out.push_str(eol);
    }
    out.push_str(rest);
    Ok(Splice { text: out, at_end: pos, fragment_at })
}

/// The tables a fragment holds, when they are all tables of the kind of `at` and the fragment starts
/// with a table (so no key of it can end up in another table once spliced): their ids and their byte
/// ranges in the fragment, in order. `None` for any other fragment (it then takes the full path).
fn fragment_tables(at: &Locator, fragment: &str) -> Option<Vec<(Option<String>, Range<usize>)>> {
    if !fragment.trim_start().starts_with('[') {
        return None;
    }
    let all = spans(&at.file, fragment).ok()?;
    if all.is_empty() || all.iter().any(|(l, _)| l.kind != at.kind) {
        return None;
    }
    Some(all.into_iter().map(|(l, r)| (l.id, r)).collect())
}

/// What a fast edit did to the tables of its kind, for the caches kept beside the spans (the object
/// rows of the brush tools). The indices are the kind's, in file order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shift {
    /// The table `index` of `kind` is gone; the tables of its kind after it are one lower.
    Removed { kind: Kind, index: usize },
    /// Tables of `kind` were added after the others: `first` is the index of the first one, and
    /// `fragment` is the text they were made of.
    Added { kind: Kind, first: usize, fragment: String },
    /// The table `index` of `kind` has the text `fragment` now (its id may have changed).
    Changed { kind: Kind, index: usize, fragment: String },
}

/// Moves the spans from byte `from` on by `delta` bytes (the text after an edit at `from`).
fn shift_from(spans: &mut [(Locator, Range<usize>)], from: usize, delta: isize) {
    for (_, r) in spans.iter_mut() {
        if r.start >= from {
            r.start = (r.start as isize + delta) as usize;
            r.end = (r.end as isize + delta) as usize;
        }
    }
}

/// The index in `all` of the table `at` (the same rule as `find_span`).
fn span_index(all: &[(Locator, Range<usize>)], at: &Locator) -> Option<usize> {
    all.iter().position(|(l, _)| l.kind == at.kind && (at.id.is_some() && l.id == at.id || at.id.is_none() && l.index == at.index))
}

/// Applies a fast edit (`Insert`, `Remove`, `SetCell`, `SetValue`, `SetArray`, `RemoveKey`) to `text`
/// through its table spans, without parsing the whole text: the same text `apply_to_text` gives, and
/// `spans` moved to the new text (the spans after the edit shift, the edited table's span is read
/// again from its own text). Returns the new text and what changed. `None` when the fast path does
/// not take the edit (the hero, a table not found, a fragment that is not plain tables, a key the
/// table does not have yet): the caller then takes the full path, and `spans` is not changed.
pub fn edit_in_place(text: &str, spans: &mut Vec<(Locator, Range<usize>)>, edit: &Edit) -> Option<(String, Shift)> {
    match edit {
        Edit::Insert { at, fragment } => insert_fast(text, spans, at, fragment),
        Edit::Remove { at } => remove_fast(text, spans, at),
        Edit::SetCell { .. } | Edit::SetValue { .. } | Edit::SetArray { .. } | Edit::RemoveKey { .. } => table_fast(text, spans, edit),
    }
}

/// The insert of `edit` (an `Edit::Insert`) through the spans: see [`edit_in_place`].
pub fn insert_in_place(text: &str, spans: &mut Vec<(Locator, Range<usize>)>, edit: &Edit) -> Result<Option<String>, String> {
    Ok(match edit {
        Edit::Insert { at, fragment } => insert_fast(text, spans, at, fragment).map(|(t, _)| t),
        _ => None,
    })
}

fn insert_fast(text: &str, spans: &mut Vec<(Locator, Range<usize>)>, at: &Locator, fragment: &str) -> Option<(String, Shift)> {
    if at.kind == Kind::Hero {
        return None;
    }
    let fragment = with_eol(text, fragment);
    let fragment = fragment.as_str();
    let tables = fragment_tables(at, fragment)?;
    let first = spans.iter().filter(|(l, _)| l.kind == at.kind).count();
    let done = splice_table(text, spans, at, fragment).ok()?;
    let delta = done.text.len() as isize - text.len() as isize;
    shift_from(spans, done.at_end, delta);
    for (j, (id, r)) in tables.into_iter().enumerate() {
        let new = (
            Locator { file: at.file.clone(), kind: at.kind, id, index: first + j },
            r.start + done.fragment_at..r.end + done.fragment_at,
        );
        let pos = spans.partition_point(|(_, r)| r.start < new.1.start);
        spans.insert(pos, new);
    }
    Some((done.text, Shift::Added { kind: at.kind, first, fragment: fragment.to_string() }))
}

fn remove_fast(text: &str, spans: &mut Vec<(Locator, Range<usize>)>, at: &Locator) -> Option<(String, Shift)> {
    if at.kind == Kind::Hero {
        return None;
    }
    let i = span_index(spans, at)?;
    let (index, r) = (spans[i].0.index, spans[i].1.clone());
    let new = remove_lines(text, r.clone());
    let delta = new.len() as isize - text.len() as isize;
    spans.remove(i);
    shift_from(spans, r.end, delta);
    for (l, _) in spans.iter_mut() {
        if l.kind == at.kind && l.index > index {
            l.index -= 1;
        }
    }
    Some((new, Shift::Removed { kind: at.kind, index }))
}

/// The key an edit sets or removes, which the table must have already (a new key is appended by
/// `toml_edit` at the end of the table, a layout the fast path does not reproduce).
/// Removes several tables of one text in one pass: the same text, the same spans and the same `Shift`s
/// as [`edit_in_place`] gives for an `Edit::Remove` of each table in the order given, but the text is
/// edited in place (no copy per table). `None` (and `spans` unchanged) when one of the tables is the
/// hero or is not found: the caller then goes table by table.
pub fn remove_all_in_place(text: &str, spans: &mut Vec<(Locator, Range<usize>)>, ats: &[Locator]) -> Option<(String, Vec<Shift>)> {
    if ats.iter().any(|at| at.kind == Kind::Hero) {
        return None;
    }
    let mut work = spans.clone();
    let mut text = text.to_string();
    let mut shifts = Vec::with_capacity(ats.len());
    for at in ats {
        let i = span_index(&work, at)?;
        let (index, r) = (work[i].0.index, work[i].1.clone());
        let lines = removed_lines(&text, r.clone());
        let delta = lines.len() as isize;
        text.replace_range(lines, "");
        work.remove(i);
        shift_from(&mut work, r.end, -delta);
        for (l, _) in work.iter_mut() {
            if l.kind == at.kind && l.index > index {
                l.index -= 1;
            }
        }
        shifts.push(Shift::Removed { kind: at.kind, index });
    }
    *spans = work;
    Some((text, shifts))
}

fn key_of(edit: &Edit) -> Option<&str> {
    match edit {
        Edit::SetCell { .. } => Some("cell"),
        Edit::SetValue { key, .. } | Edit::SetArray { key, .. } => Some(key),
        _ => None,
    }
}

/// `edit` with its table replaced by `at`.
fn with_locator(edit: &Edit, at: Locator) -> Edit {
    match edit {
        Edit::SetCell { cell, .. } => Edit::SetCell { at, cell: *cell },
        Edit::SetValue { key, value, .. } => Edit::SetValue { at, key: key.clone(), value: value.clone() },
        Edit::SetArray { key, items, .. } => Edit::SetArray { at, key: key.clone(), items: items.clone() },
        Edit::RemoveKey { key, .. } => Edit::RemoveKey { at, key: key.clone() },
        other => other.clone(),
    }
}

/// A value or key edit of one table: the table's text (from its header through its line end, so a
/// key removed last keeps its line break) is edited alone by `apply_to_text`, and spliced back.
fn table_fast(text: &str, spans: &mut [(Locator, Range<usize>)], edit: &Edit) -> Option<(String, Shift)> {
    // A document's printing ends with a line break (`toml_edit` adds one to a text without it) and has
    // Unix line ends (a Windows text is printed back with `\n` alone), which a splice of one table does
    // not do for the rest of the text: such a text takes the full path.
    if !text.ends_with('\n') || text.contains('\r') {
        return None;
    }
    let at = edit.locator();
    let i = span_index(spans, at)?;
    let (old, r) = (spans[i].0.clone(), spans[i].1.clone());
    let end = line_end(text, r.end);
    let local = Locator { index: 0, ..at.clone() };
    let frag = &text[r.start..end];
    if let Some(key) = key_of(edit) {
        let doc = Document::parse(frag).ok()?;
        table_ref(&doc, &local).ok()?.get(key)?;
    }
    let new_frag = apply_to_text(frag, &with_locator(edit, local)).ok()?;
    let [(new_at, nr)] = spans_of_one(&at.file, &new_frag)?;
    let new = (Locator { file: at.file.clone(), kind: at.kind, id: new_at.id, index: old.index }, r.start + nr.start..r.start + nr.end);
    let new_text = format!("{}{}{}", &text[..r.start], new_frag, &text[end..]);
    let delta = new_text.len() as isize - text.len() as isize;
    spans[i] = new;
    shift_from(spans, end, delta);
    Some((new_text, Shift::Changed { kind: at.kind, index: old.index, fragment: new_frag }))
}

/// Several table edits of one text in one splice: the same text, and the same `Shift`s (one per changed
/// table, in file order), as [`edit_in_place`] gives for the edits one after the other, but the text is
/// built once and `spans` are moved once. Only `SetCell`, `SetValue`, `SetArray` and `RemoveKey` edits
/// that keep their table's `id` take this path. `None` (and `spans` unchanged) when an edit is of
/// another kind or the one-by-one path would not take one of them: the caller then goes edit by edit.
pub fn edit_batch_in_place(text: &str, spans: &mut Vec<(Locator, Range<usize>)>, edits: &[Edit]) -> Option<(String, Vec<Shift>)> {
    // The same precondition as `table_fast`, checked once for the whole batch.
    if !text.ends_with('\n') || text.contains('\r') {
        return None;
    }
    // The first table of each kind and index, for the edits that name a table by its index (a batch of
    // a big map names thousands): the same table `span_index` finds.
    let mut first: HashMap<(Kind, usize), usize> = HashMap::new();
    for (pos, (l, _)) in spans.iter().enumerate() {
        first.entry((l.kind, l.index)).or_insert(pos);
    }
    let mut groups: BTreeMap<usize, Vec<&Edit>> = BTreeMap::new();
    for edit in edits {
        let changes_id = matches!(edit, Edit::SetValue { key, .. } | Edit::SetArray { key, .. } | Edit::RemoveKey { key, .. } if key.as_str() == "id");
        if changes_id || !matches!(edit, Edit::SetCell { .. } | Edit::SetValue { .. } | Edit::SetArray { .. } | Edit::RemoveKey { .. }) {
            return None;
        }
        let at = edit.locator();
        let span = match at.id {
            None => *first.get(&(at.kind, at.index))?,
            Some(_) => span_index(spans, at)?,
        };
        groups.entry(span).or_default().push(edit);
    }
    // Each changed table's fragment, edited as `table_fast` edits it, one edit after the other.
    let mut pieces: Vec<BatchPiece> = Vec::with_capacity(groups.len());
    for (span, group) in groups {
        let (old, r) = (spans[span].0.clone(), spans[span].1.clone());
        let end = line_end(text, r.end);
        let local = Locator { index: 0, ..group[0].locator().clone() };
        let mut frag = text[r.start..end].to_string();
        // A key the table does not have yet is appended at the table's end, as the whole text's edit
        // appends it (the fragment ends with the table): the batch takes that too.
        for edit in group {
            frag = apply_to_text(&frag, &with_locator(edit, local.clone())).ok()?;
        }
        let [(new_at, inner)] = spans_of_one(&old.file, &frag)?;
        // The next edit of the one-by-one path would end this table where this fragment ends.
        if line_end(&frag, inner.end) != frag.len() {
            return None;
        }
        pieces.push(BatchPiece { span, start: r.start, end, fragment: frag, inner, id: new_at.id, kind: old.kind, index: old.index });
    }
    // The new text: the fragments in place of the old ones, the rest as it is. The spans after each
    // fragment move by the change of the fragments before them.
    let mut out = String::with_capacity(text.len() + 64);
    let mut cursor = 0;
    let mut shifts = Vec::with_capacity(pieces.len());
    let mut new_spans = Vec::with_capacity(spans.len());
    let (mut shift, mut next, mut last_end) = (0isize, 0usize, 0usize);
    for (j, (loc, r)) in spans.iter().enumerate() {
        if next < pieces.len() && pieces[next].span == j {
            let p = &pieces[next];
            let at = (p.start as isize + shift) as usize;
            out.push_str(&text[cursor..p.start]);
            out.push_str(&p.fragment);
            cursor = p.end;
            let loc = Locator { file: loc.file.clone(), kind: p.kind, id: p.id.clone(), index: p.index };
            new_spans.push((loc, at + p.inner.start..at + p.inner.end));
            shift += p.fragment.len() as isize - (p.end - p.start) as isize;
            shifts.push(Shift::Changed { kind: p.kind, index: p.index, fragment: p.fragment.clone() });
            last_end = p.end;
            next += 1;
        } else {
            // A table that is not edited must lie outside the fragments.
            if r.start < last_end || next < pieces.len() && pieces[next].start < r.end {
                return None;
            }
            new_spans.push((loc.clone(), (r.start as isize + shift) as usize..(r.end as isize + shift) as usize));
        }
    }
    out.push_str(&text[cursor..]);
    *spans = new_spans;
    Some((out, shifts))
}

/// One table of an edit batch: its span (the index in the spans), the byte range of its fragment in the
/// old text, the new fragment, the table's range in it, and its new id.
struct BatchPiece {
    span: usize,
    start: usize,
    end: usize,
    fragment: String,
    inner: Range<usize>,
    id: Option<String>,
    kind: Kind,
    index: usize,
}

/// The one table of `kind`-only spans a fragment holds, as its span list (`None` for any other).
fn spans_of_one(file: &str, fragment: &str) -> Option<[(Locator, Range<usize>); 1]> {
    spans(file, fragment).ok()?.try_into().ok()
}

/// The byte range of a table: from its header through the end of its last key or value, its
/// sub-tables' keys included. The comments above a table are not in it. `toml_edit` gives only
/// the header's span, so the body's end is the largest end of its keys and values.
fn table_range(t: &Table) -> Option<Range<usize>> {
    let header = t.span()?;
    Some(header.start..body_end(t, header.end))
}

/// The largest end of the keys and values of `t`, sub-tables (`[a.b]`, `[[a.b]]`) included, each
/// read the same way: a sub-table's span is its header only, so its keys are found through it.
/// `end` is the end so far; the result is never smaller.
fn body_end(t: &Table, mut end: usize) -> usize {
    for (key, item) in t.iter() {
        if let Some((k, _)) = t.get_key_value(key) {
            end = end.max(k.span().map_or(0, |r| r.end));
        }
        end = end.max(item.span().map_or(0, |r| r.end));
        match item {
            Item::Table(sub) => end = body_end(sub, end),
            Item::ArrayOfTables(entries) => {
                for sub in entries.iter() {
                    end = body_end(sub, end);
                }
            }
            _ => {}
        }
    }
    end
}

/// The byte range of each table the studio knows in a map file's text (its header through its
/// last key), in file order. The hero's is `[hero]`'s; a `[[kind]]` entry's is its own. Ranges
/// do not overlap. An error with the line when the text does not parse.
pub fn spans(file: &str, text: &str) -> Result<Vec<(Locator, Range<usize>)>, String> {
    let doc = Document::parse(text).map_err(|e| format!("line {}: {}", error_line(text, &e), e.message()))?;
    Ok(spans_in(file, &doc))
}

/// [`spans`] of a text that is parsed already: `doc` is its parse (the root table of `text`).
pub fn spans_in(file: &str, doc: &Table) -> Vec<(Locator, Range<usize>)> {
    let mut out = Vec::new();
    for kind in [Kind::Hero, Kind::Building, Kind::Army, Kind::Point, Kind::Object] {
        match doc.get(kind.key()) {
            Some(Item::Table(t)) if kind == Kind::Hero => {
                if let Some(r) = table_range(t) {
                    out.push((Locator { file: file.to_string(), kind, id: None, index: 0 }, r));
                }
            }
            Some(Item::ArrayOfTables(entries)) => {
                for (index, t) in entries.iter().enumerate() {
                    if let Some(r) = table_range(t) {
                        let id = t.get("id").and_then(Item::as_str).map(str::to_string);
                        out.push((Locator { file: file.to_string(), kind, id, index }, r));
                    }
                }
            }
            _ => {}
        }
    }
    out.sort_by_key(|(_, r)| r.start);
    out
}

/// The table that holds byte `offset` of the map file's text, if any.
pub fn locator_at(file: &str, text: &str, offset: usize) -> Option<Locator> {
    spans(file, text).ok()?.into_iter().find(|(_, r)| r.contains(&offset)).map(|(l, _)| l)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "title = \"x\"\n\n# the hero\n[hero]\ncell = [1, 2] # start\n\n[[army]]\nid = \"toll\"\ncell = [5, 6]\n\n[[point]]\ncell = [9, 9]\n";

    fn loc(kind: Kind, id: Option<&str>, index: usize) -> Locator {
        Locator { file: "maps/x/map.toml".into(), kind, id: id.map(str::to_string), index }
    }

    #[test]
    fn set_cell_changes_one_value_and_keeps_the_trailing_comment() {
        let edit = Edit::SetCell { at: loc(Kind::Hero, None, 0), cell: (3, 4) };
        let out = apply_to_text(SAMPLE, &edit).unwrap();
        assert_eq!(out, SAMPLE.replace("cell = [1, 2] # start", "cell = [3, 4] # start"));
    }

    #[test]
    fn set_cell_finds_an_army_by_its_id() {
        let edit = Edit::SetCell { at: loc(Kind::Army, Some("toll"), 0), cell: (7, 8) };
        let out = apply_to_text(SAMPLE, &edit).unwrap();
        assert!(out.contains("id = \"toll\"\ncell = [7, 8]\n"), "{out}");
        let missing = Edit::SetCell { at: loc(Kind::Army, Some("nope"), 0), cell: (7, 8) };
        assert!(apply_to_text(SAMPLE, &missing).unwrap_err().contains("nope"));
    }

    #[test]
    fn set_value_refuses_a_key_the_format_does_not_have() {
        let edit = Edit::SetValue { at: loc(Kind::Army, Some("toll"), 0), key: "colour".into(), value: Value::from("red") };
        let err = apply_to_text(SAMPLE, &edit).unwrap_err();
        assert!(err.contains("colour"), "{err}");
        let ok = Edit::SetValue { at: loc(Kind::Army, Some("toll"), 0), key: "gold".into(), value: Value::from(40_i64) };
        let out = apply_to_text(SAMPLE, &ok).unwrap();
        assert!(out.contains("id = \"toll\""), "{out}");
    }

    #[test]
    fn a_negative_cell_is_refused() {
        let edit = Edit::SetCell { at: loc(Kind::Point, None, 0), cell: (-1, 3) };
        assert!(apply_to_text(SAMPLE, &edit).is_err());
    }

    #[test]
    fn spans_are_disjoint_and_locate_the_tables() {
        let s = spans("maps/x/map.toml", SAMPLE).unwrap();
        assert_eq!(s.len(), 3);
        for w in s.windows(2) {
            assert!(w[0].1.end <= w[1].1.start, "disjoint");
        }
        assert!(s.iter().all(|(_, r)| r.end <= SAMPLE.len()));
        let at = SAMPLE.find("id = \"toll\"").unwrap();
        assert_eq!(locator_at("maps/x/map.toml", SAMPLE, at).unwrap(), loc(Kind::Army, Some("toll"), 0));
        // A comment above the hero's header belongs to no table.
        assert_eq!(locator_at("maps/x/map.toml", SAMPLE, SAMPLE.find("# the hero").unwrap()), None);
        assert_eq!(locator_at("maps/x/map.toml", SAMPLE, 0), None, "a root key is not a table");
    }

    #[test]
    fn a_broken_text_has_no_spans_and_says_where() {
        let broken = "[[army]\nid = 1\n";
        assert!(spans("maps/x/map.toml", broken).is_err());
        let (line, _) = parse_error(broken).unwrap();
        assert_eq!(line, 1);
        assert!(parse_error(SAMPLE).is_none());
    }

    /// Tables with sub-tables (`[building.ext.dtm]`), a comment between two tables, and a sub-table
    /// of an army followed by nothing.
    const SUB: &str = "title = \"x\"\n\n[[building]]\nid = \"a\"\ncell = [1, 1]\n\n[building.ext.dtm]\nkind = \"x\"\naggression = 3\n\n# the army\n[[army]]\nid = \"toll\"\ncell = [5, 6]\n\n[army.ext.dtm]\nfoo = 1\n";

    fn building_b() -> String {
        "[[building]]\nid = \"b\"\ntype = \"village\"\ncell = [2, 2]\n".to_string()
    }

    #[test]
    fn a_table_with_a_sub_table_ends_after_the_sub_tables_keys() {
        let spans = spans("maps/x/map.toml", SUB).unwrap();
        let building = &spans[0];
        assert_eq!(building.0, loc(Kind::Building, Some("a"), 0));
        assert_eq!(&SUB[building.1.clone()], "[[building]]\nid = \"a\"\ncell = [1, 1]\n\n[building.ext.dtm]\nkind = \"x\"\naggression = 3");
        let army = spans.iter().find(|(l, _)| l.kind == Kind::Army).unwrap();
        assert_eq!(&SUB[army.1.clone()], "[[army]]\nid = \"toll\"\ncell = [5, 6]\n\n[army.ext.dtm]\nfoo = 1");
    }

    #[test]
    fn an_insert_after_a_table_with_a_sub_table_goes_after_its_keys() {
        let edit = Edit::Insert { at: loc(Kind::Building, Some("b"), 0), fragment: building_b() };
        let out = apply_to_text(SUB, &edit).unwrap();
        let want = "title = \"x\"\n\n[[building]]\nid = \"a\"\ncell = [1, 1]\n\n[building.ext.dtm]\nkind = \"x\"\naggression = 3\n\n[[building]]\nid = \"b\"\ntype = \"village\"\ncell = [2, 2]\n\n# the army\n[[army]]\nid = \"toll\"\ncell = [5, 6]\n\n[army.ext.dtm]\nfoo = 1\n";
        assert_eq!(out, want);
        // The fast path (the cached spans) gives the same text and spans as the full path.
        let mut cached = spans("maps/x/map.toml", SUB).unwrap();
        let fast = edit_in_place(SUB, &mut cached, &edit).expect("the fast path takes the insert").0;
        assert_eq!(fast, want);
        assert_eq!(cached, spans("maps/x/map.toml", want).unwrap());
    }

    #[test]
    fn an_insert_after_an_army_with_a_sub_table_goes_at_the_end() {
        let fragment = "[[army]]\nid = \"b\"\ncell = [3, 3]\n".to_string();
        let edit = Edit::Insert { at: loc(Kind::Army, Some("b"), 0), fragment };
        let out = apply_to_text(SUB, &edit).unwrap();
        assert_eq!(out, format!("{SUB}\n[[army]]\nid = \"b\"\ncell = [3, 3]\n"));
    }

    #[test]
    fn a_remove_takes_the_sub_table_with_its_table() {
        let edit = Edit::Remove { at: loc(Kind::Building, Some("a"), 0) };
        let out = apply_to_text(SUB, &edit).unwrap();
        assert_eq!(out, "title = \"x\"\n\n# the army\n[[army]]\nid = \"toll\"\ncell = [5, 6]\n\n[army.ext.dtm]\nfoo = 1\n");
    }

    #[test]
    fn a_set_cell_keeps_the_sub_table() {
        let edit = Edit::SetCell { at: loc(Kind::Building, Some("a"), 0), cell: (9, 9) };
        let out = apply_to_text(SUB, &edit).unwrap();
        assert_eq!(out, SUB.replace("cell = [1, 1]", "cell = [9, 9]"));
        let mut cached = spans("maps/x/map.toml", SUB).unwrap();
        let fast = edit_in_place(SUB, &mut cached, &edit).expect("the fast path takes the move").0;
        assert_eq!(fast, out);
    }

    #[test]
    fn labels_name_the_table() {
        assert_eq!(Edit::SetCell { at: loc(Kind::Army, Some("toll"), 0), cell: (0, 0) }.label(), "move army toll");
        assert_eq!(Edit::SetCell { at: loc(Kind::Hero, None, 0), cell: (0, 0) }.label(), "move hero");
        assert_eq!(Edit::SetCell { at: loc(Kind::Point, None, 1), cell: (0, 0) }.label(), "move point #2");
    }

    #[test]
    fn a_batch_of_table_edits_is_the_text_of_the_edits_one_by_one() {
        let text = "title = \"x\" # the title\n\n# first\n[[object]]\nkind = \"trees\"   # odd spacing\ncell=[1,2]\n\n[[object]]\nkind = \"hills\"\ncell = [3, 4]\nsprite = 7\n# between\n[[object]]\n  kind = \"trees\"\n  cell = [5, 6]\n  sprite = 96\n";
        let file = "maps/x/map.toml";
        let obj = |i| Locator { file: file.into(), kind: Kind::Object, id: None, index: i };
        let edits = vec![
            Edit::SetValue { at: obj(0), key: "kind".into(), value: Value::from("dead_trees") },
            Edit::SetValue { at: obj(0), key: "sprite".into(), value: Value::from(99_i64) },
            Edit::SetValue { at: obj(1), key: "kind".into(), value: Value::from("dead_trees") },
            Edit::SetCell { at: obj(2), cell: (9, 9) },
        ];
        let mut want = text.to_string();
        for e in &edits {
            want = apply_to_text(&want, e).unwrap();
        }
        let mut cached = spans(file, text).unwrap();
        let (got, shifts) = edit_batch_in_place(text, &mut cached, &edits).expect("the batch takes these edits");
        assert_eq!(got, want);
        assert_eq!(cached, spans(file, &got).unwrap(), "the spans of the new text");
        assert_eq!(shifts.len(), 3, "one shift per changed table");
    }

    #[test]
    fn removing_many_tables_in_one_pass_is_the_text_of_the_removals_one_by_one() {
        // Blank lines above and below, comment lines, odd spacing, a table at the end of the file.
        let text = "title = \"x\"\n\n# first\n[[object]]\nkind = \"trees\"   # odd spacing\ncell=[1,2]\n\n\n[[object]]\nkind = \"hills\"\ncell = [3, 4]\n# between\n[[object]]\n  kind = \"trees\"\n  cell = [5, 6]\n\n[[object]]\nkind = \"fires\"\ncell = [7, 8]\n\n# tail\n";
        let file = "maps/x/map.toml";
        let obj = |i| Locator { file: file.into(), kind: Kind::Object, id: None, index: i };
        // Last to first, as the studio removes a marquee's tables; some sets skip a table in between.
        for doomed in [vec![3, 2, 0], vec![1], vec![3, 1, 0], vec![2, 1]] {
            let ats: Vec<Locator> = doomed.iter().map(|&i| obj(i)).collect();
            let want = ats.iter().fold(text.to_string(), |t, at| apply_to_text(&t, &Edit::Remove { at: at.clone() }).unwrap());
            let (mut step_text, mut step_spans, mut step_shifts) = (text.to_string(), spans(file, text).unwrap(), Vec::new());
            for at in &ats {
                let (t, shift) = edit_in_place(&step_text, &mut step_spans, &Edit::Remove { at: at.clone() }).expect("the fast path takes it");
                step_text = t;
                step_shifts.push(shift);
            }
            let mut got_spans = spans(file, text).unwrap();
            let (got, shifts) = remove_all_in_place(text, &mut got_spans, &ats).expect("the batch takes these tables");
            assert_eq!(got, want, "the text of the removals made one by one");
            assert_eq!(got, step_text);
            assert_eq!(shifts, step_shifts, "the same shifts");
            assert_eq!(got_spans, step_spans, "the same spans");
            assert_eq!(got_spans, spans(file, &got).unwrap(), "the spans of the new text");
        }
    }

    #[test]
    fn a_batch_with_an_insert_or_a_new_id_goes_edit_by_edit() {
        let text = "[[object]]\nkind = \"trees\"\ncell = [1, 2]\n";
        let file = "maps/x/map.toml";
        let obj = Locator { file: file.into(), kind: Kind::Object, id: None, index: 0 };
        let mut cached = spans(file, text).unwrap();
        let before = cached.clone();
        let insert = Edit::Insert { at: obj.clone(), fragment: "[[object]]\nkind = \"hills\"\ncell = [3, 4]\n".into() };
        assert!(edit_batch_in_place(text, &mut cached, &[insert]).is_none());
        let remove = Edit::Remove { at: obj.clone() };
        assert!(edit_batch_in_place(text, &mut cached, &[remove]).is_none());
        let new_id = Edit::SetValue { at: obj, key: "id".into(), value: Value::from("x") };
        assert!(edit_batch_in_place(text, &mut cached, &[new_id]).is_none());
        assert_eq!(cached, before, "nothing moved when the batch is refused");
    }

    #[test]
    fn an_insert_into_a_crlf_file_writes_the_file_line_ends() {
        let text = "title = \"x\"\r\n\r\n[[object]]\r\nkind = \"trees\"\r\ncell = [1, 2]\r\nsprite = 96\r\n";
        let file = "maps/x/map.toml";
        let insert = Edit::Insert { at: Locator { file: file.into(), kind: Kind::Object, id: None, index: 0 }, fragment: "[[object]]\nkind = \"hills\"\ncell = [3, 4]\n".into() };
        let out = apply_to_text(text, &insert).unwrap();
        assert_eq!(out.replace("\r\n", "").matches('\n').count(), 0, "no lone line end: {out:?}");
        assert_eq!(out.matches("[[object]]").count(), 2);
        assert!(out.contains("sprite = 96\r\n\r\n[[object]]\r\nkind = \"hills\"\r\n"), "{out:?}");
        let mut cached = spans(file, text).unwrap();
        let (fast, _) = edit_in_place(text, &mut cached, &insert).unwrap();
        assert_eq!(fast, out, "the fast path writes the same text");
        assert_eq!(cached, spans(file, &out).unwrap());
    }
}
