//! Model catalog: the small, mobile-appropriate models this app ships.
//!
//! STT policy (mobile): `base.en-q5_1` is the default quality floor for
//! dictation; `tiny.en-q5_1` is the low-RAM escape hatch for keyboard
//! extensions; `small.en-q5_1` is the quality step-up.
//! Refiner policy: LFM2-700M Q4_K_M default (best instruction-following per
//! MB in the sub-1B class, edge-first, non-thinking), LFM2-350M for
//! memory-constrained processes (iOS keyboard extension).

use crate::config::Config;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct ModelInfo {
    pub id: String,
    /// "stt" or "llm"
    pub kind: String,
    pub display_name: String,
    pub url: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub is_default: bool,
}

const WHISPER_HOST: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";
const LFM2_700: &str =
    "https://huggingface.co/LiquidAI/LFM2-700M-GGUF/resolve/main/LFM2-700M-Q4_K_M.gguf";
const LFM2_350: &str =
    "https://huggingface.co/LiquidAI/LFM2-350M-GGUF/resolve/main/LFM2-350M-Q4_K_M.gguf";

pub fn catalog() -> Vec<ModelInfo> {
    vec![
        ModelInfo {
            id: "whisper-base-en-q5_1".into(),
            kind: "stt".into(),
            display_name: "Whisper base.en (q5_1)".into(),
            url: format!("{WHISPER_HOST}/ggml-base.en-q5_1.bin"),
            file_name: "ggml-base.en-q5_1.bin".into(),
            size_bytes: 59_721_011,
            is_default: true,
        },
        ModelInfo {
            id: "whisper-tiny-en-q5_1".into(),
            kind: "stt".into(),
            display_name: "Whisper tiny.en (q5_1) — low RAM".into(),
            url: format!("{WHISPER_HOST}/ggml-tiny.en-q5_1.bin"),
            file_name: "ggml-tiny.en-q5_1.bin".into(),
            size_bytes: 32_166_155,
            is_default: false,
        },
        ModelInfo {
            id: "whisper-small-en-q5_1".into(),
            kind: "stt".into(),
            display_name: "Whisper small.en (q5_1) — best quality".into(),
            url: format!("{WHISPER_HOST}/ggml-small.en-q5_1.bin"),
            file_name: "ggml-small.en-q5_1.bin".into(),
            size_bytes: 190_098_681,
            is_default: false,
        },
        ModelInfo {
            id: "lfm2-700m-q4_k_m".into(),
            kind: "llm".into(),
            display_name: "LFM2-700M (Q4_K_M) — refiner".into(),
            url: LFM2_700.into(),
            file_name: "LFM2-700M-Q4_K_M.gguf".into(),
            size_bytes: 451_000_000,
            is_default: true,
        },
        ModelInfo {
            id: "lfm2-350m-q4_k_m".into(),
            kind: "llm".into(),
            display_name: "LFM2-350M (Q4_K_M) — low RAM refiner".into(),
            url: LFM2_350.into(),
            file_name: "LFM2-350M-Q4_K_M.gguf".into(),
            size_bytes: 221_000_000,
            is_default: false,
        },
    ]
}

pub fn default_stt() -> ModelInfo {
    catalog()
        .into_iter()
        .find(|m| m.kind == "stt" && m.is_default)
        .expect("catalog must have a default stt model")
}

pub fn default_llm() -> ModelInfo {
    catalog()
        .into_iter()
        .find(|m| m.kind == "llm" && m.is_default)
        .expect("catalog must have a default llm model")
}

/// Fill in a config's model paths from the models directory if they are
/// empty — mirrors the desktop auto-population behavior.
pub fn auto_populate_models(cfg: &mut Config, models_dir: &str) {
    use std::path::Path;
    let dir = Path::new(models_dir);
    if cfg.whisper_model_path.is_empty() {
        for info in catalog().iter().filter(|m| m.kind == "stt") {
            let p = dir.join(&info.file_name);
            if p.exists() {
                cfg.whisper_model_path = p.to_string_lossy().into_owned();
                break;
            }
        }
    }
    if cfg.llm_model_path.is_empty() {
        for info in catalog().iter().filter(|m| m.kind == "llm") {
            let p = dir.join(&info.file_name);
            if p.exists() {
                cfg.llm_model_path = p.to_string_lossy().into_owned();
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_urls_are_https_and_ungated_hf() {
        for m in catalog() {
            assert!(m.url.starts_with("https://huggingface.co/"), "{}", m.id);
        }
    }

    #[test]
    fn exactly_one_default_per_kind() {
        for kind in ["stt", "llm"] {
            let n = catalog()
                .iter()
                .filter(|m| m.kind == kind && m.is_default)
                .count();
            assert_eq!(n, 1, "kind {kind}");
        }
    }
}
