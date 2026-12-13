// The menu bar panel: the two lights as live tiles, colour temperatures, presets and the
// time-of-day switch. Everything deeper stays in the main window.
import "./style.css";
import "./popover.css";
import { call, on, setErrorHandler, throttled, type AdaptiveView, type Preset, type State } from "./api";
import { css, hexToRgb, kelvinRgb, mix, type RGB } from "./color";
import { toggle } from "./controls";
import { h, icon } from "./dom";
import { unit } from "./ui";

let st: State | null = null;
let av: AdaptiveView | null = null;
let presets: Preset[] = [];
let activeId: string | null = null;
let mode = "off";
const MODE_NAMES: Record<string, string> = { screen: "Match Screen", rainbow: "Rainbow", aurora: "Aurora", ocean: "Ocean", ember: "Ember", breathe: "Breathe" };

// The backend echoes every write as a state event; a value the user just set wins for a moment,
// so a late echo of an older value never yanks a tile back under the pointer.
const touched: Record<string, number> = {};
const touch = (k: string) => {
  touched[k] = performance.now();
  if (activeId) { activeId = null; paintPresets(); }
};
const fresh = (k: string) => performance.now() - (touched[k] ?? -1e9) > 2500;
const clamp = (v: number, a: number, b: number) => Math.min(b, Math.max(a, v));
const luma = (c: RGB) => 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];

// ---------------------------------------------------------------- notice
const noticeEl = h("p", { class: "pop-notice", role: "status", hidden: true });
let noticeTimer = 0;
setErrorHandler((m) => {
  noticeEl.textContent = m;
  noticeEl.hidden = false;
  window.clearTimeout(noticeTimer);
  noticeTimer = window.setTimeout(() => (noticeEl.hidden = true), 7000);
});

// ---------------------------------------------------------------- light tile
// A tile is a slider: the fill is the light's own colour and its width is the brightness.
// Tap toggles, a sideways drag dims, relative to where it started so the light never jumps.
// The label is drawn twice, once on the tile and once inside the fill, so its ink flips
// exactly at the fill's edge instead of sitting half unreadable across it.
interface Tile { el: HTMLElement; paint(o: { on: boolean; p: number; fill: string; ink: "dark" | "light"; value: string; glyph: string }): void }
function tile(name: string, o: { min: number; max: number; step: number; get(): number; onInput(v: number): void; onToggle(): void }): Tile {
  const face = () => {
    const g = h("span", { class: "lt-glyph" });
    const v = h("span", { class: "lt-value" });
    return { el: h("div", { class: "lt-face" }, g, h("span", { class: "lt-name", text: name }), v), g, v };
  };
  const base = face();
  const lit = face();
  const fill = h("div", { class: "lt-fill", "aria-hidden": "true" }, lit.el);
  const el = h("div", { class: "lt", role: "slider", tabindex: "0", "aria-label": `${name} light`, "aria-valuemin": o.min, "aria-valuemax": o.max }, base.el, fill);
  let glyph = "";

  const stretch = (over: number, w: number) => {
    const r = (Math.abs(over) * w * 0.1) / (w + 0.1 * Math.abs(over));
    el.style.transformOrigin = over > 0 ? "0% 50%" : "100% 50%";
    el.style.setProperty("--stretch", over ? String(1 + r / w) : "1");
  };
  let start: { x: number; v: number; w: number; moved: boolean } | null = null;
  el.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    el.setPointerCapture(e.pointerId);
    el.classList.add("press");
    start = { x: e.clientX, v: o.get(), w: el.clientWidth, moved: false };
  });
  el.addEventListener("pointermove", (e) => {
    if (!start) return;
    const dx = e.clientX - start.x;
    if (!start.moved && Math.abs(dx) < 4) return;
    start.moved = true;
    el.classList.add("drag");
    const raw = start.v + (dx / start.w) * (o.max - o.min);
    const v = clamp(Math.round(raw), o.min, o.max);
    stretch(((raw - v) / (o.max - o.min)) * start.w, start.w);
    o.onInput(v);
  });
  const end = (tap: boolean) => {
    if (tap && start && !start.moved) o.onToggle();
    start = null;
    el.classList.remove("press", "drag");
    el.style.setProperty("--stretch", "1");
  };
  el.addEventListener("pointerup", () => end(true));
  el.addEventListener("pointercancel", () => end(false));
  el.addEventListener("lostpointercapture", () => end(false));
  el.addEventListener("keydown", (e) => {
    if (e.key === " " || e.key === "Enter") { e.preventDefault(); o.onToggle(); return; }
    const d = e.key === "ArrowRight" || e.key === "ArrowUp" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowDown" ? -1 : 0;
    if (!d) return;
    e.preventDefault();
    o.onInput(clamp(o.get() + d * o.step * (e.shiftKey ? 5 : 1), o.min, o.max));
  });

  return {
    el,
    paint(s) {
      el.classList.toggle("off", !s.on);
      el.classList.toggle("ink-light", s.ink === "light");
      // a light at its lowest level still shows a sliver, so "on" never looks like "off"
      el.style.setProperty("--p", String(s.on ? 0.14 + 0.86 * s.p : 0));
      fill.style.background = s.fill;
      base.v.textContent = lit.v.textContent = s.on ? s.value : "Off";
      el.setAttribute("aria-valuenow", String(Math.round(o.get())));
      el.setAttribute("aria-valuetext", s.on ? s.value : "Off");
      if (s.glyph !== glyph) {
        glyph = s.glyph;
        base.g.replaceChildren(icon(glyph, 16));
        lit.g.replaceChildren(icon(glyph, 16));
      }
    },
  };
}

