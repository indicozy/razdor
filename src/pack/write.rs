//! The one canonical writer for `.rzpack` files: fixed key order, one line per value, no serde
//! map ordering. The importer (and only it) uses these helpers.

/// A TOML basic string for `s`: every control char U+0000-U+001F and U+007F as `\uXXXX`
/// (or `\b \t \n \f \r` where one exists), plus `"` and `\`; everything else as-is.
pub fn string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || c == '\u{007F}' => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// An integer as a TOML bare value (`42`, `-3`).
pub fn int(n: i64) -> String {
    n.to_string()
}

/// An array of integers: `[1, 2, 3]` (empty stays `[]`).
pub fn int_array(values: &[i64]) -> String {
    out_ints(values)
}

fn out_ints(values: &[i64]) -> String {
    format!("[{}]", values.iter().map(i64::to_string).collect::<Vec<_>>().join(", "))
}

/// `key = <value>`, one line.
pub fn line(key: &str, value: &str) -> String {
    format!("{key} = {value}")
}

/// `[table]` (a bare-name table header).
pub fn table_header(name: &str) -> String {
    format!("[{name}]")
}

/// A nested table header: `[<a>.<b>]` (bare-name segments only, e.g. `hero.ext.dtm`).
pub fn nested_table_header(path: &str) -> String {
    format!("[{path}]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_quoted_and_escaped() {
        assert_eq!(string("a\"b\\c\nd\te"), "\"a\\\"b\\\\c\\nd\\te\"");
        assert_eq!(string(""), "\"\"");
        assert_eq!(string("plain"), "\"plain\"");
    }

    #[test]
    fn any_string_survives_a_toml_round_trip() {
        let s = "a\u{0001}\u{0008}\u{000C}\u{001F}\u{007F}\u{000B}tab\t\r\nquote\"back\\slash\u{0413}\u{0434}\u{043E}\u{0442}\u{0435}\u{043B}\u{044C}\u{0430}\u{0440}🙂😀";
        let parsed: toml::Value = toml::from_str(&format!("v = {}", string(s))).expect("the written string must parse");
        assert_eq!(parsed["v"].as_str().unwrap(), s);
    }

    #[test]
    fn ints_and_arrays() {
        assert_eq!(int(-3), "-3");
        assert_eq!(int_array(&[1, 2, 3]), "[1, 2, 3]");
        assert_eq!(int_array(&[]), "[]");
    }
}
