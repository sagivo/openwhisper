pub mod audio;
pub mod config;
pub mod fn_hotkey;
pub mod injector;
pub mod llm_engine;
pub mod models;
pub mod permissions;
pub mod whisper_engine;

use anyhow::{anyhow, Result};
use config::Config;
use crossbeam_channel::{bounded, Sender};
use parking_lot::Mutex;
use serde::Serialize;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_global_shortcut::{
    Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutEvent, ShortcutState,
};

const TRAY_ID: &str = "main";
/// Number of embedded recording animation frames (see
/// `scripts/gen-tray-icons.py`).
#[cfg(target_os = "macos")]
const TRAY_REC_FRAMES: usize = 8;
/// Frame counter for the recording tray animation, advanced by the ~80 ms
/// `Status::Recording` level updates.
#[cfg(target_os = "macos")]
static TRAY_FRAME: AtomicUsize = AtomicUsize::new(0);

use audio::Recorder;
use llm_engine::LlmEngine;
use whisper_engine::WhisperEngine;

/// Status payload mirrored to the frontend overlay.
#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Status {
    Idle,
    Recording { level: f32 },
    Transcribing,
    Refining,
    Polishing,
    Injecting,
    Error { message: String },
}

/// Persistent engine readiness payload, emitted on load and whenever it
/// changes. The Settings UI binds to this so users can see at a glance what's
/// missing/broken instead of getting a generic error at dictation time.
#[derive(Clone, Default, Serialize)]
struct EngineStatus {
    whisper_loaded: bool,
    whisper_error: Option<String>,
    llm_loaded: bool,
    llm_error: Option<String>,
    hotkey: String,
    hotkey_registered: bool,
    hotkey_error: Option<String>,
    polish_hotkey: String,
    polish_registered: bool,
    polish_error: Option<String>,
}

/// Pipeline jobs handed off from the hotkey thread.
enum Job {
    Process(Vec<f32>),
    ReloadModels,
    UnloadModels,
}

pub struct AppState {
    config: Mutex<Config>,
    recorder: Arc<Recorder>,
    whisper: Mutex<Option<Arc<WhisperEngine>>>,
    llm: Mutex<Option<Arc<LlmEngine>>>,
    job_tx: Mutex<Option<Sender<Job>>>,
    /// Tracks the currently registered hotkey for re-registration.
    current_hotkey: Mutex<Option<Shortcut>>,
    /// Tracks the currently registered polish shortcut (TextSnap-style).
    current_polish_hotkey: Mutex<Option<Shortcut>>,
    /// Latest known engine readiness. Mirrored to the frontend whenever it
    /// changes via the `engine-status` event.
    engine_status: Mutex<EngineStatus>,
    /// Last tooltip text set on the tray icon. Used to skip redundant
    /// `set_tooltip` syscalls when the text hasn't changed.
    last_tray_tooltip: Mutex<&'static str>,
    /// Last time the engines were used (or loaded). Drives the idle-unload
    /// monitor. `None` until the first load/use — models never load eagerly
    /// at startup, so there's nothing to unload before then.
    last_activity: Mutex<Option<Instant>>,
    /// Version string of an update that has been downloaded and is waiting
    /// for a restart. `None` until the updater finishes installing.
    pending_update: Mutex<Option<String>>,
    /// Tray item / menu used to offer a restart once an update is staged.
    restart_item: Mutex<Option<tauri::menu::MenuItem<tauri::Wry>>>,
    tray_menu: Mutex<Option<tauri::menu::Menu<tauri::Wry>>>,
}

impl AppState {
    fn new() -> Self {
        Self {
            config: Mutex::new(config::load()),
            recorder: Arc::new(Recorder::new()),
            whisper: Mutex::new(None),
            llm: Mutex::new(None),
            job_tx: Mutex::new(None),
            current_hotkey: Mutex::new(None),
            current_polish_hotkey: Mutex::new(None),
            engine_status: Mutex::new(EngineStatus::default()),
            last_tray_tooltip: Mutex::new(""),
            last_activity: Mutex::new(None),
            pending_update: Mutex::new(None),
            restart_item: Mutex::new(None),
            tray_menu: Mutex::new(None),
        }
    }
}

fn emit_engine_status(app: &AppHandle) {
    let snapshot = app.state::<AppState>().engine_status.lock().clone();
    let _ = app.emit("engine-status", snapshot);
}

#[tauri::command]
fn get_engine_status(state: State<AppState>) -> EngineStatus {
    state.engine_status.lock().clone()
}

// ---------------------------------------------------------------------------
// Tauri commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_config(state: State<AppState>) -> Config {
    state.config.lock().clone()
}

#[tauri::command]
fn save_config(app: AppHandle, state: State<AppState>, config: Config) -> Result<(), String> {
    // Guard against the dictation and polish shortcuts colliding — the global
    // handler couldn't tell them apart and one flow would starve the other.
    if !config.polish_hotkey.trim().is_empty()
        && config.polish_enabled
        && config.polish_hotkey.trim().to_ascii_lowercase() == config.hotkey.trim().to_ascii_lowercase()
    {
        return Err("Polish shortcut must differ from the dictation key.".into());
    }
    config::save(&config).map_err(|e| e.to_string())?;
    let (old_hotkey, old_polish_hotkey, old_polish_enabled, old_show_in_app_switcher) = {
        let old = state.config.lock();
        (
            old.hotkey.clone(),
            old.polish_hotkey.clone(),
            old.polish_enabled,
            old.show_in_app_switcher,
        )
    };
    *state.config.lock() = config.clone();
    if old_hotkey != config.hotkey {
        register_hotkey(&app, &config.hotkey).map_err(|e| e.to_string())?;
    }
    if old_polish_hotkey != config.polish_hotkey || old_polish_enabled != config.polish_enabled {
        register_polish_hotkey(&app, &config.polish_hotkey, config.polish_enabled)
            .map_err(|e| e.to_string())?;
    }
    if old_show_in_app_switcher != config.show_in_app_switcher {
        apply_app_switcher_visibility(&app, config.show_in_app_switcher);
    }
    Ok(())
}

/// Cmd+Tab / Dock visibility. Accessory (the default) keeps OpenWhisper in the
/// menu bar only; Regular puts it in the app switcher like a normal app.
fn apply_app_switcher_visibility(app: &AppHandle, show: bool) {
    #[cfg(target_os = "macos")]
    {
        let policy = if show {
            tauri::ActivationPolicy::Regular
        } else {
            tauri::ActivationPolicy::Accessory
        };
        if let Err(e) = app.set_activation_policy(policy) {
            log::warn!("failed to set activation policy: {e}");
        }
    }
    let _ = (app, show);
}

