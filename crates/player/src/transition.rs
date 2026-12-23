//! When songs crossfade, and for how long.

use std::time::Duration;

use audio_engine::Transition;
use music_core::Song;

/// How songs fade into each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Crossfade {
    pub length: Duration,
    /// Also between songs that follow each other on the same album, which may have been made to
    /// play without a break.
    pub within_albums: bool,
}

/// Fades shorter than this sound like a mistake.
const SHORTEST: Duration = Duration::from_millis(500);

/// How to get from `current` to `next` when `current` ends by itself.
pub(crate) fn between(current: &Song, next: &Song, crossfade: Crossfade) -> Transition {
    if !crossfade.within_albums && follows_on_album(current, next) {
        return Transition::Gapless;
    }
    // Most of a short song should still be heard by itself.
    let length = [current.duration, next.duration]
        .into_iter()
        .flatten()
        .map(|duration| duration / 3)
        .fold(crossfade.length, Duration::min);
    if length < SHORTEST {
        Transition::Gapless
    } else {
        Transition::Crossfade(length)
    }
}

/// Whether `next` comes right after `current` on the same album.
pub(crate) fn follows_on_album(current: &Song, next: &Song) -> bool {
    if current.album_id.is_none() || current.album_id != next.album_id {
        return false;
    }
    let (Some(track), Some(next_track)) = (current.track, next.track) else {
        return current.id != next.id;
    };
    let (disc, next_disc) = (current.disc.unwrap_or(1), next.disc.unwrap_or(1));
    if disc == next_disc {
        next_track == track + 1
    } else {
        next_disc == disc + 1 && next_track == 1
    }
}

#[cfg(test)]
mod tests {
    use music_core::memory::MemoryLibrary;

    use super::*;

    const FIVE: Duration = Duration::from_secs(5);
    const EVERYWHERE: Crossfade = Crossfade {
        length: FIVE,
        within_albums: true,
    };
    const NOT_IN_ALBUMS: Crossfade = Crossfade {
        length: FIVE,
        within_albums: false,
    };

    /// Songs 1 to 3 of one album and song 1 of another, four minutes each.
    fn songs() -> Vec<Song> {
        let mut songs = MemoryLibrary::generate(1, 2, 3, &["Rock"]).songs;
        for song in &mut songs {
            song.duration = Some(Duration::from_secs(240));
        }
        songs.truncate(4);
        songs
    }

    #[test]
    fn albums_can_be_left_gapless() {
        let songs = songs();
        for next in &songs {
            assert_eq!(
                between(&songs[0], next, EVERYWHERE),
                Transition::Crossfade(FIVE)
            );
        }

        let gapless = |a: &Song, b: &Song| between(a, b, NOT_IN_ALBUMS) == Transition::Gapless;
        assert!(gapless(&songs[0], &songs[1]));
        assert!(!gapless(&songs[0], &songs[2]), "skips a song");
        assert!(!gapless(&songs[1], &songs[0]), "shuffled");
        assert!(!gapless(&songs[2], &songs[3]), "another album");
        assert!(!gapless(&songs[0], &songs[0]), "the same song again");

        let mut second_disc = songs[0].clone();
        second_disc.disc = Some(2);
        assert!(gapless(&songs[2], &second_disc), "on to the next disc");

        // Without track numbers, being neighbours in the queue has to do.
        let (mut a, mut b) = (songs[1].clone(), songs[0].clone());
        (a.track, b.track) = (None, None);
        assert!(gapless(&a, &b));
        assert!(!gapless(&a, &a));
    }

    #[test]
    fn short_songs_fade_less() {
        let songs = songs();
        let mut short = songs[3].clone();
        let mut fade = |seconds| {
            short.duration = seconds;
            let ways = [
                between(&songs[0], &short, EVERYWHERE),
                between(&short, &songs[0], EVERYWHERE),
            ];
            assert_eq!(ways[0], ways[1]);
            ways[0]
        };
        assert_eq!(fade(None), Transition::Crossfade(FIVE));
        assert_eq!(
            fade(Some(Duration::from_secs(200))),
            Transition::Crossfade(FIVE)
        );
        assert_eq!(
            fade(Some(Duration::from_secs(9))),
            Transition::Crossfade(Duration::from_secs(3))
        );
        assert_eq!(fade(Some(Duration::from_secs(1))), Transition::Gapless);
    }
}
