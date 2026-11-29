//! The one canonical writer for `.rzpack` files: fixed key order, one line per value, no serde
//! map ordering. The importer (and only it) uses these helpers.

/// A TOML basic string for `s` (escapes `\"`, `\\`, `\n`, `\r`, `\t`; everything else as-is).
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
    fn ints_and_arrays() {
        assert_eq!(int(-3), "-3");
        assert_eq!(int_array(&[1, 2, 3]), "[1, 2, 3]");
        assert_eq!(int_array(&[]), "[]");
    }
}
