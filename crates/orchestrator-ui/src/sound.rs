//! The Command Center's two sounds (spec §8): a soft single chime when something starts
//! waiting on you, and a two-note rising tone when a PR merges. Nothing else makes a
//! sound.
//!
//! The cues are synthesized once into small WAV files under the temp directory and played
//! with the system player (`afplay` on macOS, `paplay` elsewhere), off the calling thread,
//! so the system volume and mute apply. Set `BELLONA_SOUND_LOG` to a file path to log the
//! cues there instead (for tests).

use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    /// A new item waits on you.
    Chime,
    /// A PR merged.
    Merged,
}

impl Cue {
    fn name(self) -> &'static str {
        match self {
            Cue::Chime => "chime",
            Cue::Merged => "merged",
        }
    }

    /// (frequency in Hz, start in seconds, length in seconds) for each note.
    fn notes(self) -> &'static [(f32, f32, f32)] {
        match self {
            // A5, soft and short.
            Cue::Chime => &[(880.0, 0.0, 0.45)],
            // E5 then A5.
            Cue::Merged => &[(659.25, 0.0, 0.22), (880.0, 0.16, 0.4)],
        }
    }
}

/// Plays `cue` (off the calling thread; failures are ignored).
pub fn play(cue: Cue) {
    if let Some(log) = std::env::var_os("BELLONA_SOUND_LOG").filter(|v| !v.is_empty()) {
        use std::io::Write as _;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
        {
            let _ = writeln!(f, "{{\"sound\":\"{}\"}}", cue.name());
        }
        return;
    }
    std::thread::spawn(move || {
        let Some(path) = file(cue) else {
            return;
        };
        let player = if cfg!(target_os = "macos") {
            "afplay"
        } else {
            "paplay"
        };
        let _ = Command::new(player)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}

/// The cue's WAV file, written on first use.
fn file(cue: Cue) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join("bellona-orchestrator-sounds");
    let path = dir.join(format!("{}-v1.wav", cue.name()));
    if !path.is_file() {
        std::fs::create_dir_all(&dir).ok()?;
        // Written beside, then moved, so a player never reads half a file.
        let part = dir.join(format!("{}.{}.part", cue.name(), std::process::id()));
        std::fs::write(&part, wav(cue)).ok()?;
        std::fs::rename(&part, &path).ok()?;
    }
    Some(path)
}

const RATE: u32 = 44_100;

/// A 16-bit mono WAV of `cue`: sine notes with a quick attack and a soft decay.
fn wav(cue: Cue) -> Vec<u8> {
    let length = cue
        .notes()
        .iter()
        .map(|(_, start, len)| start + len)
        .fold(0.0_f32, f32::max);
    let frames = (length * RATE as f32) as usize;
    let mut samples = vec![0.0_f32; frames];
    for &(freq, start, len) in cue.notes() {
        let from = (start * RATE as f32) as usize;
        let count = (len * RATE as f32) as usize;
        for i in 0..count {
            let t = i as f32 / RATE as f32;
            let attack = (t / 0.01).min(1.0);
            let decay = (-t * 6.0 / len).exp();
            // A quiet octave above makes it sound like a bell rather than a beep.
            let tone = (std::f32::consts::TAU * freq * t).sin()
                + 0.25 * (std::f32::consts::TAU * freq * 2.0 * t).sin();
            if let Some(s) = samples.get_mut(from + i) {
                *s += tone * attack * decay;
            }
        }
    }
    let data_len = (frames * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        // Soft: at most a quarter of full scale.
        let v = (s.clamp(-1.25, 1.25) * 0.2 * i16::MAX as f32) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Cue, RATE, wav};

    #[test]
    fn cues_are_short_valid_wavs() {
        for cue in [Cue::Chime, Cue::Merged] {
            let w = wav(cue);
            assert_eq!(&w[..4], b"RIFF");
            assert_eq!(&w[8..16], b"WAVEfmt ");
            let data = u32::from_le_bytes([w[40], w[41], w[42], w[43]]) as usize;
            assert_eq!(w.len(), 44 + data);
            let seconds = data as f32 / 2.0 / RATE as f32;
            assert!(seconds < 0.7, "{cue:?} lasts {seconds}s");
        }
    }
}
