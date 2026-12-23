//! Measures loudness with mpv, which already plays every format and address the engine does.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use libmpv2::events::{Event, PropertyData};
use libmpv2::{Format, Mpv};

use crate::mpv::mpv_target;
use crate::{EngineError, Loudness, LoudnessMeter, MediaSource, Result};

/// Starts a silent mpv player for each song, which runs through it as fast as it can.
#[derive(Debug, Clone, Copy, Default)]
pub struct MpvMeter;

fn failed(what: impl std::fmt::Display) -> EngineError {
    EngineError::Command(format!("measuring loudness: {what}"))
}

impl LoudnessMeter for MpvMeter {
    fn measure(&self, source: &MediaSource, cancelled: &AtomicBool) -> Result<Loudness> {
        let mpv = Mpv::with_initializer(|init| {
            init.set_option("vid", "no")?;
            init.set_option("audio-display", "no")?;
            init.set_option("terminal", "no")?;
            init.set_option("config", "no")?;
            init.set_option("ytdl", "no")?;
            init.set_option("idle", "yes")?;
            init.set_option("cache", "yes")?;
            init.set_option("demuxer-max-bytes", "32MiB")?;
            init.set_option("demuxer-max-back-bytes", "0")?;
            // No sound, and no waiting for it either.
            init.set_option("ao", "null")?;
            init.set_option("ao-null-untimed", "yes")?;
            // Stay on the last sample, where the results can still be read.
            init.set_option("keep-open", "yes")?;
            init.set_option("af", "@loudness:lavfi=[ebur128=metadata=1:peak=sample]")?;
            Ok(())
        })
        .map_err(|e| EngineError::Init(e.to_string()))?;
        mpv.observe_property("eof-reached", Format::Flag, 0)
            .map_err(failed)?;
        mpv.command("loadfile", &[&mpv_target(source), "replace"])
            .map_err(failed)?;

        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Err(failed("cancelled"));
            }
            match mpv.wait_event(0.1) {
                Some(Ok(Event::PropertyChange {
                    change: PropertyData::Flag(true),
                    ..
                })) => break,
                Some(Ok(Event::EndFile(_) | Event::Shutdown)) => {
                    return Err(failed("the song couldn't be read"));
                }
                Some(Err(error @ libmpv2::Error::Raw(_))) => return Err(failed(error)),
                _ => {}
            }
        }

        // A connection that breaks off looks like the end of the song.
        let heard = mpv.get_property::<f64>("time-pos").map_err(failed)?;
        if source
            .duration_hint
            .is_some_and(|length| heard < shortest_whole(length))
        {
            return Err(failed("the song broke off"));
        }
        let read = |name: &str| {
            mpv.get_property::<String>(&format!("af-metadata/loudness/by-key/lavfi.r128.{name}"))
                .map_err(failed)?
                .parse::<f32>()
                .map_err(failed)
        };
        let loudness = Loudness {
            lufs: read("I")?,
            peak: read("sample_peak")?,
        };
        if loudness.lufs.is_finite() && loudness.peak.is_finite() {
            Ok(loudness)
        } else {
            Err(failed("no result"))
        }
    }
}

/// Servers round lengths, and some formats only estimate theirs.
fn shortest_whole(length: Duration) -> f64 {
    (length.as_secs_f64() * 0.95 - 2.0).max(0.0)
}
