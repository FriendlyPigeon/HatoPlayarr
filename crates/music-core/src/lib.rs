//! Provider-agnostic domain model and the traits every backend implements.
//!
//! Six independent slots make up the app:
//! - [`LibraryProvider`]: the music you own and can stream (Navidrome today, Jellyfin later).
//! - [`AcquisitionProvider`]: getting music you don't have yet (Lidarr today, slskd later).
//! - [`SimilarityProvider`]: "artists like this one" metadata (ListenBrainz today).
//! - [`LyricsProvider`]: lyrics the library doesn't have (LRCLIB today).
//! - [`ArtistProfileProvider`]: genres, links and releases for any artist (ListenBrainz today).
//! - [`Presence`]: showing others what's playing (Discord today).
//!
//! Nothing in this crate does IO. MusicBrainz IDs ([`Mbid`]) are the join key between slots.

pub mod acquisition;
pub mod artist_profile;
pub mod error;
pub mod ids;
pub mod library;
pub mod lyrics;
pub mod media;
#[cfg(feature = "memory")]
pub mod memory;
pub mod model;
pub mod presence;
pub mod similarity;
pub mod text;

pub use acquisition::*;
pub use artist_profile::*;
pub use error::{ProviderError, Result};
pub use ids::*;
pub use library::*;
pub use lyrics::*;
pub use media::*;
pub use model::*;
pub use presence::*;
pub use similarity::*;
