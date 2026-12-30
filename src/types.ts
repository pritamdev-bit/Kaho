import { invoke } from "@tauri-apps/api/core";

export type WordBankEntry = { from: string; to: string };
export type AppOverride = { exe: string; mode: string };

export type Settings = {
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
  onboarding_completed: boolean;
};

export type DeviceInfo = {
  id: string;
  name: string;
  is_default: boolean;
  sample_rate: number;
  channels: number;
  sample_format: string;
};

export type ModelInfo = {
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

export type ModelDownloadProgress = { id: string; downloaded: number; total: number };

export type Status = {
  state: string;
  message: string;
  model: string;
  model_path: string;
  model_ready: boolean;
};

export type DictationResult = { raw: string; converted: string; final: string };

export type PlatformInfo = {
  os: string;
  wayland: boolean;
  effective_hotkey: string;
  portal_status: string;
  wtype_available: boolean;
  wl_copy_available: boolean;
};

export type SystemReport = {
  os: string;
  arch: string;
  cpu_model: string;
  cpu_cores: number;
  ram_gb: number;
  gpu_model: string;
  vulkan_available: boolean;
  recommended_model: string;
  recommended_reason: string;
  models_dir: string;
};

export const MODEL_ORDER = [
  "apex-hinglish-q8_0",
  "large-v3-turbo-q8_0",
  "large-v3-q5_0",
  "large-v3-turbo-q5_0",
  "medium-q8_0",
  "small-q8_0",
  "base-q8_0",
  "tiny-q8_0",
];

/**
 * The settings webview can start loading just before Tauri's setup hook has called
 * `app.manage(AppState)`. Retry commands that fail with "state not managed" for a short while
 * so the first screen never shows a spurious setup error.
 */
export async function invokeWhenReady<T>(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<T> {
  let lastError: unknown;
  for (let attempt = 0; attempt < 40; attempt++) {
    try {
      return await invoke<T>(cmd, args);
    } catch (e) {
      lastError = e;
      if (!String(e).includes("state not managed")) throw e;
      await new Promise((resolve) => setTimeout(resolve, 75));
    }
  }
  throw lastError;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 MB";
  const mb = bytes / (1024 * 1024);
  if (mb >= 1024) return `${(mb / 1024).toFixed(2)} GB`;
  return `${mb.toFixed(1)} MB`;
}

export function formatHotkey(hotkey: string): string {
  const names: Record<string, string> = {
    rightctrl: "Right Ctrl",
    leftctrl: "Left Ctrl",
    ctrl: "Ctrl",
    control: "Ctrl",
    rightalt: "Right Alt",
    leftalt: "Left Alt",
    alt: "Alt",
    shift: "Shift",
    space: "Space",
    esc: "Esc",
    escape: "Esc",
    super: "Super",
    win: "Win",
  };
  return hotkey
    .split("+")
    .map((part) => {
      const trimmed = part.trim();
      return names[trimmed.toLowerCase()] ?? trimmed;
    })
    .join(" + ");
}
