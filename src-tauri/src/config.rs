use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PolishPrompt {
    pub id: String,
    pub name: String,
    pub system: String,
    pub template: String,
}

impl PolishPrompt {
    pub fn render(&self, text: &str) -> String {
        self.template.replace("{text}", text)
    }
}

pub fn default_polish_hotkey() -> String {
    "Cmd+Shift+K".to_string()
}

pub fn default_active_polish_prompt() -> String {
    "improve".to_string()
}

pub fn default_polish_prompts() -> Vec<PolishPrompt> {
    vec![
        PolishPrompt {
            id: "improve".into(),
            name: "Improve Writing".into(),
            system: "You are a concise writing assistant. Return only the improved text with no preamble or explanation.".into(),
            template: "Improve the following text:\n\n{text}".into(),
        },
        PolishPrompt {
            id: "grammar".into(),
            name: "Fix Grammar".into(),
            system: "You are a grammar expert. Return only the corrected text with no preamble or explanation.".into(),
            template: "Fix the grammar and spelling in the following text:\n\n{text}".into(),
        },
        PolishPrompt {
            id: "concise".into(),
            name: "Make Concise".into(),
            system: "You are a concise writing assistant. Return only the shortened text with no preamble or explanation.".into(),
            template: "Make the following text more concise while preserving its meaning:\n\n{text}".into(),
        },
        PolishPrompt {
            id: "friendly".into(),
            name: "Make Friendly".into(),
            system: "You are a friendly writing assistant. Return only the rewritten text with no preamble or explanation.".into(),
            template: "Rewrite the following text in a friendlier, warmer tone:\n\n{text}".into(),
        },
        PolishPrompt {
            id: "professional".into(),
            name: "Make Professional".into(),
            system: "You are a professional writing assistant. Return only the rewritten text with no preamble or explanation.".into(),
            template: "Rewrite the following text in a more professional tone:\n\n{text}".into(),
        },
        PolishPrompt {
            id: "simplify".into(),
            name: "Simplify".into(),
            system: "You are a writing assistant that simplifies text. Return only the simplified text with no preamble or explanation.".into(),
            template: "Simplify the following text so it is easy to understand:\n\n{text}".into(),
        },
    ]
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub hotkey: String,
    pub whisper_model_path: String,
    pub llm_model_path: String,
    pub refine_prompt: String,
    pub use_llm_refinement: bool,
    pub language: String,
    /// Paste the raw Whisper transcript as soon as it's ready, then replace
    /// it with the refined version when the LLM finishes. Drastically reduces
    /// perceived latency at the cost of a brief on-screen flash. Replacement
    /// is skipped if the refinement takes longer than a couple of seconds
    /// (so the user typing afterwards isn't clobbered).
    ///
    /// Off by default while we shake out edge cases — the classic
    /// refine-then-paste path is more thoroughly battle-tested. Users can
    /// opt in via Settings.
    #[serde(default)]
    pub fast_paste: bool,

    /// Restore the user's clipboard after pasting the transcript. Off by
    /// default because (a) the user just asked us to dictate something, so
    /// they expect the dictated text to be available for re-paste, and
    /// (b) silently swapping the clipboard back to old contents can hide
    /// our paste from the user when the Cmd+V didn't land in a text field
    /// for any reason. Enable in Settings if you'd rather we preserve your
    /// prior clipboard contents.
    #[serde(default)]
    pub restore_clipboard: bool,

    /// Maximum recording length in seconds. This bounds the in-memory audio
    /// buffer if a hotkey is accidentally held down or a release event is lost.
    #[serde(default = "default_max_recording_seconds")]
    pub max_recording_seconds: u32,

    /// Native inference threads for Whisper and the LLM. `0` means "auto" and
    /// uses the existing half-of-available-cores heuristic.
    #[serde(default)]
    pub inference_threads: u32,

    /// Seconds of inactivity after which loaded models are dropped from
    /// memory. Models reload (lazily) on the next dictation, which costs a
    /// couple of seconds of latency but frees ~1 GB of RAM. `0` disables
    /// unloading entirely (models stay resident once loaded).
    #[serde(default = "default_idle_unload_secs")]
    pub idle_unload_secs: u32,

    /// Show OpenWhisper in the Cmd+Tab app switcher (and the Dock). Off by
    /// default — this is a menu-bar app, so it stays out of the switcher
    /// unless the user opts in.
    #[serde(default)]
    pub show_in_app_switcher: bool,

    /// Give the refiner the text around the cursor (read via Accessibility,
    /// never from password fields) so it can fix mishearings and match the
    /// surrounding terminology. Stays on-device. On by default.
    #[serde(default = "default_use_context")]
    pub use_context: bool,

    /// Global shortcut that polishes the currently selected text in any app
    /// (TextSnap-style: copy selection → local LLM rewrite → paste back).
    /// Defaults to Cmd+Shift+K. Editable in Settings.
    #[serde(default = "default_polish_hotkey")]
    pub polish_hotkey: String,

    /// Rewrite presets for the polish flow. Each has a `{text}` placeholder
    /// where the selection goes. Ported from TextSnap's defaults; the LLM
    /// here is local instead of an online model.
    #[serde(default = "default_polish_prompts")]
    pub polish_prompts: Vec<PolishPrompt>,

    /// Id of the active entry in `polish_prompts`.
    #[serde(default = "default_active_polish_prompt")]
    pub active_polish_prompt_id: String,

    /// Master switch for the polish flow. Off hides it from onboarding and
    /// unregisters the shortcut.
    #[serde(default = "default_polish_enabled")]
    pub polish_enabled: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: default_hotkey(),
            whisper_model_path: String::new(),
            llm_model_path: String::new(),
            refine_prompt: DEFAULT_REFINE_PROMPT.to_string(),
            use_llm_refinement: true,
            language: "auto".to_string(),
            fast_paste: false,
            restore_clipboard: false,
            max_recording_seconds: default_max_recording_seconds(),
            inference_threads: 0,
            idle_unload_secs: default_idle_unload_secs(),
            show_in_app_switcher: false,
            use_context: default_use_context(),
            polish_hotkey: default_polish_hotkey(),
            polish_prompts: default_polish_prompts(),
            active_polish_prompt_id: default_active_polish_prompt(),
            polish_enabled: true,
        }
    }
}

