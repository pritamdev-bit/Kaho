import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

type WordBankEntry = { from: string; to: string };
type AppOverride = { exe: string; mode: string };

type Settings = {
  hotkey: string;
  ptt_mode: string;
  undo_hotkey: string;
  cancel_hotkey: string;
  model: string;
  language: string;
  max_seconds: number;
  vad: boolean;
  vad_threshold: number;
  input_device: string;
  output_mode: string;
  capitalize: boolean;
  punctuation: boolean;
  injection_mode: string;
  paste_delay_ms: number;
  app_overrides: AppOverride[];
  blocklist: string[];
  word_bank: WordBankEntry[];
};

type DeviceInfo = {
  name: string;
  is_default: boolean;
  sample_rate: number;
  channels: number;
  sample_format: string;
};

type ModelInfo = {
  id: string;
  file_name: string;
  size_mb: number;
  installed: boolean;
  licence: string;
  kind: string;
  url: string;
  sha256: string;
  recommendation: string;
};

type ModelDownloadProgress = { id: string; downloaded: number; total: number };

type Status = {
  state: string;
  message: string;
  model: string;
  model_path: string;
  model_ready: boolean;
};

type DictationResult = { raw: string; converted: string; final: string };

type PlatformInfo = {
  os: string;
  wayland: boolean;
  effective_hotkey: string;
  portal_status: string;
  wtype_available: boolean;
  wl_copy_available: boolean;
};

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

let models: ModelInfo[] = [];
let savedModelId = "";
let downloadingId: string | null = null;
let downloadProgress = 0;
let deleteArmedId: string | null = null;
let deleteTimer: number | undefined;

function renderStatus(status: Status) {
  $("status").textContent = `${status.state} — ${status.message} (model: ${status.model})`;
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
    opt.value = d.name;
    opt.textContent = `${d.name}${d.is_default ? " (default)" : ""}`;
    select.appendChild(opt);
  }
  if (current && !devices.some((d) => d.name === current)) {
    const opt = document.createElement("option");
    opt.value = current;
    opt.textContent = `Unavailable: ${current}`;
    select.appendChild(opt);
  }
  select.value = current;
}

async function refreshModels(selectedId?: string) {
  const list = await invoke<ModelInfo[]>("list_models");
  models = list.filter((m) => m.kind === "whisper");
  const select = $<HTMLSelectElement>("model");
  const current = selectedId ?? select.value ?? savedModelId;
  select.innerHTML = "";
  for (const m of models) {
    const opt = document.createElement("option");
    opt.value = m.id;
    opt.textContent = `${m.id} (${m.size_mb.toFixed(0)}\u00A0MB)${m.installed ? "" : " — not downloaded"}`;
    select.appendChild(opt);
  }
  if (models.some((m) => m.id === current)) {
    select.value = current;
  } else if (models.some((m) => m.id === savedModelId)) {
    select.value = savedModelId;
  } else if (models.length > 0) {
    select.value = models[0].id;
  }
  renderModelDialog();
}

const MODEL_ORDER = [
  "apex-hinglish-q8_0",
  "large-v3-turbo-q8_0",
  "large-v3-q5_0",
  "large-v3-turbo-q5_0",
  "medium-q8_0",
  "small-q8_0",
  "base-q8_0",
  "tiny-q8_0",
];

