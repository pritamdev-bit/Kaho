import { listen } from "@tauri-apps/api/event";

type PillStatus = { state: string; message: string; level: number };

const root = document.getElementById("pill") as HTMLElement;
const text = document.getElementById("pill-text") as HTMLElement;
const level = document.getElementById("pill-level") as HTMLElement;

function render(s: PillStatus) {
  root.dataset.state = s.state;
  text.textContent = s.message;
  const levelScale = Math.max(0, Math.min(1, s.level || 0));
  level.style.transform = `scaleX(${levelScale})`;
}

listen<PillStatus>("pill-status", (event) => render(event.payload));
