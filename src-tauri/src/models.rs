//! First-run model download support.
//!
//! Downloads default Whisper + LLM models into the user's data directory
//! (`~/Library/Application Support/openwhisper/models` on macOS) and reports
//! progress to the frontend via Tauri events.

use anyhow::{anyhow, Context, Result};
use futures_util::StreamExt;
use serde::Serialize;
use std::path::PathBuf;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelKind {
    Whisper,
    Llm,
}

impl ModelKind {
    fn url(self) -> &'static str {
        match self {
            ModelKind::Whisper => {
                "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en.bin"
            }
            // Qwen3 4B Instruct 2507, Q4_K_M (~2.3 GB). Dense 4B refiner —
            // non-thinking by design. Unsloth mirror is anonymous-downloadable.
            ModelKind::Llm => {
                "https://huggingface.co/unsloth/Qwen3-4B-Instruct-2507-GGUF/resolve/main/Qwen3-4B-Instruct-2507-Q4_K_M.gguf"
            }
        }
    }

    pub fn filename(self) -> &'static str {
        match self {
            ModelKind::Whisper => "ggml-small.en.bin",
            ModelKind::Llm => "Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ModelKind::Whisper => "Whisper small.en",
            ModelKind::Llm => "Qwen3 4B Instruct 2507",
        }
    }

    fn key(self) -> &'static str {
        match self {
            ModelKind::Whisper => "whisper",
            ModelKind::Llm => "llm",
        }
    }
}

pub fn models_dir() -> PathBuf {
    let dir = dirs::data_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("openwhisper")
        .join("models");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn model_path(kind: ModelKind) -> PathBuf {
    models_dir().join(kind.filename())
}

#[derive(Serialize)]
pub struct ModelStatus {
    pub key: &'static str,
    pub filename: &'static str,
    pub path: String,
    pub exists: bool,
    pub size: u64,
}

pub fn status(kind: ModelKind) -> ModelStatus {
    status_with_config(kind, "")
}

/// Like [`status`], but also treats the user's configured model path as
/// "installed" when it points to an existing file. This avoids prompting the
/// user to re-download a model they have already supplied via Browse… or by
/// dropping a file onto the default location with a different filename.
pub fn status_with_config(kind: ModelKind, configured_path: &str) -> ModelStatus {
    let default_path = model_path(kind);
    let (path, exists, size) = if !configured_path.is_empty() {
        match std::fs::metadata(configured_path) {
            Ok(m) => (PathBuf::from(configured_path), true, m.len()),
            Err(_) => match std::fs::metadata(&default_path) {
                Ok(m) => (default_path, true, m.len()),
                Err(_) => (PathBuf::from(configured_path), false, 0),
            },
        }
    } else {
        match std::fs::metadata(&default_path) {
            Ok(m) => (default_path, true, m.len()),
            Err(_) => (default_path, false, 0),
        }
    };
    ModelStatus {
        key: kind.key(),
        filename: kind.filename(),
        path: path.to_string_lossy().into_owned(),
        exists,
        size,
    }
}

#[derive(Clone, Serialize)]
struct ProgressEvent<'a> {
    key: &'a str,
    filename: &'a str,
    downloaded: u64,
    total: u64,
    done: bool,
}

pub async fn download(app: AppHandle, kind: ModelKind) -> Result<PathBuf> {
    download_file(app, kind.key(), kind.filename(), kind.url(), model_path(kind)).await
}

pub async fn download_file(
    app: AppHandle,
    key: &str,
    filename: &str,
    url: &str,
    dest: PathBuf,
) -> Result<PathBuf> {
    if dest.exists() {
        return Ok(dest);
    }
    let tmp = dest.with_extension("part");
    if tmp.exists() {
        let _ = tokio::fs::remove_file(&tmp).await;
    }

    let client = reqwest::Client::builder()
        .user_agent("openwhisper/0.1")
        .connect_timeout(DOWNLOAD_CONNECT_TIMEOUT)
        .build()?;

    let resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("requesting {}", url))?;
    if !resp.status().is_success() {
        return Err(anyhow!(
            "download failed for {}: HTTP {}",
            filename,
            resp.status()
        ));
    }
    let total = resp.content_length().unwrap_or(0);

    if let Some(parent) = tmp.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    let mut file = tokio::fs::File::create(&tmp)
        .await
        .with_context(|| format!("creating {}", tmp.display()))?;

    let mut downloaded: u64 = 0;
    let mut last_emit: u64 = 0;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = tokio::time::timeout(DOWNLOAD_IDLE_TIMEOUT, stream.next())
        .await
        .with_context(|| format!("download stalled for {}", filename))?
    {
        let chunk = chunk.context("reading chunk")?;
        file.write_all(&chunk).await.context("writing chunk")?;
        downloaded += chunk.len() as u64;
        if downloaded - last_emit > 256 * 1024 || downloaded == total {
            last_emit = downloaded;
            let _ = app.emit(
                "model-progress",
                ProgressEvent {
                    key: key,
                    filename: filename,
                    downloaded,
                    total,
                    done: false,
                },
            );
        }
    }
    file.flush().await.context("flushing model file")?;
    file.sync_all().await.context("syncing model file")?;
    drop(file);

    tokio::fs::rename(&tmp, &dest)
        .await
        .with_context(|| format!("renaming {} -> {}", tmp.display(), dest.display()))?;
    if let Some(parent) = dest.parent() {
        if let Ok(dir) = std::fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }

    let _ = app.emit(
        "model-progress",
        ProgressEvent {
            key: key,
            filename: filename,
            downloaded,
            total,
            done: true,
        },
    );
    Ok(dest)
}

