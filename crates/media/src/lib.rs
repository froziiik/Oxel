//! Plays sound and H.264 video where the system has no player of its own: Windows and Linux.
//!
//! - `source` gets a file, from the disk or the web.
//! - `picture` reads the video track of an MP4 or MOV and decodes its pictures.
//! - `sound` reads the sound track of anything that has one.
//! - `player` keeps both together on a thread of its own.
//!
//! macOS builds this only for its tests: the app plays with AVFoundation there.

mod picture;
mod player;
mod sound;
mod source;
mod track;

use std::time::Duration;

pub use picture::first_frame;
pub use player::{MediaPlayer, PlayerState, WakeReceiver};

/// Largest file that is loaded from the web or played.
const MAX_BYTES: u64 = 100 << 20;

/// Formats a playback timestamp as `M:SS` or `H:MM:SS`.
pub fn format_time(duration: Duration) -> String {
    let total = duration.as_secs();
    let (hours, minutes, seconds) = (total / 3600, (total % 3600) / 60, total % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

/// Where a click at `fraction` of the bar leads to.
pub fn seek_fraction_to_duration(fraction: f32, duration: Duration) -> Duration {
    if !fraction.is_finite() {
        return Duration::ZERO;
    }
    duration.mul_f64(f64::from(fraction.clamp(0., 1.))).min(duration)
}

fn clamp_volume(volume: f32) -> f32 {
    if volume.is_finite() { volume.clamp(0., 1.) } else { 1. }
}

#[test]
fn formats_playback_timestamps_cleanly() {
    assert_eq!(format_time(Duration::ZERO), "0:00");
    assert_eq!(format_time(Duration::from_secs(9)), "0:09");
    assert_eq!(format_time(Duration::from_secs(125)), "2:05");
    assert_eq!(format_time(Duration::from_secs(3661)), "1:01:01");
}

#[test]
fn seek_and_volume_clamping_guard_non_finite_inputs() {
    let all = Duration::from_secs(100);
    assert_eq!(seek_fraction_to_duration(0.5, all), Duration::from_secs(50));
    assert_eq!(seek_fraction_to_duration(-1., all), Duration::ZERO);
    assert_eq!(seek_fraction_to_duration(2., all), all);
    assert_eq!(seek_fraction_to_duration(f32::NAN, all), Duration::ZERO);
    assert_eq!(seek_fraction_to_duration(0.5, Duration::ZERO), Duration::ZERO);
    assert_eq!(clamp_volume(-0.2), 0.);
    assert_eq!(clamp_volume(5.), 1.);
    assert_eq!(clamp_volume(f32::NAN), 1.);
}

/// A second of a test picture and a tone of 440 Hz, made with ffmpeg.
#[cfg(test)]
fn clip(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)
}
