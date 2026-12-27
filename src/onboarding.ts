import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  MODEL_ORDER,
  formatBytes,
  formatHotkey,
  type ModelDownloadProgress,
  type ModelInfo,
  type PlatformInfo,
  type Settings,
  type SystemReport,
} from "./types";

type OnboardingOptions = {
  onDone: () => void | Promise<void>;
};

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const root = () => $("onboarding");

let onDone: (() => void | Promise<void>) | null = null;
let initialized = false;

let models: ModelInfo[] = [];
let system: SystemReport | null = null;
let settings: Settings | null = null;
let platform: PlatformInfo | null = null;
let selectedId = "";
let downloadingId: string | null = null;
let downloadPct = 0;
let downloadBytes = { downloaded: 0, total: 0 };
let downloadError: string | null = null;
let autoStarted = false;
let runToken = 0;
let currentStep = 1;
let finishing = false;

function showStep(step: number) {
  currentStep = step;
  for (const el of document.querySelectorAll<HTMLElement>(".onboarding-step")) {
    el.hidden = Number(el.dataset.step) !== step;
  }
  for (const dot of document.querySelectorAll<HTMLElement>("[data-step-dot]")) {
    const n = Number(dot.dataset.stepDot);
    dot.classList.toggle("active", n === step);
    dot.classList.toggle("done", n < step);
    if (n === step) dot.setAttribute("aria-current", "step");
    else dot.removeAttribute("aria-current");
  }
  const titleId =
    step === 1
      ? "onboarding-title"
      : step === 2
        ? "onboarding-system-title"
        : "onboarding-howto-title";
  document.getElementById(titleId)?.focus();
}

function setChecking(checking: boolean) {
  $("onboarding-system-title").textContent = checking
    ? "Checking your system…"
    : "Your system is ready.";
  $("onboarding-check-status").hidden = !checking;
  $("onboarding-system-error").hidden = true;
  $("onboarding-system-result").hidden = checking;
}

function sortedModels(list: ModelInfo[]): ModelInfo[] {
  return [...list]
    .filter((m) => m.kind === "whisper")
    .sort((a, b) => {
      const ia = MODEL_ORDER.indexOf(a.id);
      const ib = MODEL_ORDER.indexOf(b.id);
      return (ia === -1 ? 999 : ia) - (ib === -1 ? 999 : ib);
    });
}

async function refreshModels() {
  const list = await invoke<ModelInfo[]>("list_models");
  models = sortedModels(list);
  if (!models.some((m) => m.id === selectedId)) {
    selectedId = models[0]?.id ?? selectedId;
  }
}

function renderSpecs(report: SystemReport) {
  const container = $("onboarding-specs");
  container.innerHTML = "";
  const ram = report.ram_gb > 0 ? `${report.ram_gb.toFixed(1)} GB` : "Unknown";
  const specs: [string, string, string][] = [
    ["System", `${report.os} · ${report.arch}`, ""],
    ["CPU", report.cpu_model, `${report.cpu_cores} logical cores`],
    [
      "Memory",
      ram,
      report.ram_gb > 0 && report.ram_gb >= 8 ? "Enough for local speech models" : "",
    ],
    [
      "Graphics",
      report.gpu_model,
      report.vulkan_available ? "Vulkan available — GPU inference" : "No Vulkan loader — CPU inference",
    ],
  ];
  for (const [label, value, detail] of specs) {
    const item = document.createElement("div");
    item.className = "spec-item";
    const l = document.createElement("span");
    l.className = "spec-label";
    l.textContent = label;
    const v = document.createElement("strong");
    v.className = "spec-value";
    v.textContent = value;
    item.append(l, v);
    if (detail) {
      const d = document.createElement("span");
      d.className = "spec-detail";
      d.textContent = detail;
      item.append(d);
    }
    container.append(item);
  }
}

