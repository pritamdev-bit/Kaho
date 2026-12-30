import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { initOnboarding, openOnboarding } from "./onboarding";
import {
  MODEL_ORDER,
  invokeWhenReady,
  type AppOverride,
  type DeviceInfo,
  type DictationResult,
  type ModelDownloadProgress,
  type ModelInfo,
  type PlatformInfo,
  type Settings,
  type Status,
  type SystemReport,
  type WordBankEntry,
} from "./types";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

let models: ModelInfo[] = [];
let savedModelId = "";
let downloadingId: string | null = null;
let downloadProgress = 0;
let deleteArmedId: string | null = null;
let deleteTimer: number | undefined;
let systemReport: SystemReport | null = null;
let currentSettings: Settings | null = null;

const PAGE_META: Record<string, { title: string; subtitle: string }> = {
  dictation: {
    title: "Dictation",
    subtitle: "Choose how Kaho listens, writes and which key starts it.",
  },
  models: {
    title: "Models",
    subtitle: "Download, switch and manage the local Whisper speech models.",
  },
  audio: {
    title: "Audio & speech",
    subtitle: "Pick your microphone and tune the silence gate.",
  },
  typing: {
    title: "Typing & apps",
    subtitle: "Control how text is injected and where Kaho should never type.",
  },
  words: {
    title: "Word bank",
    subtitle: "Teach Kaho your names, spellings and recurring phrases.",
  },
  privacy: {
    title: "Privacy & data",
    subtitle: "What Kaho keeps in memory, and how to clear it.",
  },
};

function renderStatus(status: Status) {
  const el = $("status");
  el.textContent = `${status.state} — ${status.message}`;
  el.title = `Model: ${status.model}${status.model_ready ? " (ready)" : ""}`;
}

function setSelectWithCustom(select: HTMLSelectElement, value: string) {
  if (!Array.from(select.options).some((o) => o.value === value)) {
    const opt = document.createElement("option");
    opt.value = value;
    opt.textContent = `Custom: ${value}`;
    select.appendChild(opt);
  }
  select.value = value;
}

function parseWordBank(text: string): { entries: WordBankEntry[]; ignored: number } {
  const entries: WordBankEntry[] = [];
  let ignored = 0;
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line) continue;
    const m = line.match(/^(.+?)\s*(?:=>|->|=)\s*(.*)$/);
    if (!m) {
      ignored++;
      continue;
    }
    const from = m[1].trim();
    const to = m[2].trim();
    if (!from) {
      ignored++;
      continue;
    }
    entries.push({ from, to });
  }
  return { entries, ignored };
}

function parseAppOverrides(text: string): { entries: AppOverride[]; ignored: number } {
  const entries: AppOverride[] = [];
  let ignored = 0;
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line) continue;
    const m = line.match(/^(.+?)\s*(?:=>|->|=)\s*(.*)$/);
    if (!m) {
      ignored++;
      continue;
    }
    const exe = m[1].trim();
    const mode = m[2].trim().toLowerCase();
    if (!exe || (mode !== "type" && mode !== "paste")) {
      ignored++;
      continue;
    }
    entries.push({ exe, mode });
  }
  return { entries, ignored };
}

async function refreshDevices(selected?: string) {
  const devices = await invoke<DeviceInfo[]>("list_input_devices");
  const select = $<HTMLSelectElement>("input-device");
  const current = selected ?? select.value ?? "";
  select.innerHTML = "";
  const def = document.createElement("option");
  def.value = "";
  def.textContent = "System default";
  select.appendChild(def);
  for (const d of devices) {
    const opt = document.createElement("option");
    // Prefer cpal's stable device id; fall back to the friendly name only if it is missing.
    const value = d.id || d.name;
    opt.value = value;
    opt.textContent = `${d.name}${d.is_default ? " (system default)" : ""}`;
    select.appendChild(opt);
  }
  let resolved = current;
  if (current) {
    const match =
      devices.find((d) => d.id && d.id === current) ??
      devices.find((d) => d.name === current);
    if (match) {
      // Migrate legacy name-based settings to the stable id when possible.
      resolved = match.id || match.name;
    } else {
      const opt = document.createElement("option");
      opt.value = current;
      opt.textContent = current.includes(":{")
        ? "Unavailable (device disconnected)"
        : `Unavailable: ${current}`;
      select.appendChild(opt);
    }
  }
  select.value = resolved;
}

