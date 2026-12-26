import { listen } from "@tauri-apps/api/event";

type PillStatus = { state: string; message: string; level: number };

const root = document.getElementById("pill") as HTMLElement;
const text = document.getElementById("pill-text") as HTMLElement;
const wave = document.querySelector<SVGPathElement>("#pill-wave")!;
const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;

let state = "idle";
let level = 0;
let phase = 0;
let last = performance.now();

function drawWave() {
  const width = 42;
  const height = 24;
  const mid = height / 2;
  const amp =
    state === "recording"
      ? 1.5 + level * 9
      : state === "transcribing" || state === "injecting"
        ? 3.5
        : state === "error"
          ? 0.6
          : 1.2;
  const steps = 18;
  const points: string[] = [];
  for (let i = 0; i <= steps; i++) {
    const t = i / steps;
    const x = t * width;
    const env = Math.sin(t * Math.PI);
    const y =
      mid +
      Math.sin(t * Math.PI * 2.5 + phase) * amp * env +
      Math.sin(t * Math.PI * 5 - phase * 1.3) * amp * 0.35 * env;
    points.push(`${i === 0 ? "M" : "L"}${x.toFixed(2)} ${y.toFixed(2)}`);
  }
  wave.setAttribute("d", points.join(" "));
}

function render(s: PillStatus) {
  root.dataset.state = s.state;
  text.textContent = s.message;
  state = s.state;
  level = Math.max(0, Math.min(1, s.level || 0));
  if (reduceMotion) drawWave();
}

function tick(now: number) {
  const dt = Math.min(0.05, (now - last) / 1000);
  last = now;
  const speed =
    state === "recording" ? 6 : state === "transcribing" || state === "injecting" ? 9 : 1.4;
  phase += dt * speed;
  drawWave();
  requestAnimationFrame(tick);
}

drawWave();
if (!reduceMotion) requestAnimationFrame(tick);
listen<PillStatus>("pill-status", (event) => render(event.payload));