function updateProgressDom() {
  const bar = $<HTMLProgressElement>("onboarding-progress");
  const pctEl = $("onboarding-download-pct");
  const label = $("onboarding-download-label");
  const status = $("onboarding-download-status");
  bar.value = downloadPct;
  pctEl.textContent = `${downloadPct.toFixed(0)}%`;
  const verifying = downloadPct >= 99.9;
  label.textContent = verifying ? "Verifying download…" : `Downloading ${downloadingId ?? ""}…`;
  if (verifying) {
    status.textContent = "Checking the file against its pinned SHA-256…";
  } else if (downloadBytes.total > 0) {
    status.textContent = `${formatBytes(downloadBytes.downloaded)} of ${formatBytes(downloadBytes.total)} · Verified against the pinned SHA-256 when complete.`;
  } else {
    status.textContent = "Starting download…";
  }
}

function renderModelSelection() {
  if (!system) return;
  const report = system;
  const selected = models.find((m) => m.id === selectedId) ?? models[0];
  if (!selected) return;
  const isRecommended = selected.id === report.recommended_model;

  $("onboarding-reco-kicker").textContent = isRecommended
    ? "Recommended for your PC"
    : "Selected model";
  $("onboarding-reco-name").textContent = selected.id;
  $("onboarding-reco-reason").textContent = isRecommended
    ? report.recommended_reason
    : selected.recommendation;
  const badge = $("onboarding-reco-badge");
  badge.textContent = selected.installed
    ? "Installed"
    : isRecommended
      ? "Recommended"
      : "Not downloaded";
  badge.classList.toggle("installed", selected.installed);

  const meta = $("onboarding-reco-meta");
  meta.innerHTML = "";
  for (const text of [
    `${selected.size_mb.toFixed(0)} MB download`,
    selected.licence,
    `SHA-256 ${selected.sha256}…`,
  ]) {
    const span = document.createElement("span");
    span.textContent = text;
    meta.append(span);
  }

  const select = $<HTMLSelectElement>("onboarding-model");
  select.innerHTML = "";
  for (const m of models) {
    const opt = document.createElement("option");
    opt.value = m.id;
    opt.textContent = `${m.id} · ${m.size_mb.toFixed(0)} MB${m.installed ? " · installed" : ""}${m.id === report.recommended_model ? " · recommended" : ""}`;
    select.append(opt);
  }
  select.value = selected.id;
  select.disabled = downloadingId !== null;

  const altHint = $("onboarding-alt-hint");
  const altDownload = $<HTMLButtonElement>("onboarding-download-alt");
  if (selected.installed) {
    altHint.textContent =
      selected.id === report.recommended_model
        ? "Installed and verified. Continue when you're ready."
        : "This model is already installed on your computer.";
    altDownload.hidden = true;
  } else {
    altHint.textContent = isRecommended
      ? "The recommended model downloads automatically. You can pick another model if you prefer."
      : "Download this model, then continue. Only one model is needed to use Kaho.";
    altDownload.hidden = downloadingId !== null;
    altDownload.textContent = `Download ${selected.size_mb.toFixed(0)} MB`;
  }
  altDownload.disabled = downloadingId !== null;

  const downloadPanel = $("onboarding-download");
  const progress = $<HTMLProgressElement>("onboarding-progress");
  if (downloadingId === selected.id) {
    downloadPanel.hidden = false;
    downloadPanel.classList.remove("done");
    progress.value = downloadPct;
    updateProgressDom();
  } else if (selected.installed) {
    downloadPanel.hidden = false;
    downloadPanel.classList.add("done");
    progress.value = 100;
    $("onboarding-download-label").textContent = "Installed & verified";
    $("onboarding-download-pct").textContent = "100%";
    $("onboarding-download-status").textContent =
      "Ready to use. Kaho verifies the pinned SHA-256 before loading the model.";
  } else {
    downloadPanel.hidden = true;
  }

  const continueBtn = $<HTMLButtonElement>("onboarding-continue");
  continueBtn.disabled = !selected.installed || downloadingId !== null;
  $<HTMLButtonElement>("onboarding-back-1").disabled = downloadingId !== null;

  const errorPanel = $("onboarding-model-error");
  errorPanel.hidden = !downloadError;
  if (downloadError) {
    $("onboarding-model-error-text").textContent = `Could not download ${selected.id}: ${downloadError}`;
  }
  $("onboarding-download-alt").hidden =
    selected.installed || downloadingId !== null;
}