function modelOrder(id: string): number {
  const i = MODEL_ORDER.indexOf(id);
  return i === -1 ? 999 : i;
}

function sortedWhisperModels(): ModelInfo[] {
  return [...models]
    .filter((m) => m.kind === "whisper")
    .sort((a, b) => modelOrder(a.id) - modelOrder(b.id));
}

function updateModelSummary() {
  const saved = models.find((m) => m.id === savedModelId);
  $("dictation-model-name").textContent = savedModelId || "None";
  if (!saved) {
    $("dictation-model-hint").textContent = "Choose a model on the Models page.";
  } else if (saved.installed) {
    $("dictation-model-hint").textContent = `${saved.size_mb.toFixed(0)} MB · Installed and verified`;
  } else {
    $("dictation-model-hint").textContent = `${saved.size_mb.toFixed(0)} MB · Not downloaded — open Models to download it.`;
  }
}

function renderRecoBanner() {
  const banner = $("models-reco");
  const btn = $<HTMLButtonElement>("download-recommended");
  if (!systemReport) {
    banner.hidden = true;
    return;
  }
  banner.hidden = false;
  $("models-reco-name").textContent = systemReport.recommended_model;
  $("models-reco-reason").textContent = systemReport.recommended_reason;
  const recommended = models.find((m) => m.id === systemReport?.recommended_model);
  if (!recommended) {
    btn.hidden = true;
    return;
  }
  btn.hidden = false;
  if (recommended.installed) {
    btn.textContent = "Installed";
    btn.disabled = true;
  } else if (downloadingId !== null) {
    btn.textContent = "Downloading…";
    btn.disabled = true;
  } else {
    btn.textContent = `Download ${recommended.size_mb.toFixed(0)} MB`;
    btn.disabled = false;
  }
}

function renderModelList() {
  const list = $<HTMLDivElement>("model-list");
  const select = $<HTMLSelectElement>("model");
  list.innerHTML = "";
  const sorted = [...models].sort((a, b) => {
    if (a.id === savedModelId) return -1;
    if (b.id === savedModelId) return 1;
    return modelOrder(a.id) - modelOrder(b.id);
  });
  for (const m of sorted) {
    const card = document.createElement("div");
    card.className = "model-card" + (m.id === savedModelId ? " active" : "");
    card.dataset.modelId = m.id;

    const head = document.createElement("div");
    head.className = "model-card-head";
    const name = document.createElement("span");
    name.className = "model-name";
    name.textContent = m.id;
    const badge = document.createElement("span");
    badge.className = "model-badge";
    badge.textContent =
      m.id === savedModelId ? "Active" : m.installed ? "Installed" : "Not downloaded";
    head.append(name, badge);

    const meta = document.createElement("div");
    meta.className = "model-meta";
    const size = document.createElement("span");
    size.textContent = `${m.size_mb.toFixed(0)}\u00A0MB`;
    const licence = document.createElement("span");
    licence.textContent = m.licence;
    const sha = document.createElement("span");
    sha.textContent = `SHA-256 ${m.sha256}…`;
    meta.append(size, licence, sha);

    const rec = document.createElement("div");
    rec.className = "hint";
    rec.textContent = m.recommendation;

    const actions = document.createElement("div");
    actions.className = "model-actions";

    const useBtn = document.createElement("button");
    useBtn.type = "button";
    useBtn.className = "secondary";
    useBtn.textContent = m.id === select.value ? "Selected" : "Use";
    useBtn.disabled = !m.installed || m.id === select.value || downloadingId !== null;
    useBtn.addEventListener("click", () => {
      select.value = m.id;
      $("save-result").textContent = "Model selected — click Save Settings to apply.";
      renderModelList();
    });

    const downloadBtn = document.createElement("button");
    downloadBtn.type = "button";
    downloadBtn.textContent =
      downloadingId === m.id ? "Downloading…" : m.installed ? "Re-download" : "Download";
    downloadBtn.disabled = downloadingId !== null;
    downloadBtn.addEventListener("click", () => {
      void downloadModel(m.id);
    });

    const deleteBtn = document.createElement("button");
    deleteBtn.type = "button";
    deleteBtn.className = "secondary";
    deleteBtn.textContent = deleteArmedId === m.id ? "Confirm Delete" : "Delete";
    deleteBtn.disabled = !m.installed || downloadingId !== null || m.id === savedModelId;
    if (m.id === savedModelId) deleteBtn.title = "Switch to another model and save first";
    deleteBtn.addEventListener("click", () => {
      void deleteModel(m.id);
    });

    actions.append(useBtn, downloadBtn, deleteBtn);
    card.append(head, meta, rec, actions);

    if (downloadingId === m.id) {
      const progress = document.createElement("progress");
      progress.className = "model-progress";
      progress.max = 100;
      progress.value = downloadProgress;
      card.append(progress);
    }
    list.appendChild(card);
  }
}

