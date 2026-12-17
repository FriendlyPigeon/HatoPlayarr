//! [`LibraryProvider`](music_core::LibraryProvider) for Navidrome.
//!
//! Speaks the OpenSubsonic API for most things and Navidrome's native API where it has data
//! the Subsonic API lacks (release-group MBIDs, total counts, sort orders). Every native call
//! falls back to plain Subsonic, so other OpenSubsonic servers mostly work too.

mod client;
mod convert;
mod native;
mod provider;
mod types;

pub use client::ServerHello;
pub use provider::{NavidromeConfig, NavidromeProvider};