#[tauri::command]
fn reload_models(state: State<AppState>) -> Result<(), String> {
    let tx = state.job_tx.lock().clone();
    if let Some(tx) = tx {
        tx.try_send(Job::ReloadModels).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn pick_file(app: AppHandle, kind: String) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let (name, exts): (&str, Vec<&str>) = match kind.as_str() {
        "whisper" => ("Whisper GGML model", vec!["bin", "ggml"]),
        "llm" => ("GGUF model", vec!["gguf"]),
        _ => ("Model", vec![]),
    };
    let path = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .add_filter(name, &exts)
            .blocking_pick_file()
            .and_then(|p| p.into_path().ok())
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(path.map(|p: PathBuf| p.to_string_lossy().into_owned()))
}

/// Test command: records `seconds` seconds from the default mic and runs the
/// full pipeline (transcription + refinement + text injection). Returns the
/// final text. Useful for verifying mic + Whisper + LLM + injection without
/// needing a hotkey press.
#[tauri::command]
async fn test_dictate(app: AppHandle, seconds: u64, inject: bool) -> Result<String, String> {
    let state = app.state::<AppState>();
    // Settings may be used long after an idle unload; lazily reload first.
    {
        let app_load = app.clone();
        tauri::async_runtime::spawn_blocking(move || ensure_models_loaded(&app_load))
            .await
            .map_err(|e| e.to_string())?;
    }
    let recorder = state.recorder.clone();
    let whisper = state
        .whisper
        .lock()
        .clone()
        .ok_or_else(|| "Whisper not loaded".to_string())?;
    let llm = state.llm.lock().clone();
    let cfg = state.config.lock().clone();

    recorder
        .start(cfg.max_recording_seconds)
        .map_err(|e| e.to_string())?;
    emit_status(&app, Status::Recording { level: 0.0 });
    tauri::async_runtime::spawn_blocking(move || {
        std::thread::sleep(Duration::from_secs(seconds));
    })
    .await
    .map_err(|e| e.to_string())?;

    let samples = recorder.stop().map_err(|e| e.to_string())?;
    emit_log(&app, &format!("Captured {} samples", samples.len()));

    emit_status(&app, Status::Transcribing);
    let raw = tauri::async_runtime::spawn_blocking(move || whisper.transcribe(&samples))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    emit_log(&app, &format!("Transcribed: {raw}"));

    let final_text = if cfg.use_llm_refinement {
        if let Some(llm) = llm {
            emit_status(&app, Status::Refining);
            let prompt = cfg.refine_prompt.clone();
            let raw_clone = raw.clone();
            match tauri::async_runtime::spawn_blocking(move || llm.refine(&prompt, &raw_clone))
                .await
                .map_err(|e| e.to_string())?
            {
                Ok(refined) if !refined.is_empty() => refined,
                _ => raw,
            }
        } else {
            raw
        }
    } else {
        raw
    };

    emit_log(&app, &format!("Final: {final_text}"));
    if inject {
        emit_status(&app, Status::Injecting);
        injector::type_text(final_text.clone(), cfg.restore_clipboard)
            .map_err(|e| e.to_string())?;
    }
    emit_status(&app, Status::Idle);
    Ok(final_text)
}

/// Quick microphone sanity check: opens the default input device, captures a
/// fraction of a second, and closes it again. Used by the Settings health
/// check so users get a "mic is connected" verdict without running a full
/// dictation.
#[tauri::command]
async fn check_mic(app: AppHandle) -> Result<(), String> {
    let rec = app.state::<AppState>().recorder.clone();
    tauri::async_runtime::spawn_blocking(move || {
        rec.start(1).map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_millis(250));
        rec.stop().map(|_| ()).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e: String| e)
}

/// The factory-default refinement prompt, so the Settings UI can offer a
/// "Reset to default" without duplicating the string in the frontend.
#[tauri::command]
fn default_prompt() -> String {
    config::DEFAULT_REFINE_PROMPT.to_string()
}

/// Factory-default polish presets (ported from TextSnap). Lets Settings offer
/// "Reset to defaults" without duplicating the list in the frontend.
#[tauri::command]
fn default_polish_prompts() -> Vec<config::PolishPrompt> {
    config::default_polish_prompts()
}

/// Refine an explicit string with the active (or specified) polish prompt
/// using the local LLM. No clipboard involved — used by the onboarding trial
/// and Settings smoke tests so users can try a rewrite without leaving the
/// window.
#[tauri::command]
async fn polish_text(
    app: AppHandle,
    text: String,
    #[allow(non_snake_case)] promptId: Option<String>,
) -> Result<String, String> {
    let (system, template) = {
        let cfg = app.state::<AppState>().config.lock().clone();
        let prompt = match promptId.as_deref() {
            Some(id) => cfg.polish_prompts.iter().find(|p| p.id == id),
            None => None,
        }
        .or_else(|| cfg.active_polish_prompt())
        .ok_or_else(|| "No polish prompt configured".to_string())?;
        (prompt.system.clone(), prompt.template.clone())
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("No text selected".to_string());
    }
    {
        let app_load = app.clone();
        tauri::async_runtime::spawn_blocking(move || ensure_models_loaded(&app_load))
            .await
            .map_err(|e| e.to_string())?;
    }
    let llm = app
        .state::<AppState>()
        .llm
        .lock()
        .clone()
        .ok_or_else(|| {
            app.state::<AppState>()
                .engine_status
                .lock()
                .llm_error
                .clone()
                .unwrap_or_else(|| "Local AI model not loaded".to_string())
        })?;
    let system_c = system.clone();
    let template_c = template.clone();
    let text_c = trimmed.to_string();
    tauri::async_runtime::spawn_blocking(move || llm.polish(&system_c, &template_c, &text_c))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// Global-shortcut entry point: capture the selection in the focused app,
/// rewrite it with the local LLM, and paste it back in place (TextSnap flow,
/// local model). Runs on a background thread so a slow rewrite never blocks
/// the dictation pipeline.
#[tauri::command]
fn polish_selection(app: AppHandle) {
    trigger_polish(&app);
}

#[tauri::command]
fn list_models(state: State<AppState>) -> Vec<models::ModelStatus> {
    let cfg = state.config.lock().clone();
    vec![
        models::status_with_config(models::ModelKind::Whisper, &cfg.whisper_model_path),
        models::status_with_config(models::ModelKind::Llm, &cfg.llm_model_path),
    ]
}

#[tauri::command]
fn list_whisper_models(state: State<AppState>) -> Vec<models::WhisperModelInfo> {
    let path = state.config.lock().whisper_model_path.clone();
    models::whisper_catalog(&path)
}

fn whisper_entry(id: &str) -> Result<&'static models::WhisperModel, String> {
    models::whisper_model(id).ok_or_else(|| format!("unknown model: {id}"))
}

/// Point the config at a catalog model and ask the engine to reload it.
fn select_whisper_path(app: &AppHandle, path: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    let mut cfg = state.config.lock().clone();
    cfg.whisper_model_path = path;
    config::save(&cfg).map_err(|e| e.to_string())?;
    *state.config.lock() = cfg;
    let tx = state.job_tx.lock().clone();
    if let Some(tx) = tx {
        let _ = tx.try_send(Job::ReloadModels);
    }
    Ok(())
}

#[tauri::command]
fn select_whisper_model(app: AppHandle, id: String) -> Result<(), String> {
    let m = whisper_entry(&id)?;
    if !m.path().exists() {
        return Err("Download this model first.".into());
    }
    select_whisper_path(&app, m.path().to_string_lossy().into_owned())
}

/// Download (if needed) and switch to a catalog model.
#[tauri::command]
async fn download_whisper_model(app: AppHandle, id: String) -> Result<(), String> {
    let m = whisper_entry(&id)?;
    models::download_file(app.clone(), "whisper-catalog", m.filename, m.url, m.path())
        .await
        .map_err(|e| e.to_string())?;
    select_whisper_path(&app, m.path().to_string_lossy().into_owned())
}

#[tauri::command]
fn delete_whisper_model(app: AppHandle, id: String) -> Result<(), String> {
    let m = whisper_entry(&id)?;
    let path = m.path();
    let was_selected = {
        let state = app.state::<AppState>();
        let cfg = state.config.lock();
        std::path::Path::new(&cfg.whisper_model_path) == path.as_path()
    };
    if was_selected {
        // Fall back to any other installed catalog model so dictation keeps working.
        let fallback = models::WHISPER_CATALOG
            .iter()
            .find(|o| o.id != m.id && o.path().exists());
        match fallback {
            Some(o) => select_whisper_path(&app, o.path().to_string_lossy().into_owned())?,
            None => return Err("This is your only installed model. Download another first.".into()),
        }
    }
    std::fs::remove_file(&path).map_err(|e| e.to_string())
}

fn model_path_is_ready(path: &str) -> bool {
    !path.is_empty() && std::path::Path::new(path).exists()
}

fn bind_model_path(app: &AppHandle, kind: models::ModelKind, path_str: String) -> String {
    let state = app.state::<AppState>();
    let mut cfg = state.config.lock().clone();
    let current = match kind {
        models::ModelKind::Whisper => cfg.whisper_model_path.as_str(),
        models::ModelKind::Llm => cfg.llm_model_path.as_str(),
    };
    // Empty *or* a stale path (file moved/deleted, leftover from a previous
    // checkout) must be replaced. First-run setup downloads the default model
    // then loads whatever is in config — if we leave a missing path in place,
    // load fails with "whisper model not found" even though the download worked.
    if model_path_is_ready(current) {
        return path_str;
    }
    match kind {
        models::ModelKind::Whisper => cfg.whisper_model_path = path_str.clone(),
        models::ModelKind::Llm => cfg.llm_model_path = path_str.clone(),
    }
    let _ = config::save(&cfg);
    *state.config.lock() = cfg;
    path_str
}

#[tauri::command]
async fn download_model(app: AppHandle, kind: models::ModelKind) -> Result<String, String> {
    // If the user already has a valid model file (either at the default
    // download location or at a custom configured path), skip the download
    // and just return the existing path.
    let configured = {
        let state = app.state::<AppState>();
        let cfg = state.config.lock().clone();
        match kind {
            models::ModelKind::Whisper => cfg.whisper_model_path,
            models::ModelKind::Llm => cfg.llm_model_path,
        }
    };
    if model_path_is_ready(&configured) {
        return Ok(configured);
    }
    let default_path = models::model_path(kind);
    if default_path.exists() {
        return Ok(bind_model_path(
            &app,
            kind,
            default_path.to_string_lossy().into_owned(),
        ));
    }

    let path = models::download(app.clone(), kind)
        .await
        .map_err(|e| e.to_string())?;
    Ok(bind_model_path(
        &app,
        kind,
        path.to_string_lossy().into_owned(),
    ))
}

fn needs_onboarding(cfg: &Config) -> bool {
    let whisper_ok = model_path_is_ready(&cfg.whisper_model_path);
    let llm_ok = !cfg.use_llm_refinement || model_path_is_ready(&cfg.llm_model_path);
    !(whisper_ok && llm_ok)
}

#[derive(Clone, Serialize)]
struct SetupStatus {
    stage: &'static str,
    message: String,
}

fn emit_setup(app: &AppHandle, stage: &'static str, message: impl Into<String>) {
    let _ = app.emit(
        "setup-status",
        SetupStatus {
            stage,
            message: message.into(),
        },
    );
}

static SETUP_LOCK: once_cell::sync::Lazy<tokio::sync::Mutex<()>> =
    once_cell::sync::Lazy::new(|| tokio::sync::Mutex::new(()));
static SETUP_DONE: AtomicBool = AtomicBool::new(false);

/// First-run pipeline: download default models, load them, request mic +
/// Accessibility. The setup window is a progress view; this command is the
/// whole wizard.
#[tauri::command]
async fn start_setup(app: AppHandle) -> Result<(), String> {
    let _guard = SETUP_LOCK.lock().await;
    if SETUP_DONE.load(Ordering::SeqCst) {
        emit_setup(&app, "ready", "Ready");
        return Ok(());
    }

    emit_setup(
        &app,
        "whisper",
        format!(
            "Downloading {}…",
            models::ModelKind::Whisper.display_name()
        ),
    );
    download_model(app.clone(), models::ModelKind::Whisper).await?;

    let use_llm = app.state::<AppState>().config.lock().use_llm_refinement;
    if use_llm {
        emit_setup(
            &app,
            "llm",
            format!("Downloading {}…", models::ModelKind::Llm.display_name()),
        );
        download_model(app.clone(), models::ModelKind::Llm).await?;
    }

    let already_loaded = {
        let s = app.state::<AppState>().engine_status.lock().clone();
        s.whisper_loaded && (!use_llm || s.llm_loaded)
    };
    if !already_loaded {
        emit_setup(&app, "load", "Loading models into memory…");
        let app_load = app.clone();
        tauri::async_runtime::spawn_blocking(move || load_models(&app_load))
            .await
            .map_err(|e| e.to_string())?;
    }

    let st = app.state::<AppState>().engine_status.lock().clone();
    if !st.whisper_loaded {
        let msg = st
            .whisper_error
            .unwrap_or_else(|| "Whisper failed to load".into());
        emit_setup(&app, "error", msg.clone());
        return Err(msg);
    }
    if use_llm && !st.llm_loaded {
        let msg = st
            .llm_error
            .unwrap_or_else(|| "Local AI model failed to load".into());
        emit_setup(&app, "error", msg.clone());
        return Err(msg);
    }

    emit_setup(&app, "mic", "Asking for microphone access…");
    let rec = app.state::<AppState>().recorder.clone();
    let mic = tauri::async_runtime::spawn_blocking(move || {
        rec.start(1)?;
        std::thread::sleep(Duration::from_millis(250));
        rec.stop().map(|_| ())
    })
    .await
    .map_err(|e| e.to_string())?;
    if let Err(e) = mic {
        let msg = format!("Microphone access failed: {e}");
        emit_setup(&app, "error", msg.clone());
        return Err(msg);
    }

    emit_setup(
        &app,
        "accessibility",
        "Asking for Accessibility so text can paste…",
    );
    let hotkey = app.state::<AppState>().config.lock().hotkey.clone();
    let _ = prompt_hotkey_access(&hotkey);
    if let Err(e) = register_hotkey(&app, &hotkey) {
        log::error!("failed to register hotkey '{hotkey}' after setup: {e}");
    }

    SETUP_DONE.store(true, Ordering::SeqCst);
    emit_setup(&app, "ready", "Ready");
    Ok(())
}

#[derive(Clone, Serialize)]
struct HotkeyAccess {
    accessibility: bool,
    input_monitoring: bool,
}

impl HotkeyAccess {
    fn ready(&self) -> bool {
        self.accessibility && self.input_monitoring
    }
}

fn prompt_hotkey_access(hotkey: &str) -> HotkeyAccess {
    let accessibility = permissions::prompt_accessibility();
    let input_monitoring = if permissions::hotkey_needs_listen_event(hotkey) {
        permissions::prompt_input_monitoring()
    } else {
        true
    };
    if !accessibility {
        permissions::open_accessibility_settings();
    } else if !input_monitoring {
        permissions::open_input_monitoring_settings();
    }
    HotkeyAccess {
        accessibility,
        input_monitoring,
    }
}

#[tauri::command]
fn hotkey_press(app: AppHandle) -> HotkeyAccess {
    let hotkey = app.state::<AppState>().config.lock().hotkey.clone();
    let access = prompt_hotkey_access(&hotkey);
    if access.ready() {
        if permissions::hotkey_needs_listen_event(&hotkey) {
            let _ = register_hotkey(&app, &hotkey);
        }
        on_hotkey_state(&app, true);
    }
    access
}

#[tauri::command]
fn hotkey_release(app: AppHandle) {
    on_hotkey_state(&app, false);
}

#[tauri::command]
fn dismiss_setup(app: AppHandle) {
    if let Some(w) = app.get_webview_window("setup") {
        let _ = w.hide();
    }
}

#[tauri::command]
fn open_settings(app: AppHandle) {
    show_window(&app, "settings");
}

#[tauri::command]
fn open_about(app: AppHandle) {
    show_window(&app, "about");
}

#[tauri::command]
fn open_help(app: AppHandle) {
    show_window(&app, "help");
}

fn show_window(app: &AppHandle, label: &str) {
    if let Some(w) = app.get_webview_window(label) {
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    // Window not declared in tauri.conf.json (e.g. "about"/"help"): create it
    // on demand. The frontend reads `window.location.hash` to pick which view
    // to render (see src/App.tsx).
    let (title, width, height, resizable) = match label {
        "about" => ("About OpenWhisper", 480.0, 420.0, true),
        "help" => ("OpenWhisper Help", 640.0, 640.0, true),
        "settings" => ("OpenWhisper Settings", 560.0, 720.0, true),
        "setup" => ("OpenWhisper", 440.0, 620.0, false),
        _ => ("OpenWhisper", 560.0, 480.0, true),
    };
    let url = WebviewUrl::App(format!("index.html#{label}").into());
    match WebviewWindowBuilder::new(app, label, url)
        .title(title)
        .inner_size(width, height)
        .resizable(resizable)
        .center()
        .build()
    {
        Ok(w) => {
            let _ = w.show();
            let _ = w.set_focus();
        }
        Err(e) => {
            log::error!("failed to create '{label}' window: {e}");
        }
    }
}

/// Version metadata returned to Settings / About.
#[derive(Clone, Serialize)]
struct VersionInfo {
    current: String,
    latest: Option<String>,
    update_available: bool,
    /// True after the native updater has downloaded and staged the new app.
    ready: bool,
}

fn current_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

fn version_info(latest: Option<String>, update_available: bool, ready: bool) -> VersionInfo {
    VersionInfo {
        current: current_version(),
        latest,
        update_available,
        ready,
    }
}

#[tauri::command]
fn app_version(state: State<AppState>) -> VersionInfo {
    if let Some(latest) = state.pending_update.lock().clone() {
        return version_info(Some(latest), true, true);
    }
    version_info(None, false, false)
}

#[tauri::command]
fn pending_update(state: State<AppState>) -> Option<String> {
    state.pending_update.lock().clone()
}

#[tauri::command]
fn relaunch_app(app: AppHandle) {
    tauri::process::restart(&app.env());
}

#[tauri::command]
async fn check_for_updates(app: AppHandle) -> Result<VersionInfo, String> {
    run_updater(&app).await
}

const UPDATE_CHECK_DELAY: Duration = Duration::from_secs(30);
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

fn spawn_updater(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(UPDATE_CHECK_DELAY).await;
        loop {
            if app.state::<AppState>().pending_update.lock().is_some() {
                break;
            }
            // Don't contend with an in-progress dictation for CPU / network.
            if app.state::<AppState>().recorder.is_recording() {
                tokio::time::sleep(Duration::from_secs(60)).await;
                continue;
            }
            if let Err(e) = run_updater(&app).await {
                log::warn!("update check failed: {e}");
            }
            if app.state::<AppState>().pending_update.lock().is_some() {
                break;
            }
            tokio::time::sleep(UPDATE_CHECK_INTERVAL).await;
        }
    });
}

