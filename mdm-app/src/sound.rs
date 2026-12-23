//! The two short chimes, computed instead of shipped as files.

use std::sync::OnceLock;

const RATE: u32 = 22_050;

/// WAV file of a tone that moves from `from` to `to` (Hz) and fades out.
fn wav(from: f32, to: f32, seconds: f32, volume: f32) -> Vec<u8> {
    let n = (RATE as f32 * seconds) as u32;
    let mut out = Vec::with_capacity(44 + n as usize * 2);
    out.extend(b"RIFF");
    out.extend((36 + n * 2).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes()); // PCM
    out.extend(1u16.to_le_bytes()); // mono
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend((n * 2).to_le_bytes());
    let mut phase = 0.0f32;
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        let glide = (t / 0.12).min(1.0);
        phase = (phase + (from + (to - from) * glide) / RATE as f32).fract();
        // A short rise avoids a click at the start.
        let loud = volume * (t / 0.005).min(1.0) * (-t * 9.0).exp();
        out.extend((((phase * std::f32::consts::TAU).sin() * loud * 32767.0) as i16).to_le_bytes());
    }
    out
}

pub fn chime(ok: bool) {
    static DONE: OnceLock<Vec<u8>> = OnceLock::new();
    static FAILED: OnceLock<Vec<u8>> = OnceLock::new();
    let data = if ok {
        DONE.get_or_init(|| wav(587.33, 880.0, 0.45, 0.25))
    } else {
        FAILED.get_or_init(|| wav(330.0, 220.0, 0.5, 0.3))
    };
    play(data, ok);
}

#[cfg(windows)]
fn play(data: &'static [u8], _ok: bool) {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    // SAFETY: with SND_MEMORY the pointer is the WAV data, which is 'static and
    // so outlives the asynchronous playback.
    unsafe { PlaySoundW(data.as_ptr().cast(), std::ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
}

#[cfg(not(windows))]
fn play(data: &'static [u8], ok: bool) {
    let player = if cfg!(target_os = "macos") { "afplay" } else { "paplay" };
    std::thread::spawn(move || {
        let path = mdm_core::data_dir().join(if ok { "done.wav" } else { "failed.wav" });
        if std::fs::write(&path, data).is_ok() {
            let _ = std::process::Command::new(player).arg(path).status();
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn wav_header_matches_the_data() {
        let w = super::wav(440.0, 440.0, 0.1, 0.2);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize, w.len() - 8);
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize, w.len() - 44);
    }
}
