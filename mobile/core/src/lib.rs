//! OpenWhisper Mobile — shared core for the iOS and Android apps.
//!
//! Everything platform-independent lives here and is exposed to Kotlin and
//! Swift through UniFFI: configuration, the model catalog, the silence
//! gate, and the dictation pipeline (whisper.cpp → LFM2 refiner).
//!
//! Audio capture, text insertion, and model downloads stay native — they
//! are the parts where iOS and Android genuinely differ.

pub mod config;
pub mod engine;
pub mod models;
pub mod pipeline;
pub mod silence;

uniffi::setup_scaffolding!();