pub fn default_use_context() -> bool {
    true
}

pub fn default_polish_enabled() -> bool {
    true
}

impl Config {
    pub fn active_polish_prompt(&self) -> Option<&PolishPrompt> {
        if self.polish_prompts.is_empty() {
            return None;
        }
        self.polish_prompts
            .iter()
            .find(|p| p.id == self.active_polish_prompt_id)
            .or_else(|| self.polish_prompts.first())
    }
}

pub fn default_max_recording_seconds() -> u32 {
    120
}

pub fn default_idle_unload_secs() -> u32 {
    600
}

pub fn resolve_inference_threads(configured: u32) -> i32 {
    if configured > 0 {
        return configured.clamp(1, 32) as i32;
    }
    std::thread::available_parallelism()
        .map(|n| ((n.get() / 2).max(2)) as i32)
        .unwrap_or(2)
}

#[cfg(target_os = "macos")]
fn default_hotkey() -> String {
    "Fn".into()
}

#[cfg(not(target_os = "macos"))]
fn default_hotkey() -> String {
    "Fn".into()
}

pub const DEFAULT_REFINE_PROMPT: &str = "You are a dictation refinement assistant. Rewrite the following raw speech-to-text transcription as a clean, well-punctuated message. Remove filler words (um, uh, like, you know), false starts, and verbal tics. Preserve the speaker's intent, tone, and meaning exactly. Do not add new information. Output ONLY the rewritten message, with no preamble, no quotes, and no explanation.";

pub fn config_path() -> PathBuf {
    let dir = dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("openwhisper");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("config.json")
}

