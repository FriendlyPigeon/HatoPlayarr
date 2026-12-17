//! The similarity slot: "artists like this one" metadata from outside the library.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::ids::Mbid;

/// An artist known only by MusicBrainz identity (may or may not be in the library).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SimilarArtist {
    pub mbid: Mbid,
    pub name: String,
    /// Higher is more similar. Scale is provider-specific; only the order matters.
    pub score: Option<f32>,
}

#[async_trait]
pub trait SimilarityProvider: Send + Sync + 'static {
    fn name(&self) -> &str;

    /// Similar artists, most similar first, never including the seed artist.
    async fn similar_artists(&self, artist_mbid: &Mbid, limit: u32) -> Result<Vec<SimilarArtist>>;
}