async fn run_updater(app: &AppHandle) -> Result<VersionInfo, String> {
    if let Some(latest) = app.state::<AppState>().pending_update.lock().clone() {
        return Ok(version_info(Some(latest), true, true));
    }

    if cfg!(debug_assertions) {
        return Ok(version_info(Some(current_version()), false, false));
    }

    use tauri_plugin_updater::UpdaterExt;
    let updater = app.updater().map_err(|e| format!("updater: {e}"))?;
    let Some(update) = updater
        .check()
        .await
        .map_err(|e| format!("update check: {e}"))?
    else {
        return Ok(version_info(Some(current_version()), false, false));
    };

    let latest = update.version.clone();
    log::info!("update v{latest} available, downloading");
    let _ = app.emit("update-available", &latest);
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| format!("update install: {e}"))?;
    mark_update_ready(app, &latest);
    Ok(version_info(Some(latest), true, true))
}

fn mark_update_ready(app: &AppHandle, version: &str) {
    let state = app.state::<AppState>();
    *state.pending_update.lock() = Some(version.to_string());
    if let (Some(item), Some(menu)) = (
        state.restart_item.lock().as_ref(),
        state.tray_menu.lock().as_ref(),
    ) {
        let _ = item.set_enabled(true);
        let _ = item.set_text(format!("Restart to install v{version}"));
        let _ = menu.insert(item, 2);
    }
    let _ = app.emit("update-ready", version);
}

