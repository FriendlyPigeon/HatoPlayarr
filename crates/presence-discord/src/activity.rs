//! What a song looks like on a Discord profile:
//!
//! > Listening to HatoPlayarr
//! > **Artist - Song Title**
//! > Album
//! > 1:23 ━━━━━──────── 3:45
//!
//! The member list shows a single line, "Listening to Artist - Song Title". Discord can only
//! repeat one of the lines above there, which is why artist and title share one.

use std::time::{SystemTime, UNIX_EPOCH};

use music_core::NowPlaying;
use serde_json::{Value, json};
use url::Url;

const LISTENING: u32 = 2;
/// Repeat `details`, the first line, in the member list.
const SHOW_DETAILS: u32 = 2;
/// The picture uploaded under this name at discord.com/developers, for music without a cover.
const ICON: &str = "icon";
/// Discord rejects texts outside of this many UTF-16 units.
const SHORTEST: usize = 2;
const LONGEST: usize = 128;
const SEPARATOR: &str = " - ";

pub fn of(playing: &NowPlaying, cover: Option<&Url>) -> Value {
    let mut timestamps = json!({ "start": millis(playing.started) });
    if let Some(duration) = playing.duration {
        // With an end, there's a time bar.
        timestamps["end"] = millis(playing.started + duration).into();
    }
    let mut activity = json!({
        "type": LISTENING,
        "status_display_type": SHOW_DETAILS,
        "details": artist_and_title(&playing.artist, &playing.title),
        "timestamps": timestamps,
        "assets": { "large_image": cover.map_or(ICON, Url::as_str) },
    });
    if let Some(album) = &playing.album
        && !album.title.trim().is_empty()
    {
        activity["state"] = fit(&album.title, LONGEST).into();
    }
    activity
}

fn millis(time: SystemTime) -> u64 {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

/// Long lists of artists make room for the title.
fn artist_and_title(artist: &str, title: &str) -> String {
    let (artist, title) = (artist.trim(), title.trim());
    match (artist.is_empty(), title.is_empty()) {
        (true, _) => return fit(title, LONGEST),
        (_, true) => return fit(artist, LONGEST),
        _ => {}
    }
    let room = LONGEST - length(SEPARATOR);
    let title = fit(title, (room / 2).max(room.saturating_sub(length(artist))));
    let artist = fit(artist, room - length(&title));
    format!("{artist}{SEPARATOR}{title}")
}

fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Shortens with an ellipsis, or pads with spaces.
fn fit(text: &str, longest: usize) -> String {
    let text = text.trim();
    let length = length(text);
    if length < SHORTEST {
        return format!("{text:SHORTEST$}");
    }
    if length <= longest {
        return text.to_owned();
    }
    let mut room = longest - 1;
    let kept: String = text
        .chars()
        .take_while(|c| {
            let fits = c.len_utf16() <= room;
            room = room.saturating_sub(c.len_utf16());
            fits
        })
        .collect();
    format!("{}…", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use music_core::PlayingAlbum;

    use super::*;

    fn song(artist: &str, title: &str, album: Option<&str>) -> NowPlaying {
        NowPlaying {
            title: title.into(),
            artist: artist.into(),
            album: album.map(|title| PlayingAlbum {
                title: title.into(),
                artist: artist.into(),
                release: None,
                release_group: None,
            }),
            started: UNIX_EPOCH + Duration::from_millis(1_700_000_000_123),
            duration: Some(Duration::from_secs(200)),
        }
    }

    #[test]
    fn everything_about_a_song() {
        let cover: Url = "https://covers.example/1".parse().unwrap();
        assert_eq!(
            of(&song("Artist", "Title", Some("Album")), Some(&cover)),
            json!({
                "type": 2,
                "status_display_type": 2,
                "details": "Artist - Title",
                "state": "Album",
                "timestamps": { "start": 1_700_000_000_123_u64, "end": 1_700_000_200_123_u64 },
                "assets": { "large_image": "https://covers.example/1" },
            })
        );
    }

    #[test]
    fn what_a_song_lacks_is_left_out() {
        let mut bare = song("", "X", None);
        bare.duration = None;
        assert_eq!(
            of(&bare, None),
            json!({
                "type": 2,
                "status_display_type": 2,
                "details": "X ",
                "timestamps": { "start": 1_700_000_000_123_u64 },
                "assets": { "large_image": "icon" },
            })
        );
    }

    #[test]
    fn long_names_fit_and_keep_the_title() {
        let artists = ["Somebody"; 40].join(", ");
        let line = artist_and_title(&artists, "The Title");
        assert_eq!(length(&line), LONGEST);
        assert!(line.starts_with("Somebody, ") && line.ends_with("… - The Title"));

        let line = artist_and_title(&artists, &"Long Title ".repeat(40));
        assert!(length(&line) <= LONGEST, "{}", length(&line));
        assert!(line.contains("… - Long Title"));

        let line = artist_and_title("Artist", &"Long Title ".repeat(40));
        assert!(line.starts_with("Artist - Long Title") && line.ends_with('…'));

        // These take two units each.
        let line = fit(&"🎵".repeat(100), LONGEST);
        assert!(length(&line) <= LONGEST);
        assert_eq!(line.chars().filter(|c| *c == '🎵').count(), 63);
    }
}
