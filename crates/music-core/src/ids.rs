use std::fmt;

use serde::{Deserialize, Serialize};

macro_rules! string_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            pub fn new(id: impl Into<String>) -> Self {
                Self(id.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }
    };
}

string_id!(
    /// Library artist ID, opaque and scoped to the active library provider.
    ArtistId
);
string_id!(
    /// Library album ID, opaque and scoped to the active library provider.
    AlbumId
);
string_id!(
    /// Library song ID, opaque and scoped to the active library provider.
    SongId
);
string_id!(
    /// Library playlist ID.
    PlaylistId
);
string_id!(
    /// Cover art ID, passed back to the provider to build an image URL.
    CoverArtId
);
string_id!(
    /// A MusicBrainz ID. Artists use the artist MBID, albums the *release-group* MBID and
    /// songs the recording MBID. This is the join key between providers.
    Mbid
);
