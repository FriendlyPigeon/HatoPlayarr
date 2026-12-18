//! Lyrics from outside the library ([`LyricsProvider`]) and the LRC format they usually come in.

use std::time::Duration;

use async_trait::async_trait;

use crate::{LyricLine, Lyrics, Result, Song};

/// An online lyrics database, used when the library has no (synced) lyrics for a song.
#[async_trait]
pub trait LyricsProvider: Send + Sync + 'static {
    /// Shown as where the lyrics came from.
    fn name(&self) -> &str;

    /// The best match for the song, synced if there is any; `None` when nothing matches.
    async fn lyrics(&self, song: &Song) -> Result<Option<Lyrics>>;
}

impl Lyrics {
    /// Parses LRC: `[mm:ss.xx]` timestamps (several on one line repeat it), an `[offset:±ms]`
    /// tag, and enhanced-LRC `<mm:ss.xx>` word timings (dropped; lines are what's shown). Other
    /// tags (`[ar:…]`, `[ti:…]`) are ignored. Text without any timestamps is plain lyrics.
    pub fn from_lrc(text: &str) -> Self {
        let mut offset_ms = 0_i64;
        let mut timed: Vec<(i64, String)> = Vec::new();
        for raw in text.lines() {
            let mut rest = raw.trim();
            let mut stamps = Vec::new();
            while rest.starts_with('[') {
                let Some(end) = rest.find(']') else { break };
                let tag = &rest[1..end];
                rest = &rest[end + 1..];
                if let Some(ms) = parse_timestamp(tag) {
                    stamps.push(ms);
                } else if let Some(value) = tag.strip_prefix("offset:") {
                    offset_ms = value.trim().parse().unwrap_or(offset_ms);
                }
            }
            if stamps.is_empty() {
                continue;
            }
            let text = strip_word_timings(rest);
            timed.extend(stamps.into_iter().map(|ms| (ms, text.clone())));
        }
        if timed.is_empty() {
            return Self::plain(text);
        }
        timed.sort_by_key(|(ms, _)| *ms);
        Self {
            synced: true,
            lines: timed
                .into_iter()
                .map(|(ms, text)| LyricLine {
                    // A positive offset shows the lyrics sooner.
                    start: Some(Duration::from_millis((ms - offset_ms).max(0) as u64)),
                    text,
                })
                .collect(),
        }
    }

    /// Unsynced lyrics, one line per line of text (blank lines between verses kept).
    pub fn plain(text: &str) -> Self {
        Self {
            synced: false,
            lines: text
                .trim()
                .lines()
                .map(|line| LyricLine {
                    start: None,
                    text: line.trim().to_owned(),
                })
                .collect(),
        }
    }

    /// The line being sung at `position`: the last one starting at or before it. `None` before
    /// the first line, and always for unsynced lyrics.
    pub fn line_at(&self, position: Duration) -> Option<usize> {
        if !self.synced {
            return None;
        }
        self.lines
            .partition_point(|line| line.start.is_some_and(|start| start <= position))
            .checked_sub(1)
    }

    /// When the first line after `position` starts.
    pub fn next_start_after(&self, position: Duration) -> Option<Duration> {
        if !self.synced {
            return None;
        }
        self.lines
            .iter()
            .filter_map(|line| line.start)
            .find(|start| *start > position)
    }
}

/// `mm:ss`, `mm:ss.x`, `mm:ss.xx`, `mm:ss.xxx` or `mm:ss:xx` in milliseconds.
fn parse_timestamp(tag: &str) -> Option<i64> {
    let number = |s: &str| -> Option<i64> {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
    };
    let (minutes, rest) = tag.trim().split_once(':')?;
    let (seconds, fraction) = match rest.split_once(['.', ':']) {
        Some((seconds, fraction)) => (seconds, Some(fraction)),
        None => (rest, None),
    };
    let millis = match fraction {
        None => 0,
        Some(f) if f.len() <= 3 => number(f)? * 10_i64.pow(3 - f.len() as u32),
        Some(_) => return None,
    };
    Some((number(minutes)? * 60 + number(seconds)?) * 1000 + millis)
}

/// Removes enhanced-LRC `<mm:ss.xx>` word timings and the doubled spaces they leave.
fn strip_word_timings(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let Some(len) = rest[open..].find('>') else {
            break;
        };
        let close = open + len;
        if parse_timestamp(&rest[open + 1..close]).is_some() {
            out.push_str(&rest[..open]);
        } else {
            out.push_str(&rest[..=close]);
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn starts(lyrics: &Lyrics) -> Vec<u64> {
        lyrics
            .lines
            .iter()
            .map(|line| line.start.unwrap().as_millis() as u64)
            .collect()
    }

    #[test]
    fn parses_timestamps_in_every_precision() {
        let lyrics = Lyrics::from_lrc(
            "[ar:Someone]\n[ti:Song]\n[00:01.5]one\n[00:02.25]two\n[00:03.125]three\n\
             [01:04]four\n[00:05:50]five\n",
        );
        assert!(lyrics.synced);
        assert_eq!(starts(&lyrics), [1500, 2250, 3125, 5500, 64000]);
        let text: Vec<_> = lyrics.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(
            text,
            ["one", "two", "three", "five", "four"],
            "sorted by time"
        );
    }

    #[test]
    fn repeated_stamps_offset_and_word_timings() {
        let lyrics = Lyrics::from_lrc(
            "[offset:500]\n[00:10.00][00:30.00]Chorus\n[00:20.00]<00:20.00>Verse <00:20.50>line\n\
             [00:40.00]\n",
        );
        assert_eq!(starts(&lyrics), [9500, 19500, 29500, 39500]);
        assert_eq!(lyrics.lines[1].text, "Verse line");
        assert_eq!(lyrics.lines[2].text, "Chorus");
        assert_eq!(
            lyrics.lines[3].text, "",
            "instrumental gaps stay as empty lines"
        );
    }

    #[test]
    fn text_without_timestamps_is_plain() {
        let lyrics = Lyrics::from_lrc("[Chorus]\nLa la la\n\nLa la\n");
        assert!(!lyrics.synced);
        let text: Vec<_> = lyrics.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(text, ["[Chorus]", "La la la", "", "La la"]);
        assert_eq!(lyrics.line_at(Duration::from_secs(5)), None);
    }

    #[test]
    fn line_at_and_next_start() {
        let lyrics = Lyrics::from_lrc("[00:01.00]a\n[00:03.00]b\n[00:05.00]c");
        let at = |s: f32| lyrics.line_at(Duration::from_secs_f32(s));
        assert_eq!(at(0.5), None);
        assert_eq!(at(1.0), Some(0));
        assert_eq!(at(4.9), Some(1));
        assert_eq!(at(60.0), Some(2));
        assert_eq!(
            lyrics.next_start_after(Duration::from_secs(3)),
            Some(Duration::from_secs(5))
        );
        assert_eq!(lyrics.next_start_after(Duration::from_secs(5)), None);
    }
}
