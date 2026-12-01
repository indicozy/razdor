//! Diagnostics of a content package: what `razdor-pack check` reports, for people and agents.

use serde::Serialize;

/// Errors make a package unusable; warnings do not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    fn word(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

/// One problem found in a package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub severity: Severity,
    /// Package-relative path with `/` separators; empty for the package as a whole.
    pub file: String,
    /// 1-based line in `file`, when known.
    pub line: Option<u32>,
    pub message: String,
    /// What to do about it.
    pub hint: Option<String>,
    /// A stable code such as `T012`, explained by `razdor-pack explain`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// The field the problem sits in, e.g. `armies[raiders].troops[2]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

/// The diagnostics of one check, in the order they were found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub diagnostics: Vec<Diagnostic>,
}

impl Report {
    pub fn push(&mut self, severity: Severity, file: &str, line: Option<u32>, message: impl Into<String>, hint: Option<String>) {
        self.diagnostics.push(Diagnostic {
            severity,
            file: file.to_string(),
            line,
            message: message.into(),
            hint,
            code: None,
            field: None,
        });
    }

    /// Adds a diagnostic with a stable code and a field path.
    #[allow(clippy::too_many_arguments)]
    pub fn push_at(
        &mut self,
        severity: Severity,
        code: &str,
        file: &str,
        line: Option<u32>,
        field: Option<&str>,
        message: impl Into<String>,
        hint: Option<String>,
    ) {
        self.diagnostics.push(Diagnostic {
            severity,
            file: file.to_string(),
            line,
            message: message.into(),
            hint,
            code: Some(code.to_string()),
            field: field.map(str::to_string),
        });
    }

    pub fn error(&mut self, file: &str, line: Option<u32>, message: impl Into<String>) {
        self.push(Severity::Error, file, line, message, None);
    }

    pub fn error_hint(&mut self, file: &str, line: Option<u32>, message: impl Into<String>, hint: impl Into<String>) {
        self.push(Severity::Error, file, line, message, Some(hint.into()));
    }

    pub fn warning(&mut self, file: &str, line: Option<u32>, message: impl Into<String>) {
        self.push(Severity::Warning, file, line, message, None);
    }

    pub fn warning_hint(&mut self, file: &str, line: Option<u32>, message: impl Into<String>, hint: impl Into<String>) {
        self.push(Severity::Warning, file, line, message, Some(hint.into()));
    }

    /// An error with a code and a field path: `error_at("T012", "triggers/a.toml", Some(3), Some("triggers[a].then[1]"), msg, hint)`.
    #[allow(clippy::too_many_arguments)]
    pub fn error_at(
        &mut self,
        code: &str,
        file: &str,
        line: Option<u32>,
        field: Option<&str>,
        message: impl Into<String>,
        hint: Option<String>,
    ) {
        self.push_at(Severity::Error, code, file, line, field, message, hint);
    }

    /// A warning with a code and a field path; see [`Report::error_at`].
    #[allow(clippy::too_many_arguments)]
    pub fn warning_at(
        &mut self,
        code: &str,
        file: &str,
        line: Option<u32>,
        field: Option<&str>,
        message: impl Into<String>,
        hint: Option<String>,
    ) {
        self.push_at(Severity::Warning, code, file, line, field, message, hint);
    }

    pub fn errors(&self) -> usize {
        self.diagnostics.iter().filter(|d| d.severity == Severity::Error).count()
    }

    pub fn warnings(&self) -> usize {
        self.diagnostics.iter().filter(|d| d.severity == Severity::Warning).count()
    }

    pub fn has_errors(&self) -> bool {
        self.errors() > 0
    }