function setModelStatus(text: string) {
  $("model-status").textContent = text;
}

async function downloadModel(id: string) {
  if (downloadingId) return;
  downloadingId = id;
  downloadProgress = 0;
  setModelStatus(`Downloading ${id}…`);
  renderModelList();
  renderRecoBanner();
  try {
    await invoke<string>("download_model", { id });
    setModelStatus(
      savedModelId === id
        ? `${id} downloaded — Kaho is loading it now.`
        : `${id} downloaded — click Use, then Save Settings.`,
    );
  } catch (e) {
    setModelStatus(`Download failed: ${String(e)}`);
  } finally {
    downloadingId = null;
    downloadProgress = 0;
    await refreshModels($<HTMLSelectElement>("model").value);
    renderRecoBanner();
  }
}

async function deleteModel(id: string) {
  if (deleteArmedId !== id) {
    deleteArmedId = id;
    window.clearTimeout(deleteTimer);
    deleteTimer = window.setTimeout(() => {
      deleteArmedId = null;
      renderModelList();
    }, 3000);
    renderModelList();
    return;
  }
  deleteArmedId = null;
  window.clearTimeout(deleteTimer);
  setModelStatus(`Deleting ${id}…`);
  try {
    await invoke("delete_model", { id });
    setModelStatus(`${id} deleted.`);
  } catch (e) {
    setModelStatus(`Delete failed: ${String(e)}`);
  }
  await refreshModels($<HTMLSelectElement>("model").value);
}

async function refreshModels(selectedId?: string) {
  const list = await invoke<ModelInfo[]>("list_models");
  models = list.filter((m) => m.kind === "whisper");
  const select = $<HTMLSelectElement>("model");
  const current = selectedId ?? select.value ?? savedModelId;
  const installed = sortedWhisperModels().filter((m) => m.installed);
  select.innerHTML = "";
  if (installed.length === 0) {
    const placeholder = document.createElement("option");
    placeholder.value = "";
    placeholder.textContent = "No model downloaded yet — download one below";
    placeholder.disabled = true;
    placeholder.selected = true;
    select.appendChild(placeholder);
  } else {
    for (const m of installed) {
      const opt = document.createElement("option");
      opt.value = m.id;
      opt.textContent = `${m.id} (${m.size_mb.toFixed(0)}\u00A0MB)${m.id === savedModelId ? " — active" : ""}`;
      select.appendChild(opt);
    }
    if (installed.some((m) => m.id === current)) {
      select.value = current;
    } else if (installed.some((m) => m.id === savedModelId)) {
      select.value = savedModelId;
    } else {
      select.value = installed[0].id;
    }
  }
  updateModelSummary();
  renderModelList();
  renderRecoBanner();
}