function render() {
  if (!system) return;
  renderSpecs(system);
  renderModelSelection();
}

function setStepThreeLabels() {
  const effective = platform?.effective_hotkey ?? settings?.hotkey ?? "RightCtrl";
  $("onboarding-hotkey").textContent = formatHotkey(effective);
  $("onboarding-undo").textContent = formatHotkey(settings?.undo_hotkey ?? "Ctrl+Alt+Z");
  $("onboarding-cancel").textContent = formatHotkey(settings?.cancel_hotkey ?? "Ctrl+Alt+Esc");
  const wayland = Boolean(platform?.wayland);
  const note = $("onboarding-wayland-note");
  note.hidden = !wayland;
  $("onboarding-undo-tip").hidden = wayland;
  $("onboarding-cancel-tip").hidden = wayland;
  if (wayland) {
    const portal = platform?.portal_status ? ` (${platform.portal_status})` : "";
    note.textContent = `Wayland: Kaho uses ${formatHotkey(effective)} through your desktop's GlobalShortcuts portal${portal}. On Sway, Hyprland or GNOME 46, bind "hinglish-voice-agent dictation toggle" to ${formatHotkey(effective)} in your desktop settings.`;
  }
}

async function startDownload(id: string) {
  if (downloadingId) return;
  const token = runToken;
  selectedId = id;
  downloadingId = id;
  downloadPct = 0;
  downloadBytes = { downloaded: 0, total: 0 };
  downloadError = null;
  render();
  try {
    await invoke<string>("download_model", { id });
    if (token !== runToken) return;
    await refreshModels();
    selectedId = id;
  } catch (e) {
    if (token !== runToken) return;
    downloadError = String(e);
    try {
      await refreshModels();
      selectedId = id;
    } catch {
      // Keep the previous model list; the error message is still shown.
    }
  } finally {
    if (token === runToken) {
      downloadingId = null;
      downloadPct = 0;
      downloadBytes = { downloaded: 0, total: 0 };
      render();
      if (currentStep === 2) {
        const continueBtn = $<HTMLButtonElement>("onboarding-continue");
        if (!continueBtn.disabled) continueBtn.focus();
      }
    }
  }
}

async function runSystemCheck() {
  const token = ++runToken;
  showStep(2);
  setChecking(true);
  downloadingId = null;
  downloadError = null;
  downloadPct = 0;
  downloadBytes = { downloaded: 0, total: 0 };
  autoStarted = false;
  system = null;
  models = [];

  try {
    const [report, modelList, currentSettings, platformInfo] = await Promise.all([
      invoke<SystemReport>("check_system"),
      invoke<ModelInfo[]>("list_models"),
      invoke<Settings>("get_settings"),
      invoke<PlatformInfo>("get_platform_info").catch(() => null),
    ]);
    if (token !== runToken) return;
    system = report;
    models = sortedModels(modelList);
    settings = currentSettings;
    platform = platformInfo;

    const installed = models.filter((m) => m.installed);
    const savedInstalled = installed.find((m) => m.id === currentSettings.model);
    const recommendedExists = models.some((m) => m.id === report.recommended_model);
    selectedId =
      savedInstalled?.id ??
      (recommendedExists ? report.recommended_model : (models[0]?.id ?? ""));

    setChecking(false);
    render();
    setStepThreeLabels();

    const selected = models.find((m) => m.id === selectedId);
    if (
      selected &&
      !selected.installed &&
      !autoStarted &&
      selected.id === report.recommended_model
    ) {
      autoStarted = true;
      void startDownload(selected.id);
    }
    document.getElementById("onboarding-system-title")?.focus();
  } catch (e) {
    if (token !== runToken) return;
    setChecking(false);
    $("onboarding-system-error").hidden = false;
    $("onboarding-system-error-text").textContent = String(e);
    $("onboarding-system-result").hidden = true;
    $("onboarding-check-status").hidden = true;
    $("onboarding-system-title").textContent = "Couldn't check this system.";
  }
}