    /// One line per diagnostic (`error: units/a.toml:12: message (hint: …)`), then a summary.
    /// With a code the word gets it (`error[T012]: …`); with a field the location gets it
    /// (`units/a.toml:12 [armies[raiders].troops[2]]: …`).
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for d in &self.diagnostics {
            out.push_str(d.severity.word());
            if let Some(code) = &d.code {
                out.push_str(&format!("[{code}]"));
            }
            out.push_str(": ");
            if !d.file.is_empty() {
                out.push_str(&d.file);
                if let Some(line) = d.line {
                    out.push_str(&format!(":{line}"));
                }
                if let Some(field) = &d.field {
                    out.push_str(&format!(" [{field}]"));
                }
                out.push_str(": ");
            } else if let Some(field) = &d.field {
                out.push_str(&format!("[{field}]: "));
            }
            out.push_str(&d.message);
            if let Some(hint) = &d.hint {
                out.push_str(&format!(" (hint: {hint})"));
            }
            out.push('\n');
        }
        let plural = |n: usize, word: &str| if n == 1 { format!("1 {word}") } else { format!("{n} {word}s") };
        out.push_str(&format!("{}, {}\n", plural(self.errors(), "error"), plural(self.warnings(), "warning")));
        out
    }

    /// The report as JSON: `{"ok": …, "diagnostics": [{"severity", "file", "line", "message", "hint"}]}`,
    /// with `"code"` and `"field"` added to each diagnostic that has them.
    pub fn to_json(&self) -> String {
        #[derive(Serialize)]
        struct Json<'a> {
            ok: bool,
            diagnostics: &'a [Diagnostic],
        }
        let json = Json { ok: !self.has_errors(), diagnostics: &self.diagnostics };
        serde_json::to_string_pretty(&json).expect("a report serialises")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_lines_carry_location_and_hint() {
        let mut r = Report::default();
        r.error_hint("units/a.toml", Some(12), "unknown alias", "dt:knight");
        r.warning("", None, "odd entry");
        let text = r.to_text();
        assert!(text.starts_with("error: units/a.toml:12: unknown alias (hint: dt:knight)\n"));
        assert!(text.contains("warning: odd entry\n"));
        assert!(text.ends_with("1 error, 1 warning\n"));
        assert!(r.has_errors());
    }

    #[test]
    fn coded_lines_carry_code_and_field() {
        let mut r = Report::default();
        r.error_at("T012", "triggers/a.toml", Some(3), Some("triggers[a].then[1]"), "unknown unit", Some("dt:knight".into()));
        r.warning_at("M002", "", None, Some("buildings[2]"), "overlap", None);
        let text = r.to_text();
        assert!(text.starts_with("error[T012]: triggers/a.toml:3 [triggers[a].then[1]]: unknown unit (hint: dt:knight)\n"));
        assert!(text.contains("warning[M002]: [buildings[2]]: overlap\n"));
        let json = r.to_json();
        assert!(json.contains("\"code\": \"T012\""));
        assert!(json.contains("\"field\": \"buildings[2]\""));
    }

    #[test]
    fn json_omits_code_and_field_when_absent() {
        let mut r = Report::default();
        r.error("a.toml", None, "bad");
        assert!(!r.to_json().contains("\"code\""));
        assert!(!r.to_json().contains("\"field\""));
    }

    #[test]
    fn json_has_ok_flag() {
        let mut r = Report::default();
        assert!(r.to_json().contains("\"ok\": true"));
        r.error("a.toml", None, "bad");
        let json = r.to_json();
        assert!(json.contains("\"ok\": false"));
        assert!(json.contains("\"severity\": \"error\""));
    }
}

/// The warnings of an imported map, gathered by rule kind before they are emitted: one line per
/// kind per map, naming how many records it covers and the first record's place (the events the
/// original map holds), so a handful of facts do not flood the Problems tab.
#[derive(Default)]
pub(super) struct ImportedWarnings {
    /// The map's id, for the grouped message.
    map: String,
    groups: Vec<Group>,
}

struct Group {
    /// The phrase every wrapped record shares, e.g. "buildings' footprints cover water or blocked ground".
    phrase: &'static str,
    /// The hint of the single warning (the same hint as the per-record warning).
    hint: &'static str,
    /// How many records the group covers.
    count: usize,
    /// The first record's line, kept so the Studio can jump to it.
    line: Option<u32>,
    /// The first record's place, e.g. `(12, 40)`.
    place: String,
    /// The first record's own message, for a group of one.
    message: String,
}

impl ImportedWarnings {
    pub(super) fn new(map: &str) -> Self {
        Self { map: map.to_string(), groups: Vec::new() }
    }

    pub(super) fn record(&mut self, phrase: &'static str, hint: &'static str, line: Option<u32>, place: &str, message: String) {
        if let Some(g) = self.groups.iter_mut().find(|g| g.phrase == phrase) {
            g.count += 1;
            return;
        }
        self.groups.push(Group { phrase, hint, count: 1, line, place: place.to_string(), message });
    }

    /// Emits each group as one warning: the original message for a single record, a grouped line
    /// otherwise.
    pub(super) fn flush(&mut self, file: &str, r: &mut Report) {
        let groups = std::mem::take(&mut self.groups);
        for g in groups {
            if g.count == 1 {
                r.warning_hint(file, g.line, g.message, g.hint);
            } else {
                r.warning_hint(
                    file,
                    g.line,
                    format!("map `{}`: {} {}, as in the original map (first at {})", self.map, g.count, g.phrase, g.place),
                    g.hint,
                );
            }
        }
    }
}
