import { call, msg, setHotkey, type HotkeyName, type Hotkeys } from "./api";
import { h } from "./dom";
import { row, setPressed } from "./ui";

const KEYS: Record<string, string> = {
  ArrowUp: "↑", ArrowDown: "↓", ArrowLeft: "←", ArrowRight: "→", Space: "Space",
  Equal: "=", Minus: "-", BracketLeft: "[", BracketRight: "]", Backslash: "\\", Semicolon: ";",
  Quote: "'", Comma: ",", Period: ".", Slash: "/", Backquote: "`",
};
const MODS: [string, string][] = [["Control", "⌃"], ["Alt", "⌥"], ["Shift", "⇧"], ["Super", "⌘"]];

/** "Control+Alt+KeyL" as a Mac menu writes it: "⌃⌥L". */
function shortcutText(keys: string): string {
  const parts = keys.split("+");
  const code = parts.pop() ?? "";
  const key = KEYS[code] ?? code.replace(/^(Key|Digit)/, "");
  return MODS.filter(([m]) => parts.includes(m)).map(([, s]) => s).join("") + key;
}

/** The keys of a keydown in the plugin's format; null while only modifiers are held. */
function keysOf(e: KeyboardEvent): string | null {
  if (/^(Shift|Control|Alt|Meta|OS)(Left|Right)?$|^CapsLock$|^Fn$/.test(e.code)) return null;
  const mods = [e.ctrlKey && "Control", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Super"].filter(Boolean);
  return [...mods, e.code].join("+");
}

const ROWS: [HotkeyName, string][] = [["toggle", "Light on or off"], ["brighter", "Brighter"], ["dimmer", "Dimmer"]];

/** Settings rows for the three shortcuts. Click a button, then type the keys. */
export function createHotkeys() {
  let hk: Hotkeys = {};
  let recording: HotkeyName | null = null;
  // only the row being recorded ever shows one
  let error = "";
  const ui = new Map<HotkeyName, { btn: HTMLButtonElement; hint: HTMLElement }>();

  const paint = () => {
    for (const [name, r] of ui) {
      const rec = recording === name;
      const keys = hk[name];
      r.btn.textContent = rec ? "Type Keys" : keys ? shortcutText(keys) : "Record";
      setPressed(r.btn, rec);
      r.hint.textContent = rec ? error || "Esc cancels, Delete removes it." : "";
      r.hint.hidden = !r.hint.textContent;
    }
  };
  const stop = () => {
    if (!recording) return;
    recording = null;
    error = "";
    void call("pause_hotkeys", { paused: false });
    paint();
  };
  const start = (name: HotkeyName) => {
    error = "";
    if (!recording) void call("pause_hotkeys", { paused: true });
    recording = name;
    paint();
  };
  const save = async (name: HotkeyName, keys: string | null) => {
    try {
      hk = await setHotkey(name, keys);
      stop();
    } catch (e) {
      // stay in recording so the next try is one keystroke away
      error = msg(e);
      paint();
    }
  };

  // Capture phase, ahead of Command-comma and the sheet's own Escape.
  window.addEventListener("keydown", (e) => {
    if (!recording) return;
    e.preventDefault();
    e.stopPropagation();
    const name = recording;
    const plain = !(e.ctrlKey || e.altKey || e.metaKey || e.shiftKey);
    // after this event, so the sheet's cancel (same keystroke) still sees a recording and stays open
    if (e.code === "Escape" && plain) return void setTimeout(stop);
    if ((e.code === "Backspace" || e.code === "Delete") && plain) return void save(name, null);
    const k = keysOf(e);
    if (!k) return;
    // Shift alone only types a capital, so a shortcut needs Command, Control or Option (F-keys excepted)
    if (!/^F\d+$/.test(e.code) && !(e.ctrlKey || e.altKey || e.metaKey)) {
      error = "Hold Command, Control or Option with the key.";
      return paint();
    }
    void save(name, k);
  }, true);
  window.addEventListener("blur", stop);

  const settings = h("div", { class: "group" }, ...ROWS.map(([name, label]) => {
    const btn = h("button", { type: "button", class: "btn small keys", "aria-label": `Shortcut for ${label}`, onClick: () => (recording === name ? stop() : start(name)) }) as HTMLButtonElement;
    const hint = h("small");
    ui.set(name, { btn, hint });
    return row(label, btn, hint);
  }));
  paint();

  return {
    settings,
    stop,
    /** Whether a shortcut is being typed, so Escape belongs to it rather than the sheet. */
    recording: () => recording !== null,
    render(next: Hotkeys) { hk = next; paint(); },
  };
}