// ---------------------------------------------------------------------------
// Hotkey parsing & registration
// ---------------------------------------------------------------------------

fn parse_hotkey(s: &str) -> Result<Shortcut> {
    let mut mods = Modifiers::empty();
    let mut key: Option<Code> = None;
    for raw in s.split('+') {
        let part = raw.trim();
        match part.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "meta" | "super" | "win" => mods |= Modifiers::SUPER,
            "ctrl" | "control" => mods |= Modifiers::CONTROL,
            "alt" | "option" | "opt" => mods |= Modifiers::ALT,
            "shift" => mods |= Modifiers::SHIFT,
            "cmdorctrl" | "commandorcontrol" | "commandorctrl" | "cmdorcontrol" => {
                #[cfg(target_os = "macos")]
                {
                    mods |= Modifiers::SUPER;
                }
                #[cfg(not(target_os = "macos"))]
                {
                    mods |= Modifiers::CONTROL;
                }
            }
            other if !other.is_empty() => {
                let code_name = match other {
                    "space" => "Space".to_string(),
                    "enter" | "return" => "Enter".to_string(),
                    "tab" => "Tab".to_string(),
                    "esc" | "escape" => "Escape".to_string(),
                    "fn" | "function" => "Fn".to_string(),
                    s if s.len() == 1 && s.chars().next().unwrap().is_ascii_alphabetic() => {
                        format!("Key{}", s.to_ascii_uppercase())
                    }
                    s if s.len() == 1 && s.chars().next().unwrap().is_ascii_digit() => {
                        format!("Digit{}", s)
                    }
                    other => other.to_string(),
                };
                key = Some(Code::from_str(&code_name).map_err(|_| anyhow!("unknown key: {part}"))?);
            }
            _ => {}
        }
    }
    let code = key.ok_or_else(|| anyhow!("no key in hotkey: {s}"))?;
    Ok(Shortcut::new(Some(mods), code))
}

fn register_hotkey(app: &AppHandle, hotkey_str: &str) -> Result<()> {
    fn_hotkey::stop();
    let gs = app.global_shortcut();
    let state = app.state::<AppState>();
    if let Some(prev) = state.current_hotkey.lock().take() {
        let _ = gs.unregister(prev);
    }

    let result = if permissions::hotkey_needs_listen_event(hotkey_str) {
        let app_cb = app.clone();
        fn_hotkey::start(Arc::new(move |pressed| {
            on_hotkey_state(&app_cb, pressed);
        }))
    } else {
        (|| -> Result<()> {
            let new_shortcut = parse_hotkey(hotkey_str)?;
            // Don't steal the polish shortcut for dictation (save_config
            // rejects this, but a stale config file could still contain it).
            if let Some(polish) = state.current_polish_hotkey.lock().clone() {
                if polish == new_shortcut {
                    anyhow::bail!("hotkey collides with the polish shortcut");
                }
            }
            gs.register(new_shortcut)?;
            *state.current_hotkey.lock() = Some(new_shortcut);
            Ok(())
        })()
    };

    // Mirror the outcome into engine-status so the Settings UI can surface
    // hotkey conflicts (e.g. another app already owns Cmd+Shift+Space) instead
    // of silently swallowing the error in the log.
    let state = app.state::<AppState>();
    {
        let mut s = state.engine_status.lock();
        s.hotkey = hotkey_str.to_string();
        match &result {
            Ok(_) => {
                s.hotkey_registered = true;
                s.hotkey_error = None;
            }
            Err(e) => {
                s.hotkey_registered = false;
                s.hotkey_error = Some(e.to_string());
            }
        }
    }
    emit_engine_status(app);

    result
}

/// Register the TextSnap-style polish shortcut (Cmd+Shift+K by default).
/// Unlike dictation this is always a press-to-run combo — it never uses the
/// Fn listen-event path.
fn register_polish_hotkey(app: &AppHandle, hotkey_str: &str, enabled: bool) -> Result<()> {
    let gs = app.global_shortcut();
    let state = app.state::<AppState>();
    if let Some(prev) = state.current_polish_hotkey.lock().take() {
        let _ = gs.unregister(prev);
    }

    if !enabled || hotkey_str.trim().is_empty() {
        let mut s = state.engine_status.lock();
        s.polish_hotkey = hotkey_str.to_string();
        s.polish_registered = false;
        s.polish_error = None;
        emit_engine_status(app);
        return Ok(());
    }

    let result = (|| -> Result<()> {
        let new_shortcut = parse_hotkey(hotkey_str)?;
        if let Some(dictation) = state.current_hotkey.lock().clone() {
            if dictation == new_shortcut {
                anyhow::bail!("polish shortcut collides with the dictation key");
            }
        }
        gs.register(new_shortcut)?;
        *state.current_polish_hotkey.lock() = Some(new_shortcut);
        Ok(())
    })();

    {
        let mut s = state.engine_status.lock();
        s.polish_hotkey = hotkey_str.to_string();
        match &result {
            Ok(_) => {
                s.polish_registered = true;
                s.polish_error = None;
            }
            Err(e) => {
                s.polish_registered = false;
                s.polish_error = Some(e.to_string());
            }
        }
    }
    emit_engine_status(app);

    result
}

// ---------------------------------------------------------------------------
// Pipeline worker
// ---------------------------------------------------------------------------

fn spawn_pipeline(app: AppHandle) -> Sender<Job> {
    // Bounded at 2: one recording that may already be queued while the
    // pipeline processes another, plus room for a ReloadModels request.
    // Prevents unbounded Vec<f32> accumulation under rapid hotkey spam.
    let (tx, rx) = bounded::<Job>(2);
    let app_handle = app.clone();
    std::thread::spawn(move || {
        // Models load lazily on first use (see `ensure_models_loaded`), so
        // nothing is loaded here — a fresh app launch costs ~0 model RAM
        // until the user dictates.
        while let Ok(job) = rx.recv() {
            match job {
                Job::ReloadModels => load_models(&app_handle),
                Job::UnloadModels => unload_models(&app_handle),
                Job::Process(samples) => {
                    if let Err(e) = run_pipeline(&app_handle, samples) {
                        emit_status(
                            &app_handle,
                            Status::Error {
                                message: e.to_string(),
                            },
                        );
                        std::thread::sleep(Duration::from_millis(1500));
                        emit_status(&app_handle, Status::Idle);
                    }
                }
            }
        }
    });
    tx
}

