//! Inference engines, behind cargo features so the core compiles (and
//! unit-tests) on any host without a C/C++ toolchain. The mobile build
//! scripts enable both features when cross-compiling.
//!
//! - `whisper` → whisper.cpp via whisper-rs (STT)
//! - `llama`   → llama.cpp via llama-cpp-2 (LFM2 refiner)

#[cfg(feature = "whisper")]
pub mod whisper;
#[cfg(feature = "whisper")]
pub use whisper::WhisperEngine;

#[cfg(feature = "llama")]
pub mod llama;
#[cfg(feature = "llama")]
pub use llama::LlmEngine;

/// Shared error type surfaced through UniFFI.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("model not loaded: {0}")]
    NotLoaded(String),
    #[error("{0}")]
    Load(String),
    #[error("{0}")]
    Run(String),
}

impl EngineError {
    pub fn load(e: impl std::fmt::Display) -> Self {
        EngineError::Load(e.to_string())
    }
    pub fn run(e: impl std::fmt::Display) -> Self {
        EngineError::Run(e.to_string())
    }
}

#[cfg(not(feature = "whisper"))]
pub struct WhisperEngine;

#[cfg(not(feature = "whisper"))]
impl WhisperEngine {
    pub fn load(_model_path: &str, _language: &str, _n_threads: i32) -> Result<Self, EngineError> {
        Err(EngineError::Load(
            "built without the `whisper` cargo feature".into(),
        ))
    }
    pub fn transcribe(&self, _samples: &[f32]) -> Result<String, EngineError> {
        Err(EngineError::Run(
            "built without the `whisper` cargo feature".into(),
        ))
    }
}

#[cfg(not(feature = "llama"))]
pub struct LlmEngine;

#[cfg(not(feature = "llama"))]
impl LlmEngine {
    pub fn load(_model_path: &str, _n_threads: i32) -> Result<Self, EngineError> {
        Err(EngineError::Load(
            "built without the `llama` cargo feature".into(),
        ))
    }
    pub fn refine(&self, _system_prompt: &str, _raw: &str) -> Result<String, EngineError> {
        Err(EngineError::Run(
            "built without the `llama` cargo feature".into(),
        ))
    }
}
