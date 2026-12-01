//! The dictation pipeline exposed to Kotlin/Swift via UniFFI:
//! f32 PCM (16 kHz mono) → silence gate → whisper.cpp → optional LFM2
//! refinement. Native layers own capture, downloads, and text insertion.

use crate::config::{resolve_inference_threads, Config};
use crate::engine::{EngineError, LlmEngine, WhisperEngine};
use std::sync::Mutex;

/// Progress events the native UIs can surface (spinner states etc.).
#[derive(uniffi::Enum, Clone, Debug)]
pub enum PipelineEvent {
    LoadingTranscriber,
    LoadingRefiner,
    Transcribing,
    Refining,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct TranscriptionResult {
    /// Raw whisper output. Empty for silence / too-short clips.
    pub raw: String,
    /// Refined text, or empty when refinement is disabled or failed.
    pub refined: String,
    /// True when the clip was rejected as silence.
    pub was_silent: bool,
}

#[derive(uniffi::Error, Debug, thiserror::Error)]
pub enum PipelineError {
    #[error("{0}")]
    Engine(String),
}

#[uniffi::export(callback_interface)]
pub trait ProgressListener: Send + Sync {
    fn on_event(&self, event: PipelineEvent);
}

struct Inner {
    config: Config,
    whisper: Option<WhisperEngine>,
    llm: Option<LlmEngine>,
}

/// One pipeline per app process. Engines load lazily on the first
/// dictation and stay resident; call [`DictationPipeline::unload`] when the
/// host app signals memory pressure or goes idle.
#[derive(uniffi::Object)]
pub struct DictationPipeline {
    inner: Mutex<Inner>,
}

#[uniffi::export]
impl DictationPipeline {
    #[uniffi::constructor]
    pub fn new(config: Config) -> Self {
        Self {
            inner: Mutex::new(Inner {
                config,
                whisper: None,
                llm: None,
            }),
        }
    }

    pub fn update_config(&self, config: Config) {
        let mut inner = self.inner.lock().unwrap();
        inner.config = config;
    }

    /// Drop loaded engines to free RAM. Next dictation reloads lazily.
    pub fn unload(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.whisper = None;
        inner.llm = None;
    }

    /// True when the engines are resident.
    pub fn is_loaded(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.whisper.is_some() || inner.llm.is_some()
    }

    /// Transcribe a finished recording. `samples` must be 16 kHz mono f32
    /// in [-1, 1] (see `silence::pcm_i16_to_f32` for the i16 conversion).
    /// Blocks — call from a background thread/coroutine.
    pub fn transcribe(
        &self,
        samples: Vec<f32>,
        listener: Option<Box<dyn ProgressListener>>,
    ) -> Result<TranscriptionResult, PipelineError> {
        let notify = |listener: &Option<Box<dyn ProgressListener>>, ev: PipelineEvent| {
            if let Some(l) = listener {
                l.on_event(ev);
            }
        };

        let (raw, was_silent) = {
            let mut inner = self.inner.lock().unwrap();

            if crate::silence::is_all_silence(&samples) {
                return Ok(TranscriptionResult {
                    raw: String::new(),
                    refined: String::new(),
                    was_silent: true,
                });
            }

            if inner.whisper.is_none() {
                notify(&listener, PipelineEvent::LoadingTranscriber);
                let threads = resolve_inference_threads(inner.config.inference_threads);
                let path = inner.config.whisper_model_path.clone();
                if path.is_empty() {
                    return Err(PipelineError::Engine(
                        "no transcriber model configured".into(),
                    ));
                }
                let language = inner.config.language.clone();
                inner.whisper = Some(
                    WhisperEngine::load(&path, &language, threads)
                        .map_err(|e: EngineError| PipelineError::Engine(e.to_string()))?,
                );
            }

            notify(&listener, PipelineEvent::Transcribing);
            let engine = inner.whisper.as_ref().expect("loaded above");
            let raw = engine
                .transcribe(&samples)
                .map_err(|e: EngineError| PipelineError::Engine(e.to_string()))?;
            let was_silent = raw.is_empty();
            (raw, was_silent)
        };

        let mut refined = String::new();
        if !raw.is_empty() {
            let cfg = self.inner.lock().unwrap().config.clone();
            if cfg.use_llm_refinement && !cfg.llm_model_path.is_empty() {
                notify(&listener, PipelineEvent::LoadingRefiner);
                let load_result = {
                    let mut inner = self.inner.lock().unwrap();
                    if inner.llm.is_none() {
                        let threads = resolve_inference_threads(cfg.inference_threads);
                        match LlmEngine::load(&cfg.llm_model_path, threads) {
                            Ok(e) => {
                                inner.llm = Some(e);
                                Ok(())
                            }
                            Err(e) => Err(e),
                        }
                    } else {
                        Ok(())
                    }
                };
                if load_result.is_ok() {
                    notify(&listener, PipelineEvent::Refining);
                    let inner = self.inner.lock().unwrap();
                    if let Some(engine) = inner.llm.as_ref() {
                        refined = engine.refine(&cfg.refine_prompt, &raw).unwrap_or_default();
                        if crate::silence::looks_like_hallucination(&refined) {
                            log::warn!("discarding likely hallucinated refinement: {refined:?}");
                            refined.clear();
                        }
                    }
                } else {
                    log::warn!("refiner failed to load; returning raw transcript");
                }
            }
        }

        Ok(TranscriptionResult {
            raw,
            refined,
            was_silent,
        })
    }
}

/// Convert 16-bit PCM (what AudioRecord / AVAudioEngine hand us) to the
/// f32 samples the pipeline expects.
#[uniffi::export]
pub fn pcm_i16_to_f32(pcm: Vec<i16>) -> Vec<f32> {
    crate::silence::pcm_i16_to_f32(&pcm)
}

#[uniffi::export]
pub fn list_models() -> Vec<crate::models::ModelInfo> {
    crate::models::catalog()
}

#[uniffi::export]
pub fn default_config() -> Config {
    Config::default()
}

#[uniffi::export]
pub fn auto_populate_model_paths(mut config: Config, models_dir: String) -> Config {
    crate::models::auto_populate_models(&mut config, &models_dir);
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_clip_returns_silence_without_engines() {
        let pipeline = DictationPipeline::new(Config::default());
        let res = pipeline.transcribe(vec![0.0f32; 16000], None).unwrap();
        assert!(res.was_silent);
        assert!(res.raw.is_empty());
    }

    #[test]
    fn empty_clip_returns_silence_without_loading_models() {
        let pipeline = DictationPipeline::new(Config::default());
        let res = pipeline.transcribe(Vec::new(), None).unwrap();
        assert!(res.was_silent);
        assert!(res.raw.is_empty());
    }

    #[test]
    fn no_model_configured_is_a_clean_error() {
        let pipeline = DictationPipeline::new(Config::default());
        let clip = vec![0.1f32; 16000 * 3];
        assert!(pipeline.transcribe(clip, None).is_err());
    }
}