fn load_models(app: &AppHandle) {
    let state = app.state::<AppState>();
    let cfg = state.config.lock().clone();
    let inference_threads = config::resolve_inference_threads(cfg.inference_threads);

    let mut whisper_loaded = false;
    let mut whisper_error: Option<String> = None;
    if cfg.whisper_model_path.is_empty() {
        whisper_error = Some("No Whisper model configured. Open Settings → Models.".into());
        emit_log(app, "No Whisper model configured.");
        *state.whisper.lock() = None;
    } else {
        match WhisperEngine::load(
            std::path::Path::new(&cfg.whisper_model_path),
            &cfg.language,
            inference_threads,
        ) {
            Ok(w) => {
                *state.whisper.lock() = Some(Arc::new(w));
                whisper_loaded = true;
                emit_log(
                    app,
                    &format!("Whisper model loaded ({inference_threads} threads)."),
                );
            }
            Err(e) => {
                let msg = format!("{e}");
                emit_log(app, &format!("Failed to load Whisper: {msg}"));
                *state.whisper.lock() = None;
                whisper_error = Some(msg);
            }
        }
    }

    let mut llm_loaded = false;
    let mut llm_error: Option<String> = None;
    if !cfg.use_llm_refinement {
        // Refinement is intentionally disabled — not an error.
        *state.llm.lock() = None;
    } else if cfg.llm_model_path.is_empty() {
        llm_error = Some("No local AI model configured. Open Settings → Models.".into());
        *state.llm.lock() = None;
    } else {
        match LlmEngine::load(std::path::Path::new(&cfg.llm_model_path), inference_threads) {
            Ok(l) => {
                *state.llm.lock() = Some(Arc::new(l));
                llm_loaded = true;
                emit_log(
                    app,
                    &format!("LLM model loaded ({inference_threads} threads)."),
                );
            }
            Err(e) => {
                let msg = format!("{e}");
                emit_log(app, &format!("Failed to load LLM: {msg}"));
                *state.llm.lock() = None;
                llm_error = Some(msg);
            }
        }
    }

    {
        let mut s = state.engine_status.lock();
        s.whisper_loaded = whisper_loaded;
        s.whisper_error = whisper_error;
        s.llm_loaded = llm_loaded;
        s.llm_error = llm_error;
    }
    *state.last_activity.lock() = Some(Instant::now());
    emit_engine_status(app);
}

/// Load any engines that are missing before running the pipeline. Called on
/// the worker thread right before a recording is processed — with lazy
/// loading this is where the (couple-of-seconds) first-use load latency
/// lands. Also refreshes `last_activity` so the idle-unload monitor counts
/// from the most recent use.
fn ensure_models_loaded(app: &AppHandle) {
    let state = app.state::<AppState>();
    let use_llm = state.config.lock().use_llm_refinement;
    let needs_load = {
        let s = state.engine_status.lock();
        !s.whisper_loaded || (use_llm && !s.llm_loaded)
    };
    if needs_load {
        load_models(app);
    } else {
        *state.last_activity.lock() = Some(Instant::now());
    }
}

/// Drop both engines to reclaim ~1 GB of RAM. Runs on the pipeline worker
/// thread (via `Job::UnloadModels`) so it can never race a `Process` job —
/// the queue serializes them. Skips silently when nothing is loaded or a
/// recording is in flight.
fn unload_models(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.recorder.is_recording() {
        return;
    }
    let any_loaded = {
        let s = state.engine_status.lock();
        s.whisper_loaded || s.llm_loaded
    };
    if !any_loaded {
        return;
    }
    *state.whisper.lock() = None;
    *state.llm.lock() = None;
    {
        let mut s = state.engine_status.lock();
        s.whisper_loaded = false;
        s.whisper_error = None;
        s.llm_loaded = false;
        s.llm_error = None;
    }
    emit_log(app, "Models unloaded (idle). They reload on the next dictation.");
    emit_engine_status(app);
}

/// Background monitor: every 30 s, if the models have been idle longer than
/// `config.idle_unload_secs`, ask the pipeline thread to unload them. All
/// state changes happen on the worker thread via the job queue.
fn spawn_idle_unloader(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(30));
        let state = app.state::<AppState>();
        let timeout_secs = state.config.lock().idle_unload_secs;
        if timeout_secs == 0 || state.recorder.is_recording() {
            continue;
        }
        let idle = match *state.last_activity.lock() {
            Some(t) => t.elapsed(),
            None => continue,
        };
        if idle >= Duration::from_secs(timeout_secs as u64) {
            if let Some(tx) = state.job_tx.lock().clone() {
                // Err just means the queue is busy (a recording is being
                // processed); we'll retry on the next tick.
                let _ = tx.try_send(Job::UnloadModels);
            }
        }
    });
}

/// Returns true when the transcription is empty or matches one of the well-known
/// Whisper "silence" hallucinations (e.g. `[BLANK_AUDIO]`, `(silence)`). We use
/// this to skip the refinement+injection steps so the LLM doesn't get prompted
/// with empty input (which causes responses like "Please provide the raw
/// speech-to-text transcription...").
fn is_blank_transcription(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() {
        return true;
    }
    // Strip surrounding bracket/paren wrappers and lowercase for matching.
    let inner = t
        .trim_start_matches(['[', '(', '{', '<'])
        .trim_end_matches([']', ')', '}', '>'])
        .trim()
        .to_ascii_lowercase();
    matches!(
        inner.as_str(),
        "" | "blank_audio"
            | "blank audio"
            | "silence"
            | "silent"
            | "no speech"
            | "no_speech"
            | "inaudible"
            | "music"
            | "background noise"
    )
}

fn run_pipeline(app: &AppHandle, samples: Vec<f32>) -> Result<()> {
    let state = app.state::<AppState>();
    // Lazy load: if models were unloaded (startup or idle), this is where the
    // reload latency lands.
    ensure_models_loaded(app);
    let whisper = state
        .whisper
        .lock()
        .clone()
        .ok_or_else(|| anyhow!("Whisper model not loaded. Open Settings to configure."))?;

    emit_log(
        app,
        &format!(
            "Captured {} samples ({:.2}s @ 16kHz)",
            samples.len(),
            samples.len() as f32 / 16_000.0
        ),
    );

    emit_status(app, Status::Transcribing);
    let raw = whisper.transcribe(&samples)?;
    if raw.is_empty() {
        emit_log(
            app,
            "Whisper returned no text (silence-classified or empty).",
        );
        emit_setup_transcript(app, "");
        emit_status(app, Status::Idle);
        return Ok(());
    }
    if is_blank_transcription(&raw) {
        emit_log(
            app,
            &format!("Whisper produced blank marker '{raw}'; skipping."),
        );
        emit_setup_transcript(app, "");
        emit_status(app, Status::Idle);
        return Ok(());
    }
    emit_log(app, &format!("Transcribed: {raw}"));

    let cfg = state.config.lock().clone();

    // Decide whether we'll be running the LLM refinement step at all.
    let llm = if cfg.use_llm_refinement {
        state.llm.lock().clone()
    } else {
        None
    };

    // Read the text around the caret BEFORE anything is pasted (the fast path
    // pastes the raw transcript first, which would pollute the context).
    let text_context = if llm.is_some() && cfg.use_context && !setup_visible(app) {
        injector::focused_text_context()
    } else {
        None
    };
    if let Some(c) = &text_context {
        emit_log(
            app,
            &format!("Context: {} chars before, {} after", c.before.chars().count(), c.after.chars().count()),
        );
    }
    let ctx_pair = text_context
        .as_ref()
        .map(|c| (c.before.as_str(), c.after.as_str()));

    // Fast path: if refinement is enabled AND fast_paste is on AND we have an
    // LLM loaded, paste the raw transcript immediately so the user sees text
    // appear with no perceptible delay, then run the LLM in this thread and
    // replace the raw text once the refined version is ready (provided it
    // arrived quickly enough that the user hasn't started typing again).
    if let Some(llm) = llm.clone().filter(|_| cfg.fast_paste && !setup_visible(app)) {
        let raw_for_paste = raw.clone();

        // Capture the user's clipboard BEFORE we touch it (only when restore
        // is enabled). We're about to perform two paste operations (raw,
        // then maybe refined) and we want exactly one restore at the very
        // end.
        let original_clipboard = if cfg.restore_clipboard {
            injector::snapshot_clipboard()
        } else {
            None
        };

        emit_status(app, Status::Injecting);
        emit_log(app, &format!("Fast-pasting raw: {raw_for_paste}"));
        if !accessibility_ready(app) {
            if let Err(e) = injector::copy_to_clipboard(&raw_for_paste) {
                emit_log(app, &format!("Failed to copy transcript to clipboard: {e}"));
            }
            return Ok(());
        }
        let prev_units = match injector::paste_sync(&raw_for_paste) {
            Ok(n) => {
                emit_log(app, &format!("Raw paste OK ({n} units)"));
                n
            }
            Err(e) => {
                emit_log(app, &format!("Raw paste failed: {e}"));
                return Err(e);
            }
        };

        emit_status(app, Status::Refining);
        let refine_start = std::time::Instant::now();
        let refined_result = llm.refine_with_context(&cfg.refine_prompt, &raw, ctx_pair);
        let elapsed = refine_start.elapsed();

        // If refinement took too long, the user has likely moved on (started
        // typing, switched apps, or just stopped paying attention) and
        // back-spacing through their input would be hostile. Bail out and
        // leave the raw transcript in place.
        const MAX_REPLACE_DELAY: Duration = Duration::from_millis(2000);

        match refined_result {
            Ok(refined) if !refined.trim().is_empty() && refined != raw => {
                if elapsed > MAX_REPLACE_DELAY {
                    emit_log(
                        app,
                        &format!(
                            "Refinement took {}ms (>{}ms); keeping raw to avoid clobbering user input.",
                            elapsed.as_millis(),
                            MAX_REPLACE_DELAY.as_millis()
                        ),
                    );
                } else {
                    emit_log(app, &format!("Replacing with refined: {refined}"));
                    injector::replace_text(prev_units, refined)?;
                }
            }
            Ok(_) => { /* refined is empty or identical — nothing to do. */ }
            Err(e) => emit_log(app, &format!("Refine failed (keeping raw): {e}")),
        }

        // Single restore at the very end, after both pastes have had a chance
        // to land. `restore_clipboard_async` already waits 250 ms.
        if let Some(prev) = original_clipboard {
            injector::restore_clipboard_async(prev);
        }

        std::thread::sleep(Duration::from_millis(150));
        emit_status(app, Status::Idle);
        return Ok(());
    }

    // Slow path: classic refine-then-paste.
    let final_text = if let Some(llm) = llm {
        emit_status(app, Status::Refining);
        match llm.refine_with_context(&cfg.refine_prompt, &raw, ctx_pair) {
            Ok(refined) if !refined.trim().is_empty() => refined,
            Ok(_) => raw,
            Err(e) => {
                emit_log(app, &format!("Refine failed, using raw: {e}"));
                raw
            }
        }
    } else {
        raw
    };

    if final_text.trim().is_empty() {
        emit_log(app, "Empty final text; skipping injection.");
        emit_setup_transcript(app, "");
        emit_status(app, Status::Idle);
        return Ok(());
    }

    emit_setup_transcript(app, &final_text);
    if setup_visible(app) {
        emit_status(app, Status::Idle);
        return Ok(());
    }

    emit_status(app, Status::Injecting);
    emit_log(app, &format!("Pasting: {final_text}"));
    if !accessibility_ready(app) {
        if let Err(e) = injector::copy_to_clipboard(&final_text) {
            emit_log(app, &format!("Failed to copy transcript to clipboard: {e}"));
        }
        return Ok(());
    }
    injector::type_text(final_text, cfg.restore_clipboard)?;

    std::thread::sleep(Duration::from_millis(150));
    emit_status(app, Status::Idle);
    Ok(())
}

