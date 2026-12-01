//! Silence gate — a direct port of the desktop `whisper_engine.rs`
//! `is_all_silence` heuristic (see that file for the rationale). Used as a
//! *reject* only, never a trim: Whisper handles boundaries better than a
//! per-frame energy gate, and over-aggressive trimming once produced empty
//! dictations on desktop.

const SR: usize = 16_000;
const FRAME: usize = SR * 30 / 1000; // 480 samples = 30 ms
/// Permissive absolute threshold. A whisper or quiet mic typically peaks
/// well above this — only true silence (or muted mic) stays below.
const PEAK_THRESHOLD: f32 = 0.005;

/// True when the clip's 95th-percentile frame RMS is below the floor.
pub fn is_all_silence(samples: &[f32]) -> bool {
    if samples.is_empty() {
        return true;
    }
    if samples.len() < FRAME * 2 {
        return samples.iter().all(|sample| sample.abs() < PEAK_THRESHOLD);
    }

    let n_frames = samples.len() / FRAME;
    let mut energies: Vec<f32> = Vec::with_capacity(n_frames);
    for f in 0..n_frames {
        let frame = &samples[f * FRAME..(f + 1) * FRAME];
        let mut sum = 0.0f32;
        for &s in frame {
            sum += s * s;
        }
        energies.push((sum / FRAME as f32).sqrt());
    }

    // 95th percentile of frame energies — robust to a single outlier click
    // or pop, while still reflecting the loudest sustained moments.
    let idx = (((energies.len() as f32) * 0.95) as usize).min(energies.len() - 1);
    energies.select_nth_unstable_by(idx, |a, b| {
        a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
    });
    energies[idx] < PEAK_THRESHOLD
}

/// Convert 16-bit PCM (what AudioRecord / AVAudioEngine hand us) to the
/// f32 samples whisper.cpp expects.
pub fn pcm_i16_to_f32(pcm: &[i16]) -> Vec<f32> {
    pcm.iter().map(|&s| s as f32 / 32768.0).collect()
}

/// Whisper or the refiner can hallucinate repeated tokens when the input is
/// mostly noise or an unavailable microphone. Treat that as unusable text so
/// native apps do not paste it or mark onboarding complete.
pub fn looks_like_hallucination(text: &str) -> bool {
    let trimmed = text.trim();
    if (trimmed.starts_with('(') && trimmed.ends_with(')'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        return true;
    }

    let alphanumeric: Vec<char> = text.chars().filter(|c| c.is_alphanumeric()).collect();
    if alphanumeric.len() >= 24 {
        let max_frequency = alphanumeric
            .iter()
            .map(|candidate| alphanumeric.iter().filter(|c| *c == candidate).count())
            .max()
            .unwrap_or(0);
        if max_frequency as f32 / alphanumeric.len() as f32 > 0.55 {
            return true;
        }

        // Noisy or unavailable microphones can produce a long string made
        // from a short fragment rather than one dominant character (for
        // example: "notSocSociejiejiejiejiejSociejiej"). Look for a small
        // repeated n-gram and measure the amount of text it explains. The
        // minimum length and occurrence count keep ordinary prose such as
        // "the theater..." out of this gate.
        let normalized: Vec<char> = alphanumeric
            .iter()
            .map(|character| character.to_ascii_lowercase())
            .collect();
        for fragment_len in 2..=5 {
            for start in 0..=normalized.len() - fragment_len {
                let fragment = &normalized[start..start + fragment_len];
                let mut occurrences = 0;
                let mut covered = vec![false; normalized.len()];
                for position in 0..=normalized.len() - fragment_len {
                    if normalized[position..position + fragment_len] == *fragment {
                        occurrences += 1;
                        for index in position..position + fragment_len {
                            covered[index] = true;
                        }
                    }
                }
                let covered_count = covered.into_iter().filter(|is_covered| *is_covered).count();
                if occurrences >= 5 && covered_count * 20 >= normalized.len() * 9 {
                    return true;
                }
            }
        }
    }

    let tokens: Vec<&str> = text.split_whitespace().collect();
    tokens.len() >= 6
        && tokens
            .iter()
            .any(|candidate| tokens.iter().filter(|token| *token == candidate).count() >= 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn silence(seconds: f32) -> Vec<f32> {
        vec![0.0f32; (16_000.0 * seconds) as usize]
    }

    fn tone(seconds: f32, amplitude: f32) -> Vec<f32> {
        let n = (16_000.0 * seconds) as usize;
        (0..n)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                amplitude * (2.0 * std::f32::consts::PI * 440.0 * t).sin()
            })
            .collect()
    }

    #[test]
    fn pure_silence_is_classified_as_silence() {
        assert!(is_all_silence(&silence(2.0)));
    }

    #[test]
    fn empty_and_short_silent_clips_are_silence() {
        assert!(is_all_silence(&[]));
        assert!(is_all_silence(&[0.0; 100]));
    }

    #[test]
    fn short_non_silent_clip_is_not_silence() {
        assert!(!is_all_silence(&[0.1; 100]));
    }

    #[test]
    fn short_utterance_in_noise_floor_is_speech() {
        let mut clip = silence(4.0);
        let start = 16_000 * 2;
        let utterance = tone(1.0, 0.2);
        clip[start..start + utterance.len()].copy_from_slice(&utterance);
        assert!(!is_all_silence(&clip));
    }

    #[test]
    fn pcm_conversion_stays_in_unit_range() {
        let f = pcm_i16_to_f32(&[i16::MIN, -16384, 0, 16384, i16::MAX]);
        assert_eq!(f[0], -1.0);
        assert_eq!(f[4], 32767.0 / 32768.0);
        assert_eq!(f[2], 0.0);
    }

    #[test]
    fn rejects_repeated_noise_output() {
        assert!(looks_like_hallucination(
            "the昌 n L L L L L L L L L L L L L L"
        ));
    }

    #[test]
    fn keeps_a_normal_sentence() {
        assert!(!looks_like_hallucination(
            "I'm ready to use OpenWhisper and speak clearly."
        ));
    }

    #[test]
    fn rejects_repeated_fragment_noise_output() {
        assert!(looks_like_hallucination(
            "from the defer notSocSociejiejiejiejiejSociejiej"
        ));
        assert!(looks_like_hallucination(
            "Am II Nantinplusantinplusplusplusplusplusplusplusplusplusplus"
        ));
    }

    #[test]
    fn rejects_standalone_sound_effect_cues() {
        assert!(looks_like_hallucination("(clippers buzzing)"));
        assert!(looks_like_hallucination("[applause]"));
    }
}