function applyPlatform(platform: PlatformInfo) {
  const hotkeySelect = $<HTMLSelectElement>("hotkey");
  const hint = $("wayland-hint");
  if (!platform.wayland) {
    hint.hidden = true;
    return;
  }
  const waylandOptions: [string, string][] = [
    ["F9", "F9 (default)"],
    ["F8", "F8"],
    ["F10", "F10"],
    ["End", "End"],
    ["Pause", "Pause"],
    ["Ctrl+Alt+Space", "Ctrl + Alt + Space"],
  ];
  hotkeySelect.innerHTML = "";
  for (const [value, label] of waylandOptions) {
    const opt = document.createElement("option");
    opt.value = value;
    opt.textContent = label;
    hotkeySelect.appendChild(opt);
  }
  const effective = platform.effective_hotkey;
  if (!Array.from(hotkeySelect.options).some((o) => o.value === effective)) {
    const opt = document.createElement("option");
    opt.value = effective;
    opt.textContent = effective;
    hotkeySelect.appendChild(opt);
  }
  hotkeySelect.value = effective;
  const paste = platform.wl_copy_available
    ? platform.wtype_available
      ? "Paste uses wl-clipboard + wtype (or the RemoteDesktop portal)."
      : "Paste uses wl-clipboard + the RemoteDesktop portal (install wtype on wlroots/Hyprland/Sway/niri)."
    : "Install wl-clipboard for pasting on Wayland.";
  hint.textContent =
    `Wayland shortcut: ${platform.portal_status}. Single keys F8/F9/F10/End work via the desktop's GlobalShortcuts portal (KDE Plasma, GNOME 49+, niri). On Sway/Hyprland or GNOME 46, bind \`hinglish-voice-agent dictation toggle\` to F9 in your desktop settings. ${paste}`;
  hint.hidden = false;
  $<HTMLSelectElement>("undo-hotkey").disabled = true;
  $<HTMLSelectElement>("cancel-hotkey").disabled = true;
}

function showPanel(name: string) {
  if (!PAGE_META[name]) name = "dictation";
  for (const btn of document.querySelectorAll<HTMLButtonElement>(".nav-item[data-panel]")) {
    const active = btn.dataset.panel === name;
    btn.classList.toggle("active", active);
    if (active) btn.setAttribute("aria-current", "page");
    else btn.removeAttribute("aria-current");
  }
  for (const panel of document.querySelectorAll<HTMLElement>(".panel[data-panel]")) {
    panel.hidden = panel.dataset.panel !== name;
  }
  $("page-title").textContent = PAGE_META[name].title;
  $("page-subtitle").textContent = PAGE_META[name].subtitle;
  $<HTMLElement>("main").scrollTop = 0;
}

async function loadSettingsPage() {
  const status = await invoke<Status>("get_status");
  renderStatus(status);

  const settings = await invoke<Settings>("get_settings");
  currentSettings = settings;
  savedModelId = settings.model;
  setSelectWithCustom($<HTMLSelectElement>("hotkey"), settings.hotkey);
  applyPlatform(await invoke<PlatformInfo>("get_platform_info"));
  $<HTMLSelectElement>("ptt-mode").value = settings.ptt_mode ?? "hold";
  setSelectWithCustom($<HTMLSelectElement>("undo-hotkey"), settings.undo_hotkey);
  setSelectWithCustom($<HTMLSelectElement>("cancel-hotkey"), settings.cancel_hotkey);
  $("undo-hint").textContent = settings.undo_hotkey;
  $<HTMLSelectElement>("language").value = settings.language;
  $<HTMLSelectElement>("output-mode").value = settings.output_mode;
  $<HTMLInputElement>("max-seconds").value = String(settings.max_seconds);
  $<HTMLInputElement>("vad").checked = settings.vad;
  $<HTMLInputElement>("vad-threshold").value = String(settings.vad_threshold);
  $<HTMLInputElement>("capitalize").checked = settings.capitalize;
  $<HTMLInputElement>("punctuation").checked = settings.punctuation;
  $<HTMLSelectElement>("injection-mode").value = settings.injection_mode;
  $<HTMLInputElement>("paste-delay").value = String(settings.paste_delay_ms ?? 250);
  $<HTMLTextAreaElement>("blocklist").value = (settings.blocklist ?? []).join("\n");
  $<HTMLTextAreaElement>("app-overrides").value = (settings.app_overrides ?? [])
    .map((o) => `${o.exe} = ${o.mode}`)
    .join("\n");
  $<HTMLTextAreaElement>("word-bank").value = (settings.word_bank ?? [])
    .map((e) => (e.to ? `${e.from} = ${e.to}` : `${e.from} =`))
    .join("\n");

  try {
    systemReport = await invoke<SystemReport>("check_system");
  } catch {
    systemReport = null;
  }
  $("models-dir").textContent = systemReport?.models_dir ?? "Unavailable";
  await refreshDevices(settings.input_device);
  await refreshModels(settings.model);
}