// ---------------------------------------------------------------------------
// Hotkey -> recording state machine
// ---------------------------------------------------------------------------

fn on_hotkey(app: &AppHandle, shortcut: &Shortcut, event: ShortcutEvent) {
    // The global-shortcut plugin funnels every combo through this one handler,
    // so compare against the registered polish shortcut first. Polish is
    // press-to-run; dictation is hold-to-talk (press/release).
    let is_polish = app
        .state::<AppState>()
        .current_polish_hotkey
        .lock()
        .clone()
        .is_some_and(|p| &p == shortcut);
    if is_polish {
        if event.state() == ShortcutState::Pressed {
            trigger_polish(app);
        }
        return;
    }
    on_hotkey_state(app, event.state() == ShortcutState::Pressed);
}

fn on_hotkey_state(app: &AppHandle, pressed: bool) {
    let state = app.state::<AppState>();
    if pressed {
        if state.recorder.is_recording() {
            return;
        }
        let max_recording_seconds = state.config.lock().max_recording_seconds;
        if let Err(e) = state.recorder.start(max_recording_seconds) {
            recording_start_failed(app, e.to_string());
            return;
        }
        start_level_monitor(app.clone(), state.recorder.clone());
        return;
    }
    if !state.recorder.is_recording() {
        return;
    }
    match state.recorder.stop() {
        Ok(samples) => {
            if let Some(tx) = state.job_tx.lock().clone() {
                if tx.try_send(Job::Process(samples)).is_err() {
                    log::warn!("pipeline busy; hotkey-triggered recording dropped");
                    emit_status(
                        app,
                        Status::Error {
                            message: "Pipeline busy; recording dropped.".into(),
                        },
                    );
                }
            }
        }
        Err(e) => {
            emit_status(
                app,
                Status::Error {
                    message: e.to_string(),
                },
            );
        }
    }
}

// ---------------------------------------------------------------------------
// TextSnap-style polish flow (local LLM)
// ---------------------------------------------------------------------------

/// Entry point for the polish global shortcut and the tray menu item.
/// Spawns a background thread: copy selection → local-LLM rewrite → paste
/// back in place. A slow rewrite never blocks the dictation pipeline because
/// this doesn't go through the `Job::Process` queue.
fn trigger_polish(app: &AppHandle) {
    let cfg = app.state::<AppState>().config.lock().clone();
    if !cfg.polish_enabled {
        return;
    }
    if app.state::<AppState>().recorder.is_recording() {
        emit_status(
            app,
            Status::Error {
                message: "Finish dictating before polishing text.".into(),
            },
        );
        return;
    }
    let handle = app.clone();
    std::thread::spawn(move || {
        // When the setup window itself is focused, the onboarding trial card
        // owns the shortcut (it calls `polish_text` directly on the selected
        // sample). Skipping here avoids running the same rewrite twice.
        if handle
            .get_webview_window("setup")
            .and_then(|w| w.is_focused().ok())
            .unwrap_or(false)
        {
            return;
        }
        if let Err(e) = run_polish_selection(&handle) {
            let msg = e.to_string();
            // "No text selected" is a normal no-op (user hit the shortcut
            // without a selection) — log quietly and return to idle instead
            // of flashing a loud error.
            if msg.contains("No text selected") || msg.contains("no text selected") {
                emit_log(&handle, "Polish: no text selected; skipping.");
                emit_status(&handle, Status::Idle);
            } else {
                emit_log(&handle, &format!("Polish failed: {msg}"));
                emit_status(&handle, Status::Error { message: msg });
                std::thread::sleep(Duration::from_millis(1500));
                emit_status(&handle, Status::Idle);
            }
        }
    });
}

fn run_polish_selection(app: &AppHandle) -> Result<()> {
    let cfg = app.state::<AppState>().config.lock().clone();
    let (system, template, prompt_name) = cfg
        .active_polish_prompt()
        .map(|p| (p.system.clone(), p.template.clone(), p.name.clone()))
        .ok_or_else(|| anyhow!("No polish prompt configured"))?;

    // Snapshot the clipboard so we can tell a real selection apart from a
    // failed copy (clipboard unchanged) and restore it before the LLM runs.
    let original = injector::snapshot_clipboard();

    // Ask the focused app to copy its selection (TextSnap does this via
    // `System Events → keystroke "c" using command down`; we synthesize the
    // same shortcut via enigo so it works without osascript).
    std::thread::sleep(Duration::from_millis(150));
    injector::send_copy()?;
    std::thread::sleep(Duration::from_millis(250));

    let selected = injector::read_clipboard_text().unwrap_or_default();
    let selected_trimmed = selected.trim().to_string();
    let original_trimmed = original.as_deref().unwrap_or("").trim().to_string();

    // Put the user's clipboard back right away (mirrors TextSnap) so the
    // seconds-long LLM run doesn't leave the selection sitting on it.
    if let Some(prev) = original.clone() {
        let _ = injector::write_clipboard_text(&prev);
    }

    if selected_trimmed.is_empty() || selected_trimmed == original_trimmed {
        anyhow::bail!("No text selected — highlight text, then press {}", cfg.polish_hotkey);
    }
    // Guard against pasting a novel back: selections are capped at what fits
    // comfortably in the 2048-token refinement window alongside the prompt.
    if selected_trimmed.len() > 4000 {
        anyhow::bail!("Selection is too long to polish (max ~4000 characters).");
    }

    emit_log(
        app,
        &format!("Polishing {} chars with '{prompt_name}'", selected_trimmed.len()),
    );
    emit_status(app, Status::Polishing);

    ensure_models_loaded(app);
    let llm = app
        .state::<AppState>()
        .llm
        .lock()
        .clone()
        .ok_or_else(|| anyhow!("Local AI model not loaded. Open Settings to configure."))?;
    let polished = llm.polish(&system, &template, &selected_trimmed)?;
    if polished.trim().is_empty() || polished.trim() == selected_trimmed {
        emit_log(app, "Polish returned empty/identical text; leaving selection.");
        emit_status(app, Status::Idle);
        return Ok(());
    }

    if setup_visible(app) {
        let _ = app.emit("polish-result", polished.clone());
        emit_status(app, Status::Idle);
        return Ok(());
    }

    emit_status(app, Status::Injecting);
    emit_log(app, &format!("Pasting polished text: {polished}"));
    if !accessibility_ready(app) {
        injector::copy_to_clipboard(&polished)?;
        return Ok(());
    }
    // Manual restore: paste_sync leaves the polished text on the clipboard;
    // restore the pre-copy contents afterwards when the user asked for it.
    // (type_text's automatic restore would snapshot the *selection* instead
    // of the original, so we can't use it here.)
    let units = injector::paste_sync(&polished)?;
    emit_log(app, &format!("Polish paste OK ({units} units)"));
    if cfg.restore_clipboard {
        if let Some(prev) = original {
            injector::restore_clipboard_async(prev);
        }
    }

    std::thread::sleep(Duration::from_millis(150));
    emit_status(app, Status::Idle);
    Ok(())
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Pre-flight guard for text injection. When macOS Accessibility is off,
/// synthetic keystrokes are *silently dropped* by the OS — the user sees no
/// text and no error anywhere. Instead of letting that happen, surface a loud
/// error status and leave the transcript on the clipboard so the user can
/// still paste it manually. Returns `true` when injection may proceed.
fn accessibility_ready(app: &AppHandle) -> bool {
    if permissions::accessibility_trusted() {
        return true;
    }
    let message = "Accessibility is off, so OpenWhisper can't paste. Enable it in \
                   System Settings → Privacy & Security → Accessibility \
                   (your transcript is on the clipboard).";
    emit_log(app, &format!("Injection blocked: {message}"));
    emit_status(app, Status::Error { message: message.to_string() });
    // Return to the guided setup screen, whose trial flow re-prompts for the
    // missing permission and opens the right System Settings pane.
    show_window(app, "setup");
    false
}

fn emit_status(app: &AppHandle, status: Status) {
    update_tray(app, &status);
    let _ = app.emit("status", status);
}

fn setup_visible(app: &AppHandle) -> bool {
    app.get_webview_window("setup")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false)
}

