pub mod element;
pub mod emulator;
pub mod keys;
pub mod osc;
pub mod selection;

pub use alacritty_terminal::term::TermMode;
pub use element::{TerminalView, TerminalViewEvent};
pub use emulator::{
    CellColor, CellSnapshot, CursorShape, CursorSnapshot, Emulator, QueryColors, SCROLLBACK_LINES,
    Snapshot, TermEvent,
};