async function finishOnboarding() {
  if (finishing) return;
  finishing = true;
  const finishBtn = $<HTMLButtonElement>("onboarding-finish");
  finishBtn.disabled = true;
  finishBtn.textContent = "Finishing…";
  $("onboarding-finish-error").hidden = true;
  const model = selectedId || system?.recommended_model || settings?.model || "";
  try {
    await invoke<Settings>("finish_onboarding", { model });
    await onDone?.();
  } catch (e) {
    $("onboarding-finish-error").hidden = false;
    $("onboarding-finish-error").textContent = `Could not finish setup: ${String(e)}`;
    finishBtn.disabled = false;
    finishBtn.textContent = "Finish setup";
  } finally {
    finishing = false;
  }
}

function resetUi() {
  currentStep = 1;
  models = [];
  system = null;
  settings = null;
  platform = null;
  selectedId = "";
  downloadingId = null;
  downloadPct = 0;
  downloadBytes = { downloaded: 0, total: 0 };
  downloadError = null;
  autoStarted = false;
  finishing = false;

  $("onboarding-system-title").textContent = "Checking your system…";
  $("onboarding-check-status").hidden = false;
  $("onboarding-system-error").hidden = true;
  $("onboarding-system-result").hidden = true;
  $("onboarding-model-error").hidden = true;
  $("onboarding-finish-error").hidden = true;
  $("onboarding-specs").innerHTML = "";
  $("onboarding-model").innerHTML = "";
  const finishBtn = $<HTMLButtonElement>("onboarding-finish");
  finishBtn.disabled = false;
  finishBtn.textContent = "Finish setup";
  showStep(1);
}

export function initOnboarding(options: OnboardingOptions) {
  onDone = options.onDone;
  if (initialized) return;
  initialized = true;

  $("onboarding-start").addEventListener("click", () => {
    void runSystemCheck();
  });
  $("onboarding-system-retry").addEventListener("click", () => {
    void runSystemCheck();
  });
  $("onboarding-back-1").addEventListener("click", () => {
    if (downloadingId) return;
    runToken++;
    showStep(1);
  });
  $("onboarding-continue").addEventListener("click", () => {
    const selected = models.find((m) => m.id === selectedId);
    if (!selected?.installed || downloadingId) return;
    setStepThreeLabels();
    showStep(3);
  });
  $("onboarding-back-2").addEventListener("click", () => {
    showStep(2);
    render();
  });
  $("onboarding-model").addEventListener("change", (event) => {
    selectedId = (event.target as HTMLSelectElement).value;
    downloadError = null;
    renderModelSelection();
  });
  $("onboarding-download-alt").addEventListener("click", () => {
    if (downloadingId || !selectedId) return;
    void startDownload(selectedId);
  });
  $("onboarding-retry").addEventListener("click", () => {
    if (downloadingId || !selectedId) return;
    void startDownload(selectedId);
  });
  $("onboarding-skip").addEventListener("click", () => {
    void finishOnboarding();
  });
  $("onboarding-finish").addEventListener("click", () => {
    void finishOnboarding();
  });

  void listen<ModelDownloadProgress>("model-download-progress", (event) => {
    const p = event.payload;
    if (!downloadingId || p.id !== downloadingId) return;
    downloadBytes = { downloaded: p.downloaded, total: p.total };
    downloadPct = p.total > 0 ? Math.min(100, (p.downloaded / p.total) * 100) : 0;
    if (currentStep === 2) updateProgressDom();
  });
}

/** Show the Getting Started wizard at step 1. Call `initOnboarding` once before this. */
export async function openOnboarding() {
  const el = root();
  if (!el) return;
  runToken++;
  resetUi();
  el.hidden = false;
  el.scrollTop = 0;
  requestAnimationFrame(() => $("onboarding-start").focus());
}

// Kept for tests / callers that want to know whether the wizard is showing.
export function onboardingVisible(): boolean {
  const el = root();
  return Boolean(el && !el.hidden);
}
