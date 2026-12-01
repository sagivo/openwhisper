import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

interface PolishPrompt {
  id: string;
  name: string;
  system: string;
  template: string;
}

interface WhisperModelInfo {
  id: string;
  name: string;
  description: string;
  badge: "recommended" | "accurate" | "fast" | "small" | "";
  multilingual: boolean;
  size: number;
  installed: boolean;
  selected: boolean;
}

const BADGE_LABEL: Record<string, string> = {
  recommended: "Recommended",
  accurate: "More accurate",
  fast: "Faster",
  small: "Smallest",
};

function formatSize(bytes: number): string {
  return bytes >= 1e9
    ? `${(bytes / 1e9).toFixed(1)} GB`
    : `${Math.round(bytes / 1e6)} MB`;
}

interface Config {
  hotkey: string;
  whisper_model_path: string;
  llm_model_path: string;
  refine_prompt: string;
  use_llm_refinement: boolean;
  language: string;
  fast_paste: boolean;
  restore_clipboard: boolean;
  max_recording_seconds: number;
  inference_threads: number;
  idle_unload_secs: number;
  show_in_app_switcher: boolean;
  use_context: boolean;
  polish_hotkey: string;
  polish_prompts: PolishPrompt[];
  active_polish_prompt_id: string;
  polish_enabled: boolean;
}

interface VersionInfo {
  current: string;
  latest: string | null;
  update_available: boolean;
  ready: boolean;
}

function updateStatusMessage(info: VersionInfo): string {
  if (info.ready && info.latest) {
    return `v${info.latest} downloaded. Restart to install.`;
  }
  if (info.update_available && info.latest) {
    return `Update available: v${info.latest}`;
  }
  if (info.latest) {
    return "You're on the latest version.";
  }
  return "Couldn't determine the latest version.";
}

interface EngineStatus {
  whisper_loaded: boolean;
  whisper_error: string | null;
  llm_loaded: boolean;
  llm_error: string | null;
  hotkey: string;
  hotkey_registered: boolean;
  hotkey_error: string | null;
  polish_hotkey: string;
  polish_registered: boolean;
  polish_error: string | null;
}

type CheckState = "idle" | "checking" | "ok" | "fail" | "off" | "sleeping";

interface Check {
  key: "mic" | "hotkey" | "polish" | "whisper" | "llm";
  label: string;
  state: CheckState;
  detail: string | null;
}

function formatLoadError(e: unknown): string {
  const s = String(e);
  if (s.includes("__TAURI_INTERNALS__") || s.includes("is not a function")) {
    return "This window is the desktop UI. Run `npm run tauri dev` so settings can talk to the backend.";
  }
  return s;
}

