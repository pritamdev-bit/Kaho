import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

type WordBankEntry = { from: string; to: string };

type Settings = {
  hotkey: string;
  model: string;
  language: string;
  max_seconds: number;
  vad: boolean;
  injection_mode: string;
  blocklist: string[];
  history_enabled: boolean;
  word_bank: WordBankEntry[];
};

type ModelInfo = {
  id: string;
  file_name: string;
  size_mb: number;
  installed: boolean;
  licence: string;
  kind: string;
};

type Status = {
  state: string;
  message: string;
  model: string;
  model_path: string;
  model_ready: boolean;
};

type DictationResult = { raw: string; roman: string; final: string };

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

function renderStatus(status: Status) {
  $("status").textContent = `${status.state} — ${status.message} (model: ${status.model})`;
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

async function load() {
  const status = await invoke<Status>("get_status");
  renderStatus(status);

  const settings = await invoke<Settings>("get_settings");
  const hotkeySelect = $<HTMLSelectElement>("hotkey");
  if (!Array.from(hotkeySelect.options).some((o) => o.value === settings.hotkey)) {
    const opt = document.createElement("option");
    opt.value = settings.hotkey;
    opt.textContent = `Custom: ${settings.hotkey}`;
    hotkeySelect.appendChild(opt);
  }
  hotkeySelect.value = settings.hotkey;
  $<HTMLSelectElement>("language").value = settings.language;
  $<HTMLInputElement>("max-seconds").value = String(settings.max_seconds);
  $<HTMLInputElement>("vad").checked = settings.vad;
  $<HTMLSelectElement>("injection-mode").value = settings.injection_mode;
  $<HTMLTextAreaElement>("blocklist").value = (settings.blocklist ?? []).join("\n");
  $<HTMLInputElement>("history-enabled").checked = settings.history_enabled;
  $<HTMLTextAreaElement>("word-bank").value = (settings.word_bank ?? [])
    .map((e) => (e.to ? `${e.from} = ${e.to}` : `${e.from} =`))
    .join("\n");

  const models = await invoke<ModelInfo[]>("list_models");
  const select = $<HTMLSelectElement>("model");
  select.innerHTML = "";
  for (const m of models) {
    if (m.kind !== "whisper") continue;
    const opt = document.createElement("option");
    opt.value = m.id;
    opt.textContent = `${m.id} (${m.size_mb.toFixed(0)}\u00A0MB)${m.installed ? "" : " — not downloaded"}`;
    select.appendChild(opt);
  }
  select.value = settings.model;
}

$("save").addEventListener("click", async () => {
  const saveButton = $<HTMLButtonElement>("save");
  const wordBank = parseWordBank($<HTMLTextAreaElement>("word-bank").value);
  const settings: Settings = {
    hotkey: $<HTMLSelectElement>("hotkey").value.trim(),
    model: $<HTMLSelectElement>("model").value,
    language: $<HTMLSelectElement>("language").value,
    max_seconds: Number($<HTMLInputElement>("max-seconds").value) || 60,
    vad: $<HTMLInputElement>("vad").checked,
    injection_mode: $<HTMLSelectElement>("injection-mode").value,
    blocklist: $<HTMLTextAreaElement>("blocklist")
      .value.split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean),
    history_enabled: $<HTMLInputElement>("history-enabled").checked,
    word_bank: wordBank.entries,
  };
  saveButton.disabled = true;
  saveButton.textContent = "Saving…";
  try {
    const saved = await invoke<Settings>("save_settings", { settings });
    $<HTMLTextAreaElement>("word-bank").value = (saved.word_bank ?? [])
      .map((e) => (e.to ? `${e.from} = ${e.to}` : `${e.from} =`))
      .join("\n");
    $("save-result").textContent =
      wordBank.ignored > 0
        ? `Saved. ${wordBank.ignored} line(s) ignored (use wrong = correct).`
        : "Saved.";
    renderStatus(await invoke<Status>("get_status"));
  } catch (e) {
    $("save-result").textContent = `Could not save: ${String(e)}`;
  } finally {
    saveButton.disabled = false;
    saveButton.textContent = "Save Settings";
  }
});

function clearScratchpad() {
  $("raw").textContent = "";
  $("roman").textContent = "";
  $("final").textContent = "";
}

listen<DictationResult>("dictation-result", (event) => {
  $("raw").textContent = event.payload.raw;
  $("roman").textContent = event.payload.roman;
  $("final").textContent = event.payload.final;
});
listen<Status>("status-changed", (event) => renderStatus(event.payload));
listen("scratchpad-clear", clearScratchpad);

load().catch((e) => {
  $("status").textContent = `Could not load settings: ${String(e)}`;
  $("save-result").textContent = `Could not load settings: ${String(e)}`;
});
