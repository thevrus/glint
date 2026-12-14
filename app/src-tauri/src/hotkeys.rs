//! Keyboard shortcuts that work from any app: on or off, brighter, dimmer. None is set until the
//! user records one, so Glint never takes keys another app wants. They are Carbon hot keys (through
//! the global-shortcut plugin), which need no Accessibility permission, and each runs the same
//! action as its `glint://` link.
use crate::device::Shared;
use crate::link::{self, Action, Power};
use glint_core::value::Value;
use std::collections::BTreeMap;
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

/// One press moves the light this many percentage points of its range (37 lm).
const STEP: i32 = 10;

/// Shortcut name to keys as the plugin writes them, e.g. "brighter" to "Control+Alt+Equal".
pub type Hotkeys = BTreeMap<String, String>;

/// Every shortcut there is: its name, how an error names it, and what it does.
const SLOTS: [(&str, &str); 3] = [("toggle", "Light On or Off"), ("brighter", "Brighter"), ("dimmer", "Dimmer")];

fn action(name: &str) -> (Action, &'static str) {
    match name {
        "brighter" => (Action::Brightness(Value::RelPct(STEP)), "make the light brighter"),
        "dimmer" => (Action::Brightness(Value::RelPct(-STEP)), "dim the light"),
        _ => (Action::Front(Power::Toggle), "switch the light"),
    }
}

/// The saved shortcuts that name a real slot and parse.
fn parsed(hk: &Hotkeys) -> impl Iterator<Item = (&str, Shortcut)> {
    hk.iter().filter(|(n, _)| SLOTS.iter().any(|(s, _)| s == n)).filter_map(|(n, k)| Some((n.as_str(), k.parse().ok()?)))
}

fn settings(app: &AppHandle) -> Hotkeys {
    app.state::<Shared>().store.lock().unwrap().cfg.hotkeys.clone()
}

pub fn plugin() -> tauri::plugin::TauriPlugin<Wry> {
    tauri_plugin_global_shortcut::Builder::<Wry>::new()
        .with_handler(|app, pressed, event| {
            if event.state() != ShortcutState::Pressed {
                return;
            }
            let hk = settings(app);
            let name = parsed(&hk).find(|(_, s)| s.id() == pressed.id()).map(|(n, _)| n);
            if let Some(name) = name {
                let (a, what) = action(name);
                link::act(app, a, what.into());
            }
        })
        .build()
}

/// The saved shortcuts, live: at launch, and whenever a recording ends, however it ends. Each is
/// registered on its own, so one macOS refuses (taken since it was saved) never blocks the others.
pub fn resume(app: &AppHandle) {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    for (name, s) in parsed(&settings(app)) {
        if gs.register(s).is_err() {
            eprintln!("[hotkeys] could not register {name}");
        }
    }
}

#[tauri::command]
pub fn get_hotkeys(app: AppHandle) -> Hotkeys {
    settings(&app)
}

/// Record (`keys`) or clear (`None`) the shortcut for `name`. On failure nothing changes. The
/// window calls this while recording, with the shortcuts paused, and resumes them once it stops.
#[tauri::command]
pub fn set_hotkey(app: AppHandle, name: String, keys: Option<String>) -> Result<Hotkeys, String> {
    if !SLOTS.iter().any(|(n, _)| *n == name) {
        return Err("Unknown shortcut.".into());
    }
    let mut hk = settings(&app);
    match keys {
        Some(k) => {
            let s: Shortcut = k.parse().map_err(|_| "Glint can't use that key.".to_string())?;
            if let Some((other, _)) = parsed(&hk).find(|(n, o)| *n != name && o.id() == s.id()) {
                let label = SLOTS.iter().find(|(n, _)| *n == other).map_or(other, |(_, l)| l);
                return Err(format!("That shortcut already runs {label}."));
            }
            // trying it is the only way to learn whether macOS will hand the keys over
            let gs = app.global_shortcut();
            let _ = gs.unregister(s);
            gs.register(s).map_err(|_| "macOS would not give Glint that shortcut. Try another.".to_string())?;
            let _ = gs.unregister(s);
            hk.insert(name, k);
        }
        None => {
            hk.remove(&name);
        }
    }
    let sh = app.state::<Shared>();
    sh.store.lock().unwrap().cfg.hotkeys = hk.clone();
    let _ = sh.save_tx.send(());
    Ok(hk)
}

/// While the window records a shortcut, the current ones step aside so the keys reach it.
#[tauri::command]
pub fn pause_hotkeys(app: AppHandle, paused: bool) {
    if paused {
        let _ = app.global_shortcut().unregister_all();
    } else {
        resume(&app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_format_the_window_records_parses() {
        for k in ["Control+Alt+KeyL", "Shift+Super+ArrowUp", "Alt+Equal", "Control+Minus", "F5"] {
            assert!(k.parse::<Shortcut>().is_ok(), "{k}");
        }
        assert!("Control+Alt".parse::<Shortcut>().is_err());
    }

    #[test]
    fn only_known_slots_count() {
        let hk: Hotkeys = serde_json::from_str(r#"{"brighter":"Alt+Equal","later":"Alt+KeyX","dimmer":"nonsense"}"#).unwrap();
        assert_eq!(parsed(&hk).map(|(n, _)| n).collect::<Vec<_>>(), ["brighter"]);
    }
}