async function showSettingsShell() {
  $("onboarding").hidden = true;
  $("app-shell").hidden = false;
  showPanel("dictation");
  try {
    await loadSettingsPage();
  } catch (e) {
    $("save-result").textContent = `Could not load settings: ${String(e)}`;
  }
}

function openSetupGuide() {
  $("app-shell").hidden = true;
  $("onboarding").hidden = false;
  void openOnboarding();
}

initOnboarding({
  onDone: async () => {
    await showSettingsShell();
  },
});

for (const btn of document.querySelectorAll<HTMLButtonElement>(".nav-item[data-panel]")) {
  btn.addEventListener("click", () => {
    showPanel(btn.dataset.panel ?? "dictation");
  });
}
for (const btn of document.querySelectorAll<HTMLButtonElement>("[data-goto-panel]")) {
  btn.addEventListener("click", () => {
    showPanel(btn.dataset.gotoPanel ?? "dictation");
  });
}
$("open-setup-guide").addEventListener("click", openSetupGuide);

$("save").addEventListener("click", async () => {
  const selectedModelId = $<HTMLSelectElement>("model").value;
  if (!models.some((m) => m.id === selectedModelId && m.installed)) {
    $("save-result").textContent = "Download and install the selected model first.";
    showPanel("models");
    return;
  }
  const saveButton = $<HTMLButtonElement>("save");
  const wordBank = parseWordBank($<HTMLTextAreaElement>("word-bank").value);
  const appOverrides = parseAppOverrides($<HTMLTextAreaElement>("app-overrides").value);
  const settings: Settings = {
    hotkey: $<HTMLSelectElement>("hotkey").value.trim(),
    ptt_mode: $<HTMLSelectElement>("ptt-mode").value,
    undo_hotkey: $<HTMLSelectElement>("undo-hotkey").value.trim(),
    cancel_hotkey: $<HTMLSelectElement>("cancel-hotkey").value.trim(),
    model: selectedModelId,
    language: $<HTMLSelectElement>("language").value,
    max_seconds: Number($<HTMLInputElement>("max-seconds").value) || 60,
    vad: $<HTMLInputElement>("vad").checked,
    vad_threshold: Number($<HTMLInputElement>("vad-threshold").value) || 0.5,
    input_device: $<HTMLSelectElement>("input-device").value,
    output_mode: $<HTMLSelectElement>("output-mode").value,
    capitalize: $<HTMLInputElement>("capitalize").checked,
    punctuation: $<HTMLInputElement>("punctuation").checked,
    injection_mode: $<HTMLSelectElement>("injection-mode").value,
    paste_delay_ms: Number($<HTMLInputElement>("paste-delay").value) || 250,
    app_overrides: appOverrides.entries,
    blocklist: $<HTMLTextAreaElement>("blocklist")
      .value.split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean),
    word_bank: wordBank.entries,
    onboarding_completed: currentSettings?.onboarding_completed ?? true,
  };
  saveButton.disabled = true;
  saveButton.textContent = "Saving…";
  try {
    const saved = await invoke<Settings>("save_settings", { settings });
    currentSettings = saved;
    savedModelId = saved.model;
    $("undo-hint").textContent = saved.undo_hotkey;
    $<HTMLTextAreaElement>("word-bank").value = (saved.word_bank ?? [])
      .map((e) => (e.to ? `${e.from} = ${e.to}` : `${e.from} =`))
      .join("\n");
    $<HTMLTextAreaElement>("app-overrides").value = (saved.app_overrides ?? [])
      .map((o) => `${o.exe} = ${o.mode}`)
      .join("\n");
    const ignored = wordBank.ignored + appOverrides.ignored;
    $("save-result").textContent =
      ignored > 0 ? `Saved. ${ignored} line(s) ignored (check formats).` : "Saved.";
    renderStatus(await invoke<Status>("get_status"));
    await refreshModels(saved.model);
  } catch (e) {
    $("save-result").textContent = `Could not save: ${String(e)}`;
  } finally {
    saveButton.disabled = false;
    saveButton.textContent = "Save Settings";
  }
});

