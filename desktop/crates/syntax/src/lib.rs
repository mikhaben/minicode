pub mod editor;
mod highlighter;
mod languages;
mod spans;
mod theme;

pub use highlighter::{CodeHighlighter, MAX_CACHED_BYTES, MAX_ENTRIES};
pub use languages::{Language, language_id, languages};
pub use spans::{Highlighted, Span, highlight};
pub use theme::{CodeTheme, Rgb, StyledRun, TokenStyle};