const sendBright = throttled((lm: number) => call("set_front_brightness", { lm }), 60);
const sendBack = throttled((pct: number) => call("set_back_brightness", { pct }), 60);
const sendTemp = throttled((kelvin: number) => call("set_temperature", { kelvin }), 60);

function setFront(on: boolean) { if (!st) return; touch("front"); st.frontOn = on; paintLights(); void call("set_front_power", { on }); }
function setBack(on: boolean) { if (!st) return; touch("backOn"); st.backOn = on; paintLights(); void call("set_back_power", { on }); }

const front = tile("Front", {
  min: 30, max: 400, step: 10, get: () => st?.brightness ?? 30,
  onInput: (lm) => { if (!st) return; touch("bright"); if (!st.frontOn) setFront(true); st.brightness = lm; paintLights(); sendBright(lm); },
  onToggle: () => st && setFront(!st.frontOn),
});
const back = tile("Back", {
  min: 1, max: 100, step: 5, get: () => st?.backBrightness ?? 1,
  onInput: (p) => { if (!st) return; touch("backB"); if (!st.backOn) setBack(true); st.backBrightness = p; paintLights(); sendBack(p); },
  onToggle: () => st && setBack(!st.backOn),
});

// ---------------------------------------------------------------- temperatures
const TEMPS = [6500, 5500, 4400, 3400, 2700];
const temps = TEMPS.map((k) => {
  const b = h("button", { type: "button", class: "sw", title: unit(k, "K"), "aria-label": `${k} kelvin`, "aria-pressed": "false", onClick: () => {
    if (!st) return;
    touch("temp");
    if (!st.frontOn) setFront(true);
    st.temperature = k;
    paintLights();
    sendTemp(k);
  } });
  b.style.setProperty("--c", css(kelvinRgb(k)));
  return b;
});
const tempRow = h("div", { class: "pop-temps", role: "group", "aria-label": "Front light colour temperature" }, ...temps);

// ---------------------------------------------------------------- presets
const presetGrid = h("div", { class: "pop-presets", role: "group", "aria-label": "Presets" });
function paintPresets() {
  presetGrid.replaceChildren(...presets.map((p) => {
    const on = p.id === activeId;
    return h("button", { type: "button", class: "pp" + (on ? " active" : ""), "aria-pressed": String(on), title: p.name, onClick: () => {
      activeId = p.id;
      if (st) {
        Object.assign(st, { frontOn: p.frontOn, brightness: p.brightness, temperature: p.temperature });
        if (st.hasBack) Object.assign(st, { backOn: p.backOn, backBrightness: p.backBrightness, zones: p.zones.slice() });
        for (const k of ["front", "bright", "temp", "backOn", "backB", "zones"]) touched[k] = performance.now();
        paintLights();
      }
      paintPresets();
      void call("apply_preset", { id: p.id });
    } }, icon(p.icon, 16), h("span", { class: "pp-name", text: p.name }));
  }));
  fit();
}

