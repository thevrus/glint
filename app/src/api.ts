import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface State {
  connected: boolean;
  model: string;
  /** How many lights are connected; every one gets each command. */
  lights: number;
  hasBack: boolean;
  frontOn: boolean;
  brightness: number;
  temperature: number;
  backOn: boolean;
  backBrightness: number;
  zones: string[];
  error: string | null;
}

export interface Preset {
  id: string;
  name: string;
  builtin: boolean;
  /** A built-in the user has changed; deleting it brings the original back. */
  edited: boolean;
  icon: string;
  frontOn: boolean;
  brightness: number;
  temperature: number;
  backOn: boolean;
  backBrightness: number;
  zones: string[];
}

export interface AdaptiveSettings {
  enabled: boolean;
  mode: "sun" | "fixed";
  lat: number | null;
  lon: number | null;
  sunriseMin: number;
  sunsetMin: number;
  dayTemp: number;
  nightTemp: number;
  dayBrightness: number;
  nightBrightness: number;
  rampMin: number;
  includeBack: boolean;
  backDay: number;
  backNight: number;
  turnOn: boolean;
  pauseMode: "nextTransition" | "oneHour" | "tomorrow";
}

export interface AdaptiveView {
  settings: AdaptiveSettings;
  status: string;
  next: string;
  pausedText: string | null;
  targetTemp: number;
  targetBrightness: number;
  targetBack: number;
  nowMin: number;
  sunrise: number;
  sunset: number;
  fallback: boolean;
  curve: [number, number, number][];
}

/** Lights on with the camera. */
export interface CameraSettings {
  enabled: boolean;
  /** The back light comes on and goes off with the front one. */
  back: boolean;
  /** Ease into the Video Call preset, and back to the old look when the call ends. */
  scene: boolean;
  /** The back light turns red across every zone while a camera is on. */
  onAir: boolean;
}

export type HotkeyName = "toggle" | "brighter" | "dimmer";
/** Recorded shortcuts by name, as the backend stores them: "Control+Alt+KeyL". */
export type Hotkeys = Partial<Record<HotkeyName, string>>;

/** Lights off while the display sleeps, back on when it wakes. */
export interface AwaySettings {
  enabled: boolean;
}

/** Open at Login, as macOS reports it. */
export type LoginStatus = "on" | "off" | "needsApproval";

export interface UpdateView {
  label: string;
  enabled: boolean;
  auto: boolean;
  /** The running version. */
  version: string;
  phase: "idle" | "checking" | "upToDate" | "available" | "installing" | "failed";
  /** The version on offer, while one is available or installing. */
  next: string | null;
  notes: string;
  downloaded: number;
  total: number | null;
}

let onError: (m: string) => void = () => {};
export const setErrorHandler = (f: (m: string) => void) => (onError = f);

export const msg = (e: unknown): string => (typeof e === "string" ? e : e instanceof Error ? e.message : String(e));

/** Fire a command; failures are shown, never swallowed. */
export async function call<T = void>(cmd: string, args?: Record<string, unknown>): Promise<T | undefined> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    onError(msg(e));
    return undefined;
  }
}

/** Last value wins. At most one write in flight, at least `gap` ms between write starts. */
export function throttled<T>(fn: (v: T) => Promise<unknown>, gap = 60): (v: T) => void {
  let pending: { v: T } | null = null;
  let busy = false;
  let last = 0;
  const pump = async () => {
    if (busy) return;
    busy = true;
    while (pending) {
      const wait = last + gap - performance.now();
      if (wait > 0) await new Promise((r) => setTimeout(r, wait));
      const { v } = pending;
      pending = null;
      last = performance.now();
      await fn(v);
    }
    busy = false;
  };
  return (v: T) => {
    pending = { v };
    void pump();
  };
}

/** Unlike `call`, the error comes back to the caller, which shows it beside the shortcut. */
export const setHotkey = (name: HotkeyName, keys: string | null) => invoke<Hotkeys>("set_hotkey", { name, keys });

export const on = <T>(name: string, f: (p: T) => void) => listen<T>(name, (e) => f(e.payload));
