//! Mobile configuration. Mirrors the desktop `Config` fields that make
//! sense on a phone; storage lives on the native side (SharedPreferences /
//! UserDefaults) and is pushed into the pipeline via [`crate::pipeline`].

use serde::{Deserialize, Serialize};

pub const DEFAULT_REFINE_PROMPT: &str = "You are a dictation refinement assistant. Rewrite the following raw speech-to-text transcription as a clean, well-punctuated message. Remove filler words (um, uh, like, you know), false starts, and verbal tics. Preserve the speaker's intent, tone, and meaning exactly. Do not add new information. Output ONLY the rewritten message, with no preamble, no quotes, and no explanation.";

#[derive(Clone, Debug, Serialize, Deserialize, uniffi::Record)]
pub struct Config {
    pub whisper_model_path: String,
    pub llm_model_path: String,
    pub refine_prompt: String,
    pub use_llm_refinement: bool,
    pub language: String,
    /// Native side inserts the raw transcript immediately, then replaces it
    /// with the refined text when the refiner finishes.
    pub fast_paste: bool,
    /// Upper bound for a single recording; the native recorder enforces it.
    pub max_recording_seconds: u32,
    /// `0` = auto (half of cores, min 2).
    pub inference_threads: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            whisper_model_path: String::new(),
            llm_model_path: String::new(),
            refine_prompt: DEFAULT_REFINE_PROMPT.to_string(),
            use_llm_refinement: true,
            language: "auto".to_string(),
            fast_paste: true,
            max_recording_seconds: 60,
            inference_threads: 0,
        }
    }
}

/// Thread heuristic shared with desktop: configured > 0 wins, otherwise
/// half of the available cores clamped to [2, 8] — phones thermal-throttle
/// long before laptops do, so we cap the desktop heuristic lower.
pub fn resolve_inference_threads(configured: u32) -> i32 {
    if configured > 0 {
        return configured.clamp(1, 8) as i32;
    }
    std::thread::available_parallelism()
        .map(|n| (n.get() / 2).clamp(2, 8) as i32)
        .unwrap_or(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_mobile_policy() {
        let cfg = Config::default();
        assert!(cfg.fast_paste);
        assert!(cfg.use_llm_refinement);
        assert_eq!(cfg.max_recording_seconds, 60);
    }

    #[test]
    fn thread_count_is_capped_for_thermals() {
        assert_eq!(resolve_inference_threads(3), 3);
        assert_eq!(resolve_inference_threads(64), 8);
        assert_eq!(resolve_inference_threads(0) >= 2, true);
    }
}