// ---------------------------------------------------------------------------
// Whisper catalog
// ---------------------------------------------------------------------------

/// A curated, whisper.cpp-compatible speech model the user can pick from.
/// Sizes are the exact `Content-Length` from Hugging Face (checked 2026-12-01).
/// Everything here loads through the existing `whisper-rs` engine, so
/// switching models needs no new inference backend.
pub struct WhisperModel {
    pub id: &'static str,
    pub name: &'static str,
    pub filename: &'static str,
    pub url: &'static str,
    pub size: u64,
    pub description: &'static str,
    /// "recommended" | "accurate" | "fast" | "small" | "" — drives the badge.
    pub badge: &'static str,
    pub multilingual: bool,
}

pub const WHISPER_CATALOG: &[WhisperModel] = &[
    WhisperModel {
        id: "large-v3-turbo-q5_0",
        name: "Whisper Large v3 Turbo (Q5)",
        filename: "ggml-large-v3-turbo-q5_0.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
        size: 574_041_195,
        description: "Best all-around choice. Large-v3 accuracy at a fraction of the size, 99 languages.",
        badge: "recommended",
        multilingual: true,
    },
    WhisperModel {
        id: "large-v3-turbo-q8_0",
        name: "Whisper Large v3 Turbo (Q8)",
        filename: "ggml-large-v3-turbo-q8_0.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q8_0.bin",
        size: 874_188_075,
        description: "Near-lossless Turbo. Pick this if Q5 ever mishears. 99 languages.",
        badge: "accurate",
        multilingual: true,
    },
    WhisperModel {
        id: "distil-large-v3.5",
        name: "Distil-Whisper Large v3.5",
        filename: "ggml-distil-large-v3.5.bin",
        url: "https://huggingface.co/distil-whisper/distil-large-v3.5-ggml/resolve/main/ggml-model.bin",
        size: 1_519_521_155,
        description: "Large-v3 class English accuracy with a 2-layer decoder. Fast on Apple Silicon or a GPU. English only.",
        badge: "fast",
        multilingual: false,
    },
    WhisperModel {
        id: "small.en",
        name: "Whisper Small (English)",
        filename: "ggml-small.en.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en.bin",
        size: 487_614_201,
        description: "The previous default. Solid English dictation on any Mac.",
        badge: "",
        multilingual: false,
    },
    WhisperModel {
        id: "small.en-q5_1",
        name: "Whisper Small (English, Q5)",
        filename: "ggml-small.en-q5_1.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en-q5_1.bin",
        size: 190_098_681,
        description: "Small.en quality in under 200 MB. Good for low disk or RAM.",
        badge: "small",
        multilingual: false,
    },
    WhisperModel {
        id: "base.en",
        name: "Whisper Base (English)",
        filename: "ggml-base.en.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en.bin",
        size: 147_964_211,
        description: "Lightweight and quick, but misses more words. Use as a fallback.",
        badge: "",
        multilingual: false,
    },
    WhisperModel {
        id: "large-v3-q5_0",
        name: "Whisper Large v3 (Q5)",
        filename: "ggml-large-v3-q5_0.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-q5_0.bin",
        size: 1_081_140_203,
        description: "Full 32-layer decoder for the hardest audio and rare languages. Slower than Turbo.",
        badge: "",
        multilingual: true,
    },
];

pub fn whisper_model(id: &str) -> Option<&'static WhisperModel> {
    WHISPER_CATALOG.iter().find(|m| m.id == id)
}

impl WhisperModel {
    pub fn path(&self) -> PathBuf {
        models_dir().join(self.filename)
    }
}

#[derive(Serialize)]
pub struct WhisperModelInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub badge: &'static str,
    pub multilingual: bool,
    pub size: u64,
    pub installed: bool,
    pub selected: bool,
}

pub fn whisper_catalog(selected_path: &str) -> Vec<WhisperModelInfo> {
    WHISPER_CATALOG
        .iter()
        .map(|m| {
            let path = m.path();
            WhisperModelInfo {
                id: m.id,
                name: m.name,
                description: m.description,
                badge: m.badge,
                multilingual: m.multilingual,
                size: m.size,
                installed: path.exists(),
                selected: !selected_path.is_empty()
                    && std::path::Path::new(selected_path) == path.as_path(),
            }
        })
        .collect()
}