// ---------------------------------------------------------------- time of day
// The day as the light will see it: the strip runs midnight to midnight in the colour the
// front light takes at each hour, and the notch is now.
const dayStrip = h("div", { class: "day" }, h("span", { class: "day-now" }));
const autoSub = h("small");
const autoSwitch = toggle("Adaptive", (enabled) => { if (av) void call("set_adaptive", { settings: { ...av.settings, enabled } }); });
const resume = h("button", { type: "button", class: "link", text: "Resume", onClick: () => void call("adaptive_resume") });
const autoRow = h("div", { class: "pop-auto" },
  h("div", { class: "pa-line" }, h("span", { class: "label" }, h("span", { class: "pa-title", text: "Adaptive" }), autoSub), resume, autoSwitch.el),
  dayStrip);
function paintAuto() {
  if (!av) return;
  const on = av.settings.enabled;
  autoSwitch.set(on);
  autoRow.classList.toggle("off", !on);
  const cap = (t: string) => t.charAt(0).toUpperCase() + t.slice(1);
  autoSub.textContent = !on ? "Warm at night, cool by day" : av.pausedText ? `Paused until ${av.pausedText}` : `${unit(av.targetTemp, "K")} now · ${cap(av.next)}`;
  resume.hidden = !(on && av.pausedText);
  const stops = av.curve.map(([m, k]) => `${css(kelvinRgb(k))} ${((m / 1440) * 100).toFixed(2)}%`);
  dayStrip.style.background = `linear-gradient(to right, ${stops.join(", ")})`;
  dayStrip.style.setProperty("--now", String(clamp(av.nowMin / 1440, 0, 1)));
  fit();
}

// ---------------------------------------------------------------- header, empty state, footer
const title = h("h1", { class: "pop-title", text: "Glint" });
const sub = h("p", { class: "pop-sub" });
let wasOn = { front: true, back: false };
const power = h("button", { type: "button", class: "gear power", onClick: () => {
  if (!st) return;
  if (st.frontOn || st.backOn) {
    const keep = { front: st.frontOn, back: st.backOn };
    if (st.frontOn) setFront(false);
    if (st.backOn) setBack(false);
    wasOn = keep;
  } else {
    if (wasOn.front || !st.hasBack) setFront(true);
    if (wasOn.back && st.hasBack) setBack(true);
  }
} }, icon("power", 20));
const header = h("header", { class: "pop-head" }, h("div", { class: "pop-id" }, title, sub), power);

const tiles = h("div", { class: "pop-tiles" }, front.el, back.el);
const lights = h("section", { class: "pop-lights" }, tiles, tempRow);

const retry = h("button", { type: "button", class: "btn primary", text: "Try Again" }) as HTMLButtonElement;
retry.addEventListener("click", () => {
  retry.disabled = true;
  retry.textContent = "Searching…";
  void call("retry_connect");
  setTimeout(() => { retry.disabled = false; retry.textContent = "Try Again"; }, 2500);
});
const empty = h("section", { class: "pop-empty", hidden: true },
  icon("bulbslash", 28, 1.3),
  h("p", { text: "Turn the light on, and check it is paired in Bluetooth settings." }),
  retry);

const more = h("button", { type: "button", class: "gear", "aria-label": "More", title: "More", onClick: () => void call("popover_menu") }, icon("more", 20));
const foot = h("footer", { class: "pop-foot" },
  h("button", { type: "button", class: "pop-open", text: "Open Glint", onClick: () => void call("popover_open_window") }),
  more);

const app = document.getElementById("app")!;
app.append(header, lights, empty, presetGrid, autoRow, noticeEl, foot);

// ---------------------------------------------------------------- painting
function paintLights() {
  if (!st) return;
  const k = kelvinRgb(st.temperature);
  front.paint({
    on: st.frontOn, p: (st.brightness - 30) / 370, fill: css(k), ink: "dark",
    value: unit(st.brightness, "lm"), glyph: st.frontOn ? "bulb" : "bulbslash",
  });
  // Seven zones, each blending into the next the way the light spills on a wall.
  const z = (st.zones.length ? st.zones : Array(7).fill("#ffffff")).map(hexToRgb);
  const zoneFill = `linear-gradient(to right, ${z.map((c, i) => `${css(mix(c, [255, 255, 255], 0.08))} ${((i + 0.5) / 7 * 100).toFixed(1)}%`).join(", ")})`;
  const avg = [0, 1, 2].map((i) => z.reduce((a, c) => a + c[i], 0) / z.length) as RGB;
  back.paint({
    on: st.backOn, p: (st.backBrightness - 1) / 99, fill: zoneFill, ink: luma(avg) < 130 ? "light" : "dark",
    value: mode !== "off" && MODE_NAMES[mode] ? `${MODE_NAMES[mode]} · ${st.backBrightness}%` : `${st.backBrightness}%`,
    glyph: st.backOn ? "bulb" : "bulbslash",
  });
  back.el.classList.add("zones");
  back.el.hidden = !st.hasBack;
  tiles.classList.toggle("one", !st.hasBack);
  temps.forEach((b, i) => b.setAttribute("aria-pressed", String(st!.frontOn && Math.abs(st!.temperature - TEMPS[i]) <= 100)));
  const any = st.frontOn || st.backOn;
  if (any) wasOn = { front: st.frontOn, back: st.backOn };
  const label = any ? (st.hasBack ? "Turn Off All Lights" : "Turn Off") : "Turn On";
  power.title = label;
  power.setAttribute("aria-label", label);
  power.classList.toggle("on", any);
  paintSub();
}

