//! whisper.cpp STT — ported from the desktop `whisper_engine.rs`. Greedy
//! sampling, no translation, silence-gate as a reject only. Mobile deltas:
//! models are quantized q5_1 GGMLs from the catalog and thread count is
//! capped by [`crate::config::resolve_inference_threads`].

use super::EngineError;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

pub struct WhisperEngine {
    ctx: WhisperContext,
    language: String,
    n_threads: i32,
}

impl WhisperEngine {
    pub fn load(model_path: &str, language: &str, n_threads: i32) -> Result<Self, EngineError> {
        let ctx = WhisperContext::new_with_params(model_path, WhisperContextParameters::default())
            .map_err(EngineError::load)?;
        Ok(Self {
            ctx,
            language: language.to_string(),
            n_threads: n_threads.max(1),
        })
    }

    pub fn transcribe(&self, samples: &[f32]) -> Result<String, EngineError> {
        if samples.len() < 1600 {
            // < 0.1s of audio at 16kHz, skip.
            return Ok(String::new());
        }
        if crate::silence::is_all_silence(samples) {
            log::info!("audio is all silence, skipping");
            return Ok(String::new());
        }

        let mut state = self.ctx.create_state().map_err(EngineError::run)?;

        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        let lang = if self.language.is_empty() || self.language == "auto" {
            None
        } else {
            Some(self.language.as_str())
        };
        params.set_language(lang);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_translate(false);
        params.set_no_context(true);
        params.set_single_segment(false);
        params.set_suppress_blank(true);
        params.set_n_threads(self.n_threads);

        state.full(params, samples).map_err(EngineError::run)?;

        let mut out = String::new();
        for segment in state.as_iter() {
            out.push_str(&segment.to_string());
        }
        let out = out.trim().to_string();
        if crate::silence::looks_like_hallucination(&out) {
            log::warn!("discarding likely hallucinated transcript: {out:?}");
            return Ok(String::new());
        }
        Ok(out)
    }
}
