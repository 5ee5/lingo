//! Shared logic for Lingo: course format, exercises, answer matching,
//! the progress event log and its reducers (XP, streak, FSRS), and the
//! HTTP API contract. Compiled into both the WASM app and the server.

pub mod api;
pub mod events;
pub mod exercise;
pub mod lang;
pub mod matching;
pub mod outline;
pub mod progress;
pub mod speech;
pub mod srs;
pub mod story;
pub mod version;

pub use lang::{Lang, Level};
