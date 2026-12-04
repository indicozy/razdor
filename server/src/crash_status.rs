//! The admin's status of a crash group (the same `panic_loc` and `panic_msg`): resolved or not solved.
//! A resolved group's crashes received up to the mark are fixed: the dashboard leaves them out of the
//! top counts, and a crash received after the mark counts again (a regression shows). No row means
//! not solved. The POST handler is behind the dashboard session.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use axum::Form;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;

use crate::admin::{esc, session_ok};
use crate::http::ApiError;
use crate::state::AppState;

/// A crash row (alias `c`) is fixed iff its group is resolved and it was received at or before the
/// mark. Use it in a WHERE clause as `AND {NOT_FIXED}` to count only the crashes that are not fixed.
pub const NOT_FIXED: &str = "NOT EXISTS (SELECT 1 FROM crash_status s WHERE s.panic_loc = c.panic_loc AND s.panic_msg = c.panic_msg AND s.status = 'resolved' AND c.received_at <= s.set_at)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    NotSolved,
    Resolved,
}

impl Status {
    /// The form values the dashboard sends: exactly `resolved` and `not_solved`.
    pub fn parse(s: &str) -> Option<Status> {
        match s {
            "resolved" => Some(Status::Resolved),
            "not_solved" => Some(Status::NotSolved),
            _ => None,
        }
    }
}

/// Marks a group resolved (at `now`, replacing an earlier mark) or not solved (the row is deleted).
pub fn set(c: &Connection, loc: &str, msg: &str, status: Status, now: i64) -> rusqlite::Result<()> {
    match status {
        Status::Resolved => {
            c.execute(
                "INSERT INTO crash_status (panic_loc, panic_msg, status, set_at) VALUES (?1, ?2, 'resolved', ?3)
                 ON CONFLICT(panic_loc, panic_msg) DO UPDATE SET status = excluded.status, set_at = excluded.set_at",
                params![loc, msg, now],
            )?;
        }
        Status::NotSolved => {
            c.execute("DELETE FROM crash_status WHERE panic_loc = ?1 AND panic_msg = ?2", params![loc, msg])?;
        }
    }
    Ok(())
}

/// The time the group was marked resolved, `None` when it is not resolved.
pub fn resolved_at(c: &Connection, loc: &str, msg: &str) -> rusqlite::Result<Option<i64>> {
    c.query_row(
        "SELECT set_at FROM crash_status WHERE panic_loc = ?1 AND panic_msg = ?2 AND status = 'resolved'",
        params![loc, msg],
        |r| r.get(0),
    )
    .optional()
}

/// The status form of a group: one button that sets the other status. `back_group` adds the hidden
/// `back=group` field, so the POST returns to the group's page instead of the dashboard.
pub fn form(loc: &str, msg: &str, resolved: bool, back_group: bool) -> String {
    let (next, label) = if resolved { ("not_solved", "Mark not solved") } else { ("resolved", "Mark resolved") };
    let back = if back_group { "<input type=\"hidden\" name=\"back\" value=\"group\">" } else { "" };
    format!(
        "<form class=\"inline\" method=\"post\" action=\"/admin/crash/status\"><input type=\"hidden\" name=\"loc\" value=\"{}\">\
         <input type=\"hidden\" name=\"msg\" value=\"{}\"><input type=\"hidden\" name=\"status\" value=\"{next}\">{back}<button>{label}</button></form>",
        esc(loc),
        esc(msg)
    )
}

#[derive(Deserialize)]
pub struct StatusForm {
    loc: String,
    msg: String,
    status: String,
    #[serde(default)]
    back: String,
}

/// `POST /admin/crash/status`: marks a crash group resolved or not solved, then goes back to the
/// group's page (`back=group`) or the dashboard's crash table.
pub async fn post(State(st): State<AppState>, headers: HeaderMap, Form(form): Form<StatusForm>) -> Result<Response, ApiError> {
    if !session_ok(&st, &headers) {
        return Err(ApiError::Unauthorized("log in first"));
    }
    let status = Status::parse(&form.status).ok_or_else(|| ApiError::BadRequest("unknown crash status".into()))?;
    let now = st.clock.now();
    let (loc, msg) = (form.loc.clone(), form.msg.clone());
    st.stats
        .call(move |c| {
            set(c, &loc, &msg, status, now)?;
            Ok(())
        })
        .await?;
    let target = if form.back == "group" {
        crate::crash_view::group_href(&form.loc, &form.msg)
    } else {
        "/admin#crashes".to_string()
    };
    Ok(Redirect::to(&target).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let c = Connection::open_in_memory().expect("opens");
        c.execute_batch(crate::schema::STATS).expect("schema");
        c
    }

    fn rows(c: &Connection) -> i64 {
        c.query_row("SELECT COUNT(*) FROM crash_status", [], |r| r.get(0)).expect("counts")
    }

    #[test]
    fn resolved_then_not_solved_removes_the_row() {
        let c = db();
        set(&c, "a.rs:1", "boom", Status::Resolved, 100).expect("marks");
        assert_eq!(rows(&c), 1);
        assert_eq!(resolved_at(&c, "a.rs:1", "boom").expect("reads"), Some(100));
        set(&c, "a.rs:1", "boom", Status::NotSolved, 200).expect("unmarks");
        assert_eq!(rows(&c), 0);
        assert_eq!(resolved_at(&c, "a.rs:1", "boom").expect("reads"), None);
    }

    #[test]
    fn resolving_twice_moves_the_mark() {
        let c = db();
        set(&c, "a.rs:1", "boom", Status::Resolved, 100).expect("marks");
        set(&c, "a.rs:1", "boom", Status::Resolved, 300).expect("marks again");
        assert_eq!(rows(&c), 1);
        let set_at: i64 = c
            .query_row("SELECT set_at FROM crash_status WHERE panic_loc = 'a.rs:1'", [], |r| r.get(0))
            .expect("reads");
        assert_eq!(set_at, 300);
    }

    #[test]
    fn parse_takes_only_the_two_form_values() {
        assert_eq!(Status::parse("resolved"), Some(Status::Resolved));
        assert_eq!(Status::parse("not_solved"), Some(Status::NotSolved));
        for other in ["", "Resolved", "not solved", "fixed", "resolved ", "delete"] {
            assert_eq!(Status::parse(other), None, "{other:?} must be refused");
        }
    }

    #[test]
    fn form_escapes_the_group_and_sets_the_button() {
        let html = form("a&b", "<i>", false, true);
        assert!(html.contains("value=\"a&amp;b\""));
        assert!(html.contains("value=\"&lt;i&gt;\""));
        assert!(html.contains("value=\"resolved\""));
        assert!(html.contains("name=\"back\" value=\"group\""));
        assert!(html.contains("Mark resolved"));
    }
}