function renderModelDialog() {
  const list = $<HTMLDivElement>("model-list");
  const select = $<HTMLSelectElement>("model");
  list.innerHTML = "";
  const sorted = [...models].sort((a, b) => {
    if (a.id === savedModelId) return -1;
    if (b.id === savedModelId) return 1;
    const ia = MODEL_ORDER.indexOf(a.id);
    const ib = MODEL_ORDER.indexOf(b.id);
    return (ia === -1 ? 999 : ia) - (ib === -1 ? 999 : ib);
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
    useBtn.disabled = !m.installed || m.id === select.value;
    useBtn.addEventListener("click", () => {
      select.value = m.id;
      closeModelDialog();
      $("save-result").textContent = "Model selected — click Save Settings to apply.";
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

const modelDialog = $<HTMLDialogElement>("model-dialog");

function closeModelDialog() {
  if (modelDialog.open) modelDialog.close();
}

async function downloadModel(id: string) {
  if (downloadingId) return;
  downloadingId = id;
  downloadProgress = 0;
  $("model-dialog-status").textContent = `Downloading ${id}…`;
  renderModelDialog();
  try {
    await invoke<string>("download_model", { id });
    $("model-dialog-status").textContent = `${id} downloaded — click Use, then Save Settings.`;
  } catch (e) {
    $("model-dialog-status").textContent = `Download failed: ${String(e)}`;
  } finally {
    downloadingId = null;
    downloadProgress = 0;
    await refreshModels($<HTMLSelectElement>("model").value);
  }
}

async function deleteModel(id: string) {
  if (deleteArmedId !== id) {
    deleteArmedId = id;
    window.clearTimeout(deleteTimer);
    deleteTimer = window.setTimeout(() => {
      deleteArmedId = null;
      renderModelDialog();
    }, 3000);
    renderModelDialog();
    return;
  }
  deleteArmedId = null;
  window.clearTimeout(deleteTimer);
  $("model-dialog-status").textContent = `Deleting ${id}…`;
  try {
    await invoke("delete_model", { id });
    $("model-dialog-status").textContent = `${id} deleted.`;
  } catch (e) {
    $("model-dialog-status").textContent = `Delete failed: ${String(e)}`;
  }
  await refreshModels($<HTMLSelectElement>("model").value);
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

async function load() {
  const status = await invoke<Status>("get_status");
  renderStatus(status);

  const settings = await invoke<Settings>("get_settings");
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

  await refreshDevices(settings.input_device);
  await refreshModels(settings.model);
}

$("save").addEventListener("click", async () => {
  const saveButton = $<HTMLButtonElement>("save");
  const wordBank = parseWordBank($<HTMLTextAreaElement>("word-bank").value);
  const appOverrides = parseAppOverrides($<HTMLTextAreaElement>("app-overrides").value);
  const settings: Settings = {
    hotkey: $<HTMLSelectElement>("hotkey").value.trim(),
    ptt_mode: $<HTMLSelectElement>("ptt-mode").value,
    undo_hotkey: $<HTMLSelectElement>("undo-hotkey").value.trim(),
    cancel_hotkey: $<HTMLSelectElement>("cancel-hotkey").value.trim(),
    model: $<HTMLSelectElement>("model").value,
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
  };
  saveButton.disabled = true;
  saveButton.textContent = "Saving…";
  try {
    const saved = await invoke<Settings>("save_settings", { settings });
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
    renderModelDialog();
  } catch (e) {
    $("save-result").textContent = `Could not save: ${String(e)}`;
  } finally {
    saveButton.disabled = false;
    saveButton.textContent = "Save Settings";
  }
});

$("manage-models").addEventListener("click", () => {
  $("model-dialog-status").textContent = "";
  renderModelDialog();
  modelDialog.showModal();
});
$("model-dialog-close").addEventListener("click", closeModelDialog);
modelDialog.addEventListener("click", (event) => {
  if (event.target === modelDialog) closeModelDialog();
});
modelDialog.addEventListener("close", () => {
  void refreshModels($<HTMLSelectElement>("model").value);
});

$("refresh-devices").addEventListener("click", () => {
  void refreshDevices($<HTMLSelectElement>("input-device").value);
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
  $("model-dialog-status").textContent = `Downloading ${p.id}… ${pct.toFixed(0)}%`;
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

load().catch((e) => {
  $("status").textContent = `Could not load settings: ${String(e)}`;
  $("save-result").textContent = `Could not load settings: ${String(e)}`;
});