fn emit_setup_transcript(app: &AppHandle, text: &str) {
    if setup_visible(app) {
        let _ = app.emit("dictation-result", text);
    }
}

/// Mirror the current status onto the menu-bar tray mark.
///
/// macOS swaps between the idle 🤫 emoji icon and the recording animation
/// frames (all opaque white template PNGs the OS tints to match the other
/// menu-bar icons, in light and dark mode). `set_tooltip` runs only when the
/// text actually changes (tracked in `AppState::last_tray_tooltip`), so the
/// 80 ms recording level loop is a no-op after the first tick.
fn update_tray(app: &AppHandle, status: &Status) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let tooltip: &'static str = match status {
        Status::Idle => "OpenWhisper — click to dictate",
        Status::Recording { .. } => "Recording… click to stop",
        Status::Transcribing => "Transcribing",
        Status::Refining => "Refining",
        Status::Polishing => "Polishing selection",
        Status::Injecting => "Pasting",
        Status::Error { .. } => "Error — see logs",
    };
    #[cfg(target_os = "macos")]
    {
        let frame = if matches!(status, Status::Recording { .. }) {
            Some(TRAY_FRAME.fetch_add(1, Ordering::Relaxed) % TRAY_REC_FRAMES)
        } else {
            None
        };
        let _ = tray.set_icon(Some(tray_image(frame)));
    }
    let state = app.state::<AppState>();
    let mut last = state.last_tray_tooltip.lock();
    if *last != tooltip {
        *last = tooltip;
        let _ = tray.set_tooltip(Some(tooltip));
    }
}

/// Decode an embedded tray PNG. `frame` selects a recording animation frame;
/// `None` selects the idle 🤫 emoji. Icons are opaque white so macOS can
/// treat them as template images.
#[cfg(target_os = "macos")]
fn tray_image(frame: Option<usize>) -> tauri::image::Image<'static> {
    const IDLE: &[u8] = include_bytes!("../icons/tray-emoji.png");
    const REC: [&[u8]; TRAY_REC_FRAMES] = [
        include_bytes!("../icons/tray-mic-rec-00.png"),
        include_bytes!("../icons/tray-mic-rec-01.png"),
        include_bytes!("../icons/tray-mic-rec-02.png"),
        include_bytes!("../icons/tray-mic-rec-03.png"),
        include_bytes!("../icons/tray-mic-rec-04.png"),
        include_bytes!("../icons/tray-mic-rec-05.png"),
        include_bytes!("../icons/tray-mic-rec-06.png"),
        include_bytes!("../icons/tray-mic-rec-07.png"),
    ];
    let bytes = match frame {
        Some(i) => REC[i % TRAY_REC_FRAMES],
        None => IDLE,
    };
    tauri::image::Image::from_bytes(bytes).expect("embedded tray PNG is valid")
}

/// Spawn a short-lived thread that emits `Status::Recording` level updates at
/// 80 ms intervals until the recorder stops. Shared by the hotkey handler and
/// the tray-click handler to avoid duplicating the thread-spawn logic.
fn start_level_monitor(app: AppHandle, recorder: Arc<Recorder>) {
    std::thread::spawn(move || {
        while recorder.is_recording() {
            let lvl = *recorder.level.lock();
            emit_status(&app, Status::Recording { level: lvl });
            std::thread::sleep(Duration::from_millis(80));
        }
    });
}

/// Toggle dictation from the tray icon: click once to start, click again to
/// stop and run the pipeline. The transcript is placed on the clipboard and
/// pasted into the focused text field if there is one (see `injector.rs`).
fn toggle_dictation(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.recorder.is_recording() {
        match state.recorder.stop() {
            Ok(samples) => {
                if let Some(tx) = state.job_tx.lock().clone() {
                    if tx.try_send(Job::Process(samples)).is_err() {
                        log::warn!("pipeline busy; tray-triggered recording dropped");
                        emit_status(
                            app,
                            Status::Error {
                                message: "Pipeline busy; recording dropped.".into(),
                            },
                        );
                    }
                }
            }
            Err(e) => emit_status(
                app,
                Status::Error {
                    message: e.to_string(),
                },
            ),
        }
        return;
    }
    let max_recording_seconds = state.config.lock().max_recording_seconds;
    if let Err(e) = state.recorder.start(max_recording_seconds) {
        recording_start_failed(app, e.to_string());
        return;
    }
    start_level_monitor(app.clone(), state.recorder.clone());
}

/// A recording could not start — most often a revoked Microphone permission
/// (macOS resets TCC grants on OS updates) or no input device. Surface a loud
/// error with guidance and return the user to the setup screen, which can
/// walk them through re-granting access.
fn recording_start_failed(app: &AppHandle, error: String) {
    let message = format!(
        "Couldn't access the microphone ({error}). Check System Settings → \
         Privacy & Security → Microphone and make sure OpenWhisper is allowed. \
         If you just granted access, quit OpenWhisper (menu-bar 🤫 → Quit) and reopen it."
    );
    emit_log(app, &format!("Recording start failed: {message}"));
    emit_status(app, Status::Error { message });
    show_window(app, "setup");
}

fn emit_log(app: &AppHandle, msg: &str) {
    log::info!("{msg}");
    let _ = app.emit("log", msg.to_string());
}

