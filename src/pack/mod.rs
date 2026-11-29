//! Content packages (`.rzpack`): reading, checking, compiling and the `dt:` alias table. No
//! macroquad here; the format is documented in `docs/reference/rzpack-format.md`.

pub mod aliases;
pub mod archive;
pub mod check;
pub mod compile;
pub mod content;
pub mod diag;
pub mod files;
pub mod import_dtm;
pub mod load;
pub mod manifest;
pub mod map;
pub mod reach;
pub mod map_check;
pub mod refs;
pub mod resolve;
pub mod terrain;
pub mod texts;
pub mod uses;
pub mod triggers;
pub mod vocab;
pub mod write;

pub use check::check;
pub use diag::{Diagnostic, Report, Severity};
pub use files::Files;
pub use load::Package;