export default function Settings() {
  const [cfg, setCfg] = useState<Config | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [engine, setEngine] = useState<EngineStatus | null>(null);

  const [version, setVersion] = useState<VersionInfo | null>(null);
  const [checkingUpdates, setCheckingUpdates] = useState(false);
  const [updateMsg, setUpdateMsg] = useState<string | null>(null);

  const [micState, setMicState] = useState<CheckState>("idle");
  const [micDetail, setMicDetail] = useState<string | null>(null);
  const [runningCheck, setRunningCheck] = useState(false);

  const [hotkeyDraft, setHotkeyDraft] = useState<string>("");
  const [savingHotkey, setSavingHotkey] = useState(false);
  const [hotkeyMsg, setHotkeyMsg] = useState<string | null>(null);

  const [whisperModels, setWhisperModels] = useState<WhisperModelInfo[]>([]);
  const [modelBusy, setModelBusy] = useState<string | null>(null);
  const [modelPct, setModelPct] = useState<number | null>(null);
  const [modelMsg, setModelMsg] = useState<string | null>(null);

  const refreshWhisperModels = () =>
    invoke<WhisperModelInfo[]>("list_whisper_models")
      .then(setWhisperModels)
      .catch((e) => setModelMsg(String(e)));

  useEffect(() => {
    refreshWhisperModels();
    const un = listen<{ key: string; downloaded: number; total: number }>(
      "model-progress",
      (e) => {
        if (e.payload.key !== "whisper-catalog" || !e.payload.total) return;
        setModelPct(Math.round((e.payload.downloaded / e.payload.total) * 100));
      }
    );
    return () => {
      un.then((f) => f());
    };
  }, []);

  const runModelAction = async (id: string, cmd: string) => {
    setModelBusy(id);
    setModelPct(null);
    setModelMsg(null);
    try {
      await invoke(cmd, { id });
    } catch (e) {
      setModelMsg(String(e));
    } finally {
      setModelBusy(null);
      setModelPct(null);
      refreshWhisperModels();
    }
  };

  const [polishHotkeyDraft, setPolishHotkeyDraft] = useState<string>("");
  const [savingPolishHotkey, setSavingPolishHotkey] = useState(false);
  const [polishHotkeyMsg, setPolishHotkeyMsg] = useState<string | null>(null);
  const [savingPolishEnabled, setSavingPolishEnabled] = useState(false);

  const [editingPolishId, setEditingPolishId] = useState<string | null>(null);
  const [polishNameDraft, setPolishNameDraft] = useState("");
  const [polishSystemDraft, setPolishSystemDraft] = useState("");
  const [polishTemplateDraft, setPolishTemplateDraft] = useState("");
  const [polishMsg, setPolishMsg] = useState<string | null>(null);
  const [resettingPolish, setResettingPolish] = useState(false);

  const [polishTestInput, setPolishTestInput] = useState(
    "lets meet tommorow at 3, i think itll work out good."
  );
  const [polishTestBusy, setPolishTestBusy] = useState(false);
  const [polishTestResult, setPolishTestResult] = useState<string | null>(null);
  const [polishTestError, setPolishTestError] = useState<string | null>(null);

  const [promptDraft, setPromptDraft] = useState<string>("");
  const [savingPrompt, setSavingPrompt] = useState(false);
  const [promptMsg, setPromptMsg] = useState<string | null>(null);

  const [savingSwitcher, setSavingSwitcher] = useState(false);
  const [switcherMsg, setSwitcherMsg] = useState<string | null>(null);

  useEffect(() => {
    invoke<Config>("get_config")
      .then((c) => {
        setCfg(c);
        setHotkeyDraft(c.hotkey);
        setPromptDraft(c.refine_prompt);
        setPolishHotkeyDraft(c.polish_hotkey ?? "Cmd+Shift+K");
        setLoadError(null);
      })
      .catch((e) => setLoadError(formatLoadError(e)));
    invoke<EngineStatus>("get_engine_status").then(setEngine).catch(() => {});
    invoke<VersionInfo>("app_version").then(setVersion).catch(() => {});
    const unEngine = listen<EngineStatus>("engine-status", (e) =>
      setEngine(e.payload)
    );
    const unAvailable = listen<string>("update-available", (e) => {
      setVersion((prev) => ({
        current: prev?.current ?? "",
        latest: e.payload,
        update_available: true,
        ready: false,
      }));
      setUpdateMsg(`Downloading v${e.payload}…`);
    });
    const unUpdate = listen<string>("update-ready", (e) => {
      setVersion((prev) => ({
        current: prev?.current ?? "",
        latest: e.payload,
        update_available: true,
        ready: true,
      }));
      setUpdateMsg(`v${e.payload} downloaded. Restart to install.`);
    });
    return () => {
      unEngine.then((fn) => fn());
      unAvailable.then((fn) => fn());
      unUpdate.then((fn) => fn());
    };
  }, []);

  const checks: Check[] = [
    {
      key: "mic",
      label: "Microphone",
      state: micState,
      detail: micDetail,
    },
    {
      key: "hotkey",
      label: "Key binding",
      state: engine
        ? engine.hotkey_registered
          ? "ok"
          : "fail"
        : "idle",
      detail: engine?.hotkey_error
        ? `"${engine.hotkey}" failed to register: ${engine.hotkey_error}`
        : engine?.hotkey_registered
        ? `Listening on ${engine.hotkey}`
        : null,
    },
    {
      key: "polish",
      label: "Polish shortcut",
      state: !cfg?.polish_enabled
        ? "off"
        : engine
        ? engine.polish_registered
          ? "ok"
          : "fail"
        : "idle",
      detail: !cfg?.polish_enabled
        ? "Polish is disabled — enable it in Text polish."
        : engine?.polish_error
        ? `"${engine.polish_hotkey}" failed to register: ${engine.polish_error}`
        : engine?.polish_registered
        ? `Listening on ${engine.polish_hotkey}`
        : null,
    },
    {
      key: "whisper",
      label: "Whisper model",
      state: engine
        ? engine.whisper_loaded
          ? "ok"
          : engine.whisper_error
          ? "fail"
          : "sleeping"
        : "idle",
      detail: engine?.whisper_error
        ? engine.whisper_error
        : engine?.whisper_loaded
        ? "Loaded"
        : "Unloaded to save memory — reloads on your next dictation.",
    },
    {
      key: "llm",
      label: "Local AI (refinement)",
      state: !cfg?.use_llm_refinement
        ? "off"
        : engine
        ? engine.llm_loaded
          ? "ok"
          : engine.llm_error
          ? "fail"
          : "sleeping"
        : "idle",
      detail: cfg?.use_llm_refinement
        ? engine?.llm_error
          ? engine.llm_error
          : engine?.llm_loaded
          ? "Loaded"
          : "Unloaded to save memory — reloads on your next dictation."
        : "Refinement is disabled — transcripts are pasted raw.",
    },
  ];

  const runCheck = async () => {
    setRunningCheck(true);
    setMicState("checking");
    setMicDetail(null);
    try {
      await invoke("check_mic");
      setMicState("ok");
      setMicDetail("Default input device is working");
    } catch (e) {
      setMicState("fail");
      setMicDetail(String(e));
    }
    try {
      setEngine(await invoke<EngineStatus>("get_engine_status"));
    } catch {
      /* engine-status listener keeps this fresh anyway */
    }
    setRunningCheck(false);
  };

  const checkUpdates = async () => {
    setCheckingUpdates(true);
    setUpdateMsg("Checking for updates…");
    try {
      const next = await invoke<VersionInfo>("check_for_updates");
      setVersion(next);
      setUpdateMsg(updateStatusMessage(next));
    } catch (e) {
      setUpdateMsg("Update check failed: " + String(e));
    } finally {
      setCheckingUpdates(false);
    }
  };

  const saveHotkey = async () => {
    if (!cfg) return;
    setSavingHotkey(true);
    setHotkeyMsg(null);
    try {
      await invoke("save_config", { config: { ...cfg, hotkey: hotkeyDraft } });
      setCfg({ ...cfg, hotkey: hotkeyDraft });
      setHotkeyMsg(`Saved — holding ${hotkeyDraft} now dictates.`);
    } catch (e) {
      setHotkeyMsg(String(e));
    } finally {
      setSavingHotkey(false);
    }
  };

  const savePrompt = async () => {
    if (!cfg) return;
    setSavingPrompt(true);
    setPromptMsg(null);
    try {
      await invoke("save_config", {
        config: { ...cfg, refine_prompt: promptDraft },
      });
      setCfg({ ...cfg, refine_prompt: promptDraft });
      setPromptMsg("Saved.");
    } catch (e) {
      setPromptMsg(String(e));
    } finally {
      setSavingPrompt(false);
    }
  };

  const resetPrompt = async () => {
    try {
      const def = await invoke<string>("default_prompt");
      setPromptDraft(def);
    } catch (e) {
      setPromptMsg(String(e));
    }
  };

  const savePolishHotkey = async () => {
    if (!cfg) return;
    setSavingPolishHotkey(true);
    setPolishHotkeyMsg(null);
    try {
      const next = { ...cfg, polish_hotkey: polishHotkeyDraft };
      await invoke("save_config", { config: next });
      setCfg(next);
      setPolishHotkeyMsg(`Saved — ${polishHotkeyDraft} now polishes the selection.`);
      setEngine(await invoke<EngineStatus>("get_engine_status"));
    } catch (e) {
      setPolishHotkeyMsg(String(e));
    } finally {
      setSavingPolishHotkey(false);
    }
  };

  const setPolishEnabled = async (on: boolean) => {
    if (!cfg) return;
    setSavingPolishEnabled(true);
    setPolishHotkeyMsg(null);
    const next = { ...cfg, polish_enabled: on };
    try {
      await invoke("save_config", { config: next });
      setCfg(next);
      setEngine(await invoke<EngineStatus>("get_engine_status"));
    } catch (e) {
      setPolishHotkeyMsg(String(e));
    } finally {
      setSavingPolishEnabled(false);
    }
  };

  const savePolishList = async (next: Config, msg: string) => {
    setPolishMsg(null);
    try {
      await invoke("save_config", { config: next });
      setCfg(next);
    } catch (e) {
      setPolishMsg(String(e));
      return;
    }
    setPolishMsg(msg);
  };

  const selectPolishPrompt = async (id: string) => {
    if (!cfg || cfg.active_polish_prompt_id === id) return;
    await savePolishList({ ...cfg, active_polish_prompt_id: id }, "Active rewrite style updated.");
  };

  const deletePolishPrompt = async (id: string) => {
    if (!cfg) return;
    const prompts = cfg.polish_prompts.filter((p) => p.id !== id);
    if (prompts.length === 0) {
      setPolishMsg("Keep at least one prompt.");
      return;
    }
    const active = cfg.active_polish_prompt_id === id ? prompts[0].id : cfg.active_polish_prompt_id;
    setEditingPolishId((cur) => (cur === id ? null : cur));
    await savePolishList({ ...cfg, polish_prompts: prompts, active_polish_prompt_id: active }, "Prompt deleted.");
  };

  const startEditPolish = (id: string | null) => {
    if (!cfg) return;
    if (id === null) {
      setEditingPolishId("__new");
      setPolishNameDraft("");
      setPolishSystemDraft("");
      setPolishTemplateDraft("{text}");
    } else {
      const p = cfg.polish_prompts.find((x) => x.id === id);
      if (!p) return;
      setEditingPolishId(id);
      setPolishNameDraft(p.name);
      setPolishSystemDraft(p.system);
      setPolishTemplateDraft(p.template);
    }
    setPolishMsg(null);
  };

  const savePolishPromptForm = async () => {
    if (!cfg) return;
    const name = polishNameDraft.trim();
    const system = polishSystemDraft.trim();
    const template = polishTemplateDraft.trim();
    if (!name || !template) {
      setPolishMsg("Name and template are required.");
      return;
    }
    if (!template.includes("{text}")) {
      setPolishMsg("Template must include {text} where the selection goes.");
      return;
    }
    if (editingPolishId === "__new") {
      const id = `polish_${Date.now()}`;
      const prompts = [...cfg.polish_prompts, { id, name, system, template }];
      setEditingPolishId(null);
      await savePolishList({ ...cfg, polish_prompts: prompts }, `"${name}" added.`);
    } else if (editingPolishId) {
      const prompts = cfg.polish_prompts.map((p) =>
        p.id === editingPolishId ? { ...p, name, system, template } : p
      );
      setEditingPolishId(null);
      await savePolishList({ ...cfg, polish_prompts: prompts }, "Prompt updated.");
    }
  };

  const resetPolishPrompts = async () => {
    if (!cfg) return;
    setResettingPolish(true);
    setPolishMsg(null);
    try {
      const defs = await invoke<PolishPrompt[]>("default_polish_prompts");
      const next = { ...cfg, polish_prompts: defs, active_polish_prompt_id: defs[0]?.id ?? "improve" };
      await invoke("save_config", { config: next });
      setCfg(next);
      setEditingPolishId(null);
      setPolishMsg("Prompts reset to defaults.");
    } catch (e) {
      setPolishMsg(String(e));
    } finally {
      setResettingPolish(false);
    }
  };

  const runPolishTest = async () => {
    const trimmed = polishTestInput.trim();
    if (!trimmed || polishTestBusy) return;
    setPolishTestBusy(true);
    setPolishTestError(null);
    setPolishTestResult(null);
    try {
      const out = await invoke<string>("polish_text", { text: trimmed, promptId: null });
      setPolishTestResult(out.trim());
    } catch (e) {
      setPolishTestError(String(e));
    } finally {
      setPolishTestBusy(false);
    }
  };

  const setUseContext = async (on: boolean) => {
    if (!cfg) return;
    const next = { ...cfg, use_context: on };
    try {
      await invoke("save_config", { config: next });
      setCfg(next);
    } catch (e) {
      setModelMsg(String(e));
    }
  };

  const setShowInAppSwitcher = async (show: boolean) => {
    if (!cfg) return;
    setSavingSwitcher(true);
    setSwitcherMsg(null);
    const next = { ...cfg, show_in_app_switcher: show };
    try {
      await invoke("save_config", { config: next });
      setCfg(next);
    } catch (e) {
      setSwitcherMsg(String(e));
    } finally {
      setSavingSwitcher(false);
    }
  };

  if (loadError && !cfg) {
    return (
      <div className="settings">
        <h1>OpenWhisper</h1>
        <p className="sub">{loadError}</p>
      </div>
    );
  }
  if (!cfg) return <div className="settings">Loading…</div>;

  const dotClass = (s: CheckState) =>
    s === "ok" || s === "off" ? "ok" : s === "fail" ? "fail" : "pending";
  const stateLabel = (s: CheckState) =>
    s === "ok"
      ? "OK"
      : s === "off"
      ? "Off"
      : s === "fail"
      ? "Problem"
      : s === "sleeping"
      ? "Unloaded"
      : s === "checking"
      ? "Checking…"
      : "Not checked";

  return (
    <div className="settings">
      <h1>OpenWhisper</h1>
      <p className="sub">
        Hold <span className="kbd">{cfg.hotkey}</span> to dictate. Release to
        transcribe and type into the focused app.
      </p>

      {/* ---- Version ---- */}
      <section className="section">
        <div className="section-head">
          <h2>Version</h2>
          <button
            className="btn secondary small"
            disabled={checkingUpdates}
            onClick={checkUpdates}
          >
            {checkingUpdates ? "Checking…" : "Check for updates"}
          </button>
        </div>
        <div className="section-body">
          <div className="version-line">
            <span className="about-value">v{version?.current ?? "…"}</span>
            {version?.ready && (
              <button className="btn small" onClick={() => invoke("relaunch_app")}>
                Restart to install v{version.latest}
              </button>
            )}
          </div>
          {updateMsg && <p className="hint">{updateMsg}</p>}
        </div>
      </section>

      {/* ---- Health check ---- */}
      <section className="section">
        <div className="section-head">
          <h2>Everything connected?</h2>
          <button
            className="btn secondary small"
            disabled={runningCheck}
            onClick={runCheck}
          >
            {runningCheck ? "Running…" : "Run check"}
          </button>
        </div>
        <div className="section-body">
          <div className="checks">
            {checks.map((c) => (
              <div key={c.key} className="check-row">
                <span className={`dot dot-${dotClass(c.state)}`} />
                <div className="check-text">
                  <div className="check-label">{c.label}</div>
                  {c.detail && <div className="check-detail">{c.detail}</div>}
                </div>
                <span className={`badge${c.state === "ok" || c.state === "off" ? " ok" : c.state === "fail" ? " bad" : ""}`}>
                  {stateLabel(c.state)}
                </span>
              </div>
            ))}
          </div>
        </div>
      </section>

      {/* ---- Speech models ---- */}
      <section className="section">
        <div className="section-head">
          <h2>Speech model</h2>
        </div>
        <div className="section-body">
          <p className="hint">
            Runs fully on this Mac. Turbo models are the best balance of accuracy and
            speed; English-only models are smaller. Sizes are download size.
          </p>
          <div className="models">
            {whisperModels.map((m) => (
              <div key={m.id} className="model">
                <div className="model-head">
                  <div>
                    <div className="model-name">
                      {m.name}
                      {m.badge && (
                        <span className={`badge model-badge ${m.badge}`}>
                          {BADGE_LABEL[m.badge]}
                        </span>
                      )}
                    </div>
                    <div className="model-sub">{m.description}</div>
                    <div className="model-sub">
                      {formatSize(m.size)} ·{" "}
                      {m.multilingual ? "99 languages" : "English only"}
                    </div>
                  </div>
                  <div className="model-actions">
                    {modelBusy === m.id ? (
                      <span className="badge">
                        {modelPct !== null ? `${modelPct}%` : "Working…"}
                      </span>
                    ) : m.selected ? (
                      <span className="badge ok">Selected</span>
                    ) : m.installed ? (
                      <button
                        className="btn small"
                        disabled={modelBusy !== null}
                        onClick={() => runModelAction(m.id, "select_whisper_model")}
                      >
                        Select
                      </button>
                    ) : (
                      <button
                        className="btn secondary small"
                        disabled={modelBusy !== null}
                        onClick={() => runModelAction(m.id, "download_whisper_model")}
                      >
                        Download
                      </button>
                    )}
                    {m.installed && modelBusy !== m.id && (
                      <button
                        className="btn secondary small"
                        disabled={modelBusy !== null}
                        onClick={() => runModelAction(m.id, "delete_whisper_model")}
                      >
                        Delete
                      </button>
                    )}
                  </div>
                </div>
                {modelBusy === m.id && modelPct !== null && (
                  <div className="bar">
                    <div className="bar-fill" style={{ width: `${modelPct}%` }} />
                  </div>
                )}
              </div>
            ))}
          </div>
          {modelMsg && <p className="hint">{modelMsg}</p>}
        </div>
      </section>

      {/* ---- Key binding ---- */}
      <section className="section">
        <div className="section-head">
          <h2>Key binding</h2>
        </div>
        <div className="section-body">
          <div className="inline-field">
            <input
              type="text"
              value={hotkeyDraft}
              onChange={(e) => setHotkeyDraft(e.target.value)}
              placeholder="e.g. Fn or CmdOrCtrl+Shift+Space"
            />
            <button
              className="btn small"
              disabled={savingHotkey || hotkeyDraft === cfg.hotkey}
              onClick={saveHotkey}
            >
              {savingHotkey ? "Saving…" : "Save"}
            </button>
          </div>
          <p className="hint">
            Hold-to-talk is global — it works in any app. Combos like
            Cmd+Shift+Space may conflict with other apps.
          </p>
          {hotkeyMsg && <p className="hint">{hotkeyMsg}</p>}
        </div>
      </section>

      {/* ---- Context-aware cleanup ---- */}
      <section className="section">
        <div className="section-head">
          <h2>Context-aware cleanup</h2>
        </div>
        <div className="section-body">
          <label className="toggle-row">
            <input
              type="checkbox"
              checked={cfg.use_context ?? true}
              onChange={(e) => setUseContext(e.target.checked)}
            />
            <div>
              <div className="toggle-label">Use surrounding text</div>
              <p className="hint">
                Lets the cleanup model read the text around your cursor to fix
                misheard names and jargon and to match capitalization. It also
                understands spoken corrections like "scratch that". Read
                on-device via Accessibility, never from password fields, and
                never pasted.
              </p>
            </div>
          </label>
        </div>
      </section>

      {/* ---- App switcher ---- */}
      <section className="section">
        <div className="section-head">
          <h2>App switcher</h2>
        </div>
        <div className="section-body">
          <label className="toggle-row">
            <input
              type="checkbox"
              checked={cfg.show_in_app_switcher}
              disabled={savingSwitcher}
              onChange={(e) => setShowInAppSwitcher(e.target.checked)}
            />
            <div>
              <div className="toggle-label">Show in Cmd+Tab</div>
              <p className="hint">
                Off by default. When off, OpenWhisper stays in the menu bar
                and is hidden from Cmd+Tab and the Dock. Turning this on also
                shows a Dock icon. Hiding again may need a quit and reopen.
              </p>
            </div>
          </label>
          {switcherMsg && <p className="hint">{switcherMsg}</p>}
        </div>
      </section>

      {/* ---- System prompt ---- */}
      <section className="section">
        <div className="section-head">
          <h2>System prompt</h2>
          <button className="btn secondary small" onClick={resetPrompt}>
            Reset to default
          </button>
        </div>
        <div className="section-body">
          <textarea
            value={promptDraft}
            onChange={(e) => setPromptDraft(e.target.value)}
            rows={6}
          />
          <div className="prompt-actions">
            <button
              className="btn small"
              disabled={savingPrompt || promptDraft === cfg.refine_prompt}
              onClick={savePrompt}
            >
              {savingPrompt ? "Saving…" : "Save"}
            </button>
            {promptMsg && <span className="hint">{promptMsg}</span>}
          </div>
          <p className="hint">
            Applied to the local AI that cleans up your transcripts.
          </p>
        </div>
      </section>

      {/* ---- Text polish (TextSnap-style, local model) ---- */}
      <section className="section">
        <div className="section-head">
          <h2>Text polish</h2>
          <button
            className="btn secondary small"
            disabled={resettingPolish}
            onClick={resetPolishPrompts}
          >
            {resettingPolish ? "Resetting…" : "Reset prompts"}
          </button>
        </div>
        <div className="section-body">
          <p className="hint">
            Highlight text in any app, press the shortcut, and the local AI
            rewrites it in place — grammar, tone, conciseness. Nothing leaves
            this computer.
          </p>
          <label className="toggle-row">
            <input
              type="checkbox"
              checked={cfg.polish_enabled}
              disabled={savingPolishEnabled}
              onChange={(e) => void setPolishEnabled(e.target.checked)}
            />
            <div>
              <div className="toggle-label">Enable text polish</div>
              <p className="hint">
                When off, the polish shortcut is unregistered.
              </p>
            </div>
          </label>
          <div className="inline-field">
            <input
              type="text"
              value={polishHotkeyDraft}
              onChange={(e) => setPolishHotkeyDraft(e.target.value)}
              placeholder="e.g. Cmd+Shift+K"
              disabled={!cfg.polish_enabled}
            />
            <button
              className="btn small"
              disabled={
                savingPolishHotkey || polishHotkeyDraft === cfg.polish_hotkey
              }
              onClick={savePolishHotkey}
            >
              {savingPolishHotkey ? "Saving…" : "Save"}
            </button>
          </div>
          {polishHotkeyMsg && <p className="hint">{polishHotkeyMsg}</p>}

          <div className="polish-list">
            {(cfg.polish_prompts ?? []).map((p) => (
              <div
                key={p.id}
                className={`polish-row${p.id === cfg.active_polish_prompt_id ? " active" : ""}`}
              >
                <button
                  className="polish-main"
                  onClick={() => void selectPolishPrompt(p.id)}
                  title="Click to use this rewrite style"
                >
                  <span className="radio" aria-hidden="true" />
                  <span className="polish-info">
                    <span className="polish-title">{p.name}</span>
                    <span className="polish-sub">
                      {(p.system || p.template || "").slice(0, 72)}
                      {(p.system || p.template || "").length > 72 ? "…" : ""}
                    </span>
                  </span>
                </button>
                <div className="polish-actions">
                  <button
                    className="btn secondary small"
                    onClick={() => startEditPolish(p.id)}
                  >
                    Edit
                  </button>
                  <button
                    className="btn secondary small"
                    onClick={() => void deletePolishPrompt(p.id)}
                  >
                    Delete
                  </button>
                </div>
              </div>
            ))}
          </div>
          {editingPolishId === null && (
            <div className="prompt-actions">
              <button className="btn secondary small" onClick={() => startEditPolish(null)}>
                Add prompt
              </button>
            </div>
          )}
          {editingPolishId !== null && (
            <div className="polish-form">
              <input
                type="text"
                value={polishNameDraft}
                onChange={(e) => setPolishNameDraft(e.target.value)}
                placeholder="Name — e.g. Make Friendly"
              />
              <textarea
                value={polishSystemDraft}
                onChange={(e) => setPolishSystemDraft(e.target.value)}
                rows={2}
                placeholder="System prompt — e.g. You are a friendly writing assistant. Return only the rewritten text."
              />
              <textarea
                value={polishTemplateDraft}
                onChange={(e) => setPolishTemplateDraft(e.target.value)}
                rows={3}
                placeholder="Template — must include {text}, e.g. Rewrite in a friendlier tone:{text}"
              />
              <div className="prompt-actions">
                <button className="btn small" onClick={savePolishPromptForm}>
                  {editingPolishId === "__new" ? "Add" : "Save"}
                </button>
                <button
                  className="btn secondary small"
                  onClick={() => setEditingPolishId(null)}
                >
                  Cancel
                </button>
                {polishMsg && <span className="hint">{polishMsg}</span>}
              </div>
            </div>
          )}
          {editingPolishId === null && polishMsg && (
            <p className="hint">{polishMsg}</p>
          )}
          <p className="hint">
            Click a style to make it active. Templates must include{" "}
            <span className="kbd">{"{text}"}</span> where the selection goes.
          </p>

          <div className="polish-test">
            <textarea
              value={polishTestInput}
              onChange={(e) => setPolishTestInput(e.target.value)}
              rows={2}
              placeholder="Type something messy to test the active style…"
            />
            <div className="prompt-actions">
              <button
                className="btn small"
                disabled={polishTestBusy || !polishTestInput.trim()}
                onClick={runPolishTest}
              >
                {polishTestBusy ? "Polishing…" : "Test active style"}
              </button>
            </div>
            {polishTestResult && (
              <p className="polish-result">{polishTestResult}</p>
            )}
            {polishTestError && (
              <p className="hint">Test failed: {polishTestError}</p>
            )}
          </div>
        </div>
      </section>
    </div>
  );
}