#[tauri::command]
fn open_permission_pane(app: AppHandle, pane: String) {
    match pane.as_str() {
        "microphone" => permissions::open_microphone_settings(),
        "input-monitoring" => permissions::open_input_monitoring_settings(),
        _ => permissions::open_accessibility_settings(),
    }
    let _ = app;
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = env_logger::try_init();

    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    on_hotkey(app, shortcut, event);
                })
                .build(),
        )
        .manage(AppState::new())
        .setup(|app| {
            let handle = app.handle().clone();

            // Hide from Cmd+Tab / Dock unless the user opted in. Do this
            // first so the icon doesn't flash in the switcher at launch.
            let show_in_app_switcher = handle
                .state::<AppState>()
                .config
                .lock()
                .show_in_app_switcher;
            apply_app_switcher_visibility(&handle, show_in_app_switcher);

            // Spawn pipeline thread and stash the sender.
            let tx = spawn_pipeline(handle.clone());
            *handle.state::<AppState>().job_tx.lock() = Some(tx);

            // Idle monitor: unloads models after the configured idle timeout.
            spawn_idle_unloader(handle.clone());

            // Register the configured hotkey.
            let hk = handle.state::<AppState>().config.lock().hotkey.clone();
            if let Err(e) = register_hotkey(&handle, &hk) {
                log::error!("failed to register hotkey '{hk}': {e}");
            }

            // Register the TextSnap-style polish shortcut alongside dictation.
            let (polish_hk, polish_on) = {
                let cfg = handle.state::<AppState>().config.lock().clone();
                (cfg.polish_hotkey.clone(), cfg.polish_enabled)
            };
            if let Err(e) = register_polish_hotkey(&handle, &polish_hk, polish_on) {
                log::error!("failed to register polish hotkey '{polish_hk}': {e}");
            }

            // System tray: left-click toggles dictation, right-click shows menu.
            use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
            use tauri::tray::TrayIconBuilder;
            let dictate_item =
                MenuItem::with_id(app, "dictate", "Start / Stop Dictation", true, None::<&str>)?;
            let polish_item =
                MenuItem::with_id(app, "polish", "Polish Selected Text", true, None::<&str>)?;
            let open_item = MenuItem::with_id(app, "open", "Open Settings…", true, None::<&str>)?;
            let restart_item =
                MenuItem::with_id(app, "restart-update", "Restart to Update", false, None::<&str>)?;
            let help_item = MenuItem::with_id(app, "help", "Help", true, None::<&str>)?;
            let about_item =
                MenuItem::with_id(app, "about", "About OpenWhisper", true, None::<&str>)?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(
                app,
                &[
                    &dictate_item,
                    &polish_item,
                    &open_item,
                    &sep1,
                    &about_item,
                    &help_item,
                    &sep2,
                    &quit_item,
                ],
            )?;
            *handle.state::<AppState>().restart_item.lock() = Some(restart_item);
            *handle.state::<AppState>().tray_menu.lock() = Some(menu.clone());
            #[allow(unused_mut)]
            let mut tray_builder = TrayIconBuilder::with_id(TRAY_ID);
            // macOS shows the white template 🤫 emoji; the OS tints it to
            // match the other menu-bar icons in light and dark mode. It
            // swaps to the waveform animation only while recording (see
            // `update_tray`). Other platforms fall back to the default app
            // icon.
            #[cfg(target_os = "macos")]
            {
                tray_builder = tray_builder
                    .icon(tray_image(None))
                    .icon_as_template(true);
            }
            #[cfg(not(target_os = "macos"))]
            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            let _tray = tray_builder
                .menu(&menu)
                // Show the menu on any click of the tray icon. Dictation is
                // still toggleable via the global hotkey or the "Start / Stop
                // Dictation" menu item.
                .show_menu_on_left_click(true)
                .on_menu_event(move |app, event| match event.id().as_ref() {
                    "dictate" => toggle_dictation(app),
                    "polish" => trigger_polish(app),
                    "open" => open_settings(app.clone()),
                    "restart-update" => {
                        if app.state::<AppState>().pending_update.lock().is_some() {
                            tauri::process::restart(&app.env());
                        }
                    }
                    "about" => open_about(app.clone()),
                    "help" => open_help(app.clone()),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;

            emit_status(&handle, Status::Idle);

            // A permission that was granted once can silently disappear —
            // macOS updates are known to reset TCC grants. If so, bring the
            // guided setup screen back instead of failing at dictation time.
            let hotkey = handle.state::<AppState>().config.lock().hotkey.clone();
            let needs_access = !permissions::accessibility_trusted()
                || (permissions::hotkey_needs_listen_event(&hotkey)
                    && !permissions::input_monitoring_trusted());
            if needs_access {
                emit_log(
                    &handle,
                    "Permissions missing at launch; reopening guided setup.",
                );
                show_window(&handle, "setup");
            }

            if needs_onboarding(&handle.state::<AppState>().config.lock())
                || std::env::var_os("OPENWHISPER_FORCE_SETUP").is_some()
            {
                show_window(&handle, "setup");
            }

            if !cfg!(debug_assertions) {
                spawn_updater(handle.clone());
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if matches!(window.label(), "settings" | "about" | "help" | "setup") {
                    let _ = window.hide();
                    api.prevent_close();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_config,
            save_config,
            reload_models,
            pick_file,
            open_settings,
            open_about,
            open_help,
            app_version,
            check_for_updates,
            pending_update,
            relaunch_app,
            test_dictate,
            list_models,
            list_whisper_models,
            select_whisper_model,
            download_whisper_model,
            delete_whisper_model,
            check_mic,
            default_prompt,
            default_polish_prompts,
            polish_text,
            polish_selection,
            download_model,
            get_engine_status,
            start_setup,
            dismiss_setup,
            hotkey_press,
            hotkey_release,
            open_permission_pane
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- parse_hotkey ----

    #[test]
    fn parses_simple_hotkey() {
        let hk = parse_hotkey("Fn").expect("valid combo");
        // We can't easily inspect the internal modifiers/code without depending
        // on tauri-plugin-global-shortcut's private API, but the round trip
        // through parse should at least succeed.
        let _ = hk;
    }

    #[test]
    fn accepts_alternate_modifier_names() {
        assert!(parse_hotkey("Control+Alt+A").is_ok());
        assert!(parse_hotkey("ctrl+option+a").is_ok());
        assert!(parse_hotkey("CmdOrCtrl+Shift+Space").is_ok());
        assert!(parse_hotkey("function").is_ok());
    }

    #[test]
    fn rejects_hotkey_with_no_key() {
        assert!(parse_hotkey("Cmd+Shift").is_err());
    }

    #[test]
    fn rejects_unknown_key() {
        assert!(parse_hotkey("Cmd+Shift+Frobnicate").is_err());
    }

    #[test]
    fn parses_letter_and_digit_keys() {
        assert!(parse_hotkey("Ctrl+a").is_ok());
        assert!(parse_hotkey("Ctrl+5").is_ok());
    }

    #[test]
    fn parses_polish_default_hotkey() {
        assert!(parse_hotkey("Cmd+Shift+K").is_ok());
        assert!(parse_hotkey("CommandOrControl+Shift+K").is_ok());
    }

    #[test]
    fn hotkey_access_ready_requires_both_flags() {
        assert!(HotkeyAccess {
            accessibility: true,
            input_monitoring: true,
        }
        .ready());
        assert!(!HotkeyAccess {
            accessibility: false,
            input_monitoring: true,
        }
        .ready());
        assert!(!HotkeyAccess {
            accessibility: true,
            input_monitoring: false,
        }
        .ready());
    }

    // ---- is_blank_transcription ----

    #[test]
    fn blank_transcription_detects_empty_and_whitespace() {
        assert!(is_blank_transcription(""));
        assert!(is_blank_transcription("   \n\t"));
    }

    #[test]
    fn blank_transcription_detects_whisper_silence_markers() {
        assert!(is_blank_transcription("[BLANK_AUDIO]"));
        assert!(is_blank_transcription("(silence)"));
        assert!(is_blank_transcription("{music}"));
        assert!(is_blank_transcription("  [No Speech] "));
        assert!(is_blank_transcription("<inaudible>"));
    }

    #[test]
    fn blank_transcription_passes_real_text() {
        assert!(!is_blank_transcription("hello world"));
        assert!(!is_blank_transcription("[hello]")); // bracketed real content
    }

    #[test]
    fn model_path_ready_rejects_empty_and_missing() {
        assert!(!model_path_is_ready(""));
        assert!(!model_path_is_ready(
            "/definitely/not/a/real/openwhisper/models/ggml-base.en.bin"
        ));
    }

    #[test]
    fn model_path_ready_accepts_existing_file() {
        let path = std::env::temp_dir().join("openwhisper-model-path-ready.bin");
        std::fs::write(&path, b"x").unwrap();
        assert!(model_path_is_ready(&path.to_string_lossy()));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn onboarding_needed_when_models_missing() {
        let cfg = Config::default();
        assert!(needs_onboarding(&cfg));
    }

    #[test]
    fn onboarding_needed_when_configured_whisper_path_is_stale() {
        let mut cfg = Config::default();
        cfg.whisper_model_path =
            "/definitely/not/a/real/openwhisper/models/ggml-base.en.bin".into();
        cfg.use_llm_refinement = false;
        assert!(needs_onboarding(&cfg));
    }

    #[test]
    fn onboarding_skipped_when_llm_disabled_and_whisper_present() {
        let whisper = std::env::temp_dir().join("openwhisper-onboarding-whisper.bin");
        std::fs::write(&whisper, b"x").unwrap();
        let mut cfg = Config::default();
        cfg.whisper_model_path = whisper.to_string_lossy().into_owned();
        cfg.use_llm_refinement = false;
        assert!(!needs_onboarding(&cfg));
        let _ = std::fs::remove_file(&whisper);
    }
}
