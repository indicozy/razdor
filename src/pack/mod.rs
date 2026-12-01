//! Content packages (`.rzpack`): reading, checking, compiling and the `dt:` alias table. No
//! macroquad here; the format is documented in `docs/reference/rzpack-format.md`.


pub mod aliases;
pub mod archive;
pub mod check;
pub mod codes;
pub mod compile;
pub mod content;
pub mod diag;
pub mod dtm_events;
pub mod files;
pub mod import_dtm;
#[cfg(test)]
pub mod import_corpus;
pub mod load;
pub mod manifest;
pub mod map;
pub mod map_check;
pub mod open;
pub mod reach;
pub mod refs;
pub mod resolve;
pub mod terrain;
pub mod texts;
pub mod triggers;
pub mod uses;
pub mod vocab;
pub mod write;

pub use check::check;

pub use diag::{Diagnostic, Report, Severity};
pub use files::Files;
pub use load::Package;