pub fn load() -> Config {
    let path = config_path();
    let mut cfg = if let Ok(s) = std::fs::read_to_string(&path) {
        serde_json::from_str::<Config>(&s).unwrap_or_default()
    } else {
        Config::default()
    };

    // Auto-populate default model paths if the bundled/downloaded files exist
    // in the user's data dir but the config doesn't reference them yet.
    let data_models = dirs::data_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("openwhisper")
        .join("models");
    if cfg.whisper_model_path.is_empty() {
        // Prefer the current default (small.en); fall back to the older base.en
        // so existing installs aren't forced to re-download.
        for name in ["ggml-small.en.bin", "ggml-base.en.bin"] {
            let p = data_models.join(name);
            if p.exists() {
                cfg.whisper_model_path = p.to_string_lossy().into_owned();
                break;
            }
        }
    }
    if cfg.llm_model_path.is_empty() {
        // Prefer the current default (Qwen3 4B Instruct); fall back to older
        // GGUFs so existing installs aren't forced to re-download.
        for name in [
            "Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
            "Qwen3.5-4B-Q4_K_M.gguf",
            "gemma-4-E4B-it-Q4_K_M.gguf",
            "gemma-4-E2B-it-Q4_K_M.gguf",
        ] {
            let p = data_models.join(name);
            if p.exists() {
                cfg.llm_model_path = p.to_string_lossy().into_owned();
                break;
            }
        }
    }
    // Backfill polish defaults for configs written before the TextSnap port.
    // serde(default) already covers missing keys on parse, but an existing
    // file may carry an explicitly empty list/hotkey — repair those here.
    if cfg.polish_prompts.is_empty() {
        cfg.polish_prompts = default_polish_prompts();
    }
    if cfg.polish_hotkey.trim().is_empty() {
        cfg.polish_hotkey = default_polish_hotkey();
    }
    if cfg
        .polish_prompts
        .iter()
        .all(|p| p.id != cfg.active_polish_prompt_id)
    {
        cfg.active_polish_prompt_id = cfg
            .polish_prompts
            .first()
            .map(|p| p.id.clone())
            .unwrap_or_else(default_active_polish_prompt);
    }
    cfg
}

pub fn save(cfg: &Config) -> std::io::Result<()> {
    let path = config_path();
    let s = serde_json::to_string_pretty(cfg).unwrap();
    std::fs::write(path, s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_switcher_defaults_to_hidden() {
        assert!(!Config::default().show_in_app_switcher);
    }

    #[test]
    fn app_switcher_missing_from_json_stays_hidden() {
        let cfg: Config = serde_json::from_str(
            r#"{
                "hotkey": "Fn",
                "whisper_model_path": "",
                "llm_model_path": "",
                "refine_prompt": "x",
                "use_llm_refinement": true,
                "language": "auto"
            }"#,
        )
        .unwrap();
        assert!(!cfg.show_in_app_switcher);
    }

    #[test]
    fn polish_defaults_backfilled_for_old_configs() {
        let cfg: Config = serde_json::from_str(
            r#"{
                "hotkey": "Fn",
                "whisper_model_path": "",
                "llm_model_path": "",
                "refine_prompt": "x",
                "use_llm_refinement": true,
                "language": "auto"
            }"#,
        )
        .unwrap();
        assert_eq!(cfg.polish_hotkey, "Cmd+Shift+K");
        assert_eq!(cfg.polish_prompts.len(), 6);
        assert_eq!(cfg.active_polish_prompt_id, "improve");
        assert!(cfg.polish_enabled);
        assert!(cfg.active_polish_prompt().is_some());
    }

    #[test]
    fn polish_template_renders_selection() {
        let prompts = default_polish_prompts();
        let improve = prompts.iter().find(|p| p.id == "improve").unwrap();
        assert!(improve.render("hello").contains("hello"));
        assert!(!improve.render("hello").contains("{text}"));
    }
}
