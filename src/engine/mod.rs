//! The spreadsheet itself: values, formulas, and edits. Nothing here knows about the UI.

pub mod book;
pub mod date;
pub mod delimited;
pub mod eval;
pub mod functions;
pub mod parse;
pub mod refs;
pub mod sheet;
pub mod tailwind;
pub mod value;

#[cfg(test)]
mod tests;

pub use book::{Book, Tab};
pub use refs::{Pos, Rect, Splice, col_name};
pub use sheet::{Calc, Cell, HAlign, Kept, Results, Sheet, Style, Tint, Why};
pub use value::{Format, Value};