$("download-recommended").addEventListener("click", () => {
  if (!systemReport || downloadingId) return;
  void downloadModel(systemReport.recommended_model);
});

$("refresh-devices").addEventListener("click", () => {
  void refreshDevices($<HTMLSelectElement>("input-device").value);
});

// Apply the microphone choice immediately instead of waiting for Save Settings; users expect
// selecting a mic to take effect for the next dictation.
$("input-device").addEventListener("change", async () => {
  const select = $<HTMLSelectElement>("input-device");
  const status = $("mic-result");
  const device = select.value;
  const label =
    select.selectedOptions[0]?.textContent?.replace(" (system default)", "") ??
    "System default";
  select.disabled = true;
  status.textContent = "Applying microphone…";
  try {
    const saved = await invoke<Settings>("set_input_device", { device });
    if (currentSettings) {
      currentSettings = { ...currentSettings, input_device: saved.input_device };
    }
    status.textContent = `Microphone applied: ${label}.`;
  } catch (e) {
    status.textContent = `Could not apply microphone: ${String(e)}`;
    await refreshDevices(currentSettings?.input_device ?? "");
  } finally {
    select.disabled = false;
  }
});

$("clear-history").addEventListener("click", async () => {
  try {
    await invoke("clear_history");
    $("clear-history-result").textContent = "Cleared.";
  } catch (e) {
    $("clear-history-result").textContent = `Could not clear: ${String(e)}`;
  }
});

listen<ModelDownloadProgress>("model-download-progress", (event) => {
  const p = event.payload;
  if (p.id !== downloadingId) return;
  const pct = p.total > 0 ? Math.min(100, (p.downloaded / p.total) * 100) : 0;
  downloadProgress = pct;
  const bar = document.querySelector<HTMLProgressElement>(
    `#model-list .model-card[data-model-id="${CSS.escape(p.id)}"] progress`,
  );
  if (bar) bar.value = pct;
  setModelStatus(
    pct >= 99.9
      ? `Verifying ${p.id} (SHA-256)…`
      : `Downloading ${p.id}… ${pct.toFixed(0)}%`,
  );
});

function clearScratchpad() {
  $("raw").textContent = "";
  $("converted").textContent = "";
  $("final").textContent = "";
}

listen<DictationResult>("dictation-result", (event) => {
  $("raw").textContent = event.payload.raw;
  $("converted").textContent = event.payload.converted;
  $("final").textContent = event.payload.final;
});
listen<Status>("status-changed", (event) => renderStatus(event.payload));
listen("scratchpad-clear", clearScratchpad);

async function boot() {
  const settings = await invokeWhenReady<Settings>("get_settings");
  if (settings.onboarding_completed) {
    await showSettingsShell();
  } else {
    openSetupGuide();
  }
}

boot().catch((e) => {
  $("onboarding").hidden = true;
  $("app-shell").hidden = false;
  showPanel("dictation");
  $("status").textContent = `Could not load settings: ${String(e)}`;
  $("save-result").textContent = `Could not load settings: ${String(e)}`;
});