function paintSub() {
  if (!st?.connected) { sub.textContent = "No light connected"; return; }
  const link = st.model.includes("Bluetooth") ? "Bluetooth" : "USB";
  const count = st.lights > 1 ? `${st.lights} lights` : "";
  sub.textContent = [st.frontOn || st.backOn ? "On" : "Off", count, link].filter(Boolean).join(" · ");
}

function render(next: State) {
  const keep = st;
  st = { ...next };
  st.brightness = clamp(st.brightness || 30, 30, 400);
  st.temperature = clamp(st.temperature || 4400, 2700, 6500);
  st.backBrightness = clamp(st.backBrightness || 1, 1, 100);
  if (keep) {
    if (!fresh("front")) st.frontOn = keep.frontOn;
    if (!fresh("bright")) st.brightness = keep.brightness;
    if (!fresh("temp")) st.temperature = keep.temperature;
    if (!fresh("backOn")) st.backOn = keep.backOn;
    if (!fresh("backB")) st.backBrightness = keep.backBrightness;
    if (!fresh("zones") && mode === "off") st.zones = keep.zones;
  }
  title.textContent = st.connected ? (st.model || "Litra Beam").replace(" (Bluetooth)", "") : "Glint";
  lights.hidden = presetGrid.hidden = !st.connected;
  power.hidden = !st.connected;
  empty.hidden = st.connected;
  // a preset stays lit only while the lights still show it (the main window, Adaptive or the
  // camera may have changed them since)
  const p = presets.find((q) => q.id === activeId);
  if (p && (p.frontOn !== st.frontOn || (st.frontOn && (p.brightness !== st.brightness || p.temperature !== st.temperature)))) {
    activeId = null;
    paintPresets();
  }
  paintLights();
  paintSub();
  fit();
}

// ---------------------------------------------------------------- fit the window to the page
// Measured right after each repaint, not only by the observer: a hidden page gets no
// rendering updates, so the observer alone would leave the first open at the wrong height.
let lastH = 0;
function fit() {
  const hgt = Math.ceil(app.getBoundingClientRect().height);
  if (hgt && hgt !== lastH) { lastH = hgt; void call("popover_fit", { height: hgt }); }
}
new ResizeObserver(fit).observe(app);

// ---------------------------------------------------------------- boot
const boot = (window as { __BOOT__?: { state: State; presets: Preset[]; adaptive: AdaptiveView } }).__BOOT__;
if (boot) {
  presets = boot.presets;
  av = boot.adaptive;
  paintPresets();
  paintAuto();
  render(boot.state);
  fit();
}
(async () => {
  await Promise.all([
    on<State>("state", render),
    on<AdaptiveView>("adaptive", (v) => { av = v; paintAuto(); }),
    on<Preset[]>("presets", (p) => { presets = p; paintPresets(); }),
    on<string>("back-mode", (m) => { mode = m; paintLights(); }),
  ]);
  const [s0, p0, a0, m0] = await Promise.all([call<State>("get_state"), call<Preset[]>("list_presets"), call<AdaptiveView>("get_adaptive"), call<string>("get_back_mode")]);
  mode = m0 ?? "off";
  if (p0) { presets = p0; paintPresets(); }
  if (a0) { av = a0; paintAuto(); }
  if (s0) render(s0);
  fit();
})();

// Escape closes the panel, as it closes a menu. No web context menu.
window.addEventListener("keydown", (e) => { if (e.key === "Escape") void call("popover_close"); });
window.addEventListener("contextmenu", (e) => e.preventDefault());
