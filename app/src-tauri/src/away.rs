//! Off when the desk is empty: the lights go off once the display has slept for a moment and
//! come back on when it wakes. Display sleep, not an idle timer, is the cue: macOS already
//! keeps the display awake through a film or a call with no keyboard input, and an idle
//! timer would switch the bias light off halfway through one.
//!
//! Only what this module turned off comes back on. Any change by hand while away (the same
//! hand changes that hand a call back to the user) means nothing is switched back on.
use crate::camera;
use crate::device::{self, Shared};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Away {
    pub enabled: bool,
}

const POLL: Duration = Duration::from_secs(2);
/// A display that wakes for a notification and sleeps again must not flash the lights.
const LEAVE_AFTER: Duration = Duration::from_secs(10);

pub fn settings(app: &AppHandle) -> Away {
    app.state::<Shared>().store.lock().unwrap().cfg.away
}

#[tauri::command]
pub fn get_away(app: AppHandle) -> Away {
    settings(&app)
}

#[tauri::command]
pub fn set_away(app: AppHandle, settings: Away) {
    let sh = app.state::<Shared>();
    sh.store.lock().unwrap().cfg.away = settings;
    let _ = sh.save_tx.send(());
    let _ = app.emit("away", settings);
}

/// What going away switched off, and the hand-change count at the time.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Left {
    front: bool,
    back: bool,
    gen: u64,
}

/// Set while the lights are off for an empty desk. Adaptive writes nothing meanwhile.
static LEFT: Mutex<Option<Left>> = Mutex::new(None);

/// The desk is empty and the lights are off for it.
pub fn gone() -> bool {
    LEFT.lock().unwrap().is_some()
}

/// One step of the away logic: what to do given how long the desk has looked empty, whether
/// the display is awake, and whether the lights are off for it.
#[derive(Debug, PartialEq)]
enum Step {
    Stay,
    Leave,
    Return(Left),
}

fn decide(gone_for: Option<Duration>, awake: bool, left: Option<Left>) -> Step {
    match left {
        None if gone_for.is_some_and(|d| d >= LEAVE_AFTER) => Step::Leave,
        Some(l) if awake => Step::Return(l),
        _ => Step::Stay,
    }
}

/// A light that reconnects slowly after a wake (Bluetooth, a hub that powered down) gets this
/// long to come back before it is left as it is.
const RETURN_FOR: Duration = Duration::from_secs(60);

pub fn spawn(app: AppHandle) {
    std::thread::spawn(move || {
        let mut since: Option<Instant> = None;
        let mut woke: Option<Instant> = None;
        loop {
            std::thread::sleep(POLL);
            if !settings(&app).enabled {
                // switched off while away: the lights stay as they are, theirs now
                since = None;
                *LEFT.lock().unwrap() = None;
                continue;
            }
            let asleep = display_asleep();
            // a call with the display asleep (audio only, lid half shut) still counts as here
            let gone = asleep && !camera::busy();
            since = if gone { since.or(Some(Instant::now())) } else { None };
            woke = if asleep { None } else { woke.or(Some(Instant::now())) };
            let left = *LEFT.lock().unwrap();
            match decide(since.map(|t| t.elapsed()), !asleep, left) {
                Step::Stay => {}
                Step::Leave => *LEFT.lock().unwrap() = leave(&app),
                Step::Return(l) => {
                    let back = come_back(&app, l);
                    let late = woke.is_some_and(|t| t.elapsed() >= RETURN_FOR);
                    if back || late {
                        *LEFT.lock().unwrap() = None;
                    }
                    if !back && late {
                        crate::notice(&app, "Off when away: the light did not come back on.".into());
                    }
                }
            }
        }
    });
}

/// Switch off whatever is on, and say what was. None when no light is connected, so the next
/// poll tries again; otherwise Some, even with nothing on, so the lights are looked at once per
/// sleep and not again until a wake.
fn leave(app: &AppHandle) -> Option<Left> {
    let gen = camera::generation();
    let snap = app.state::<Shared>().snap.lock().unwrap().clone();
    if !snap.connected {
        return None;
    }
    let mut l = Left { front: snap.front_on, back: snap.has_back && snap.back_on, gen };
    // each light is tried on its own: one failed write must not keep the other on all night
    if l.back && device::run(app, |l| l.set_back_on(false), |s| s.back_on = false).is_err() {
        l.back = false;
    }
    if l.front && device::run(app, |l| l.set_on(false), |s| s.front_on = false).is_err() {
        l.front = false;
    }
    eprintln!("[away] display asleep: front {} back {} off", l.front, l.back);
    Some(l)
}

/// Turn back on what going away turned off. False when it should be tried again: the light
/// has not reconnected yet, or a write failed.
fn come_back(app: &AppHandle, l: Left) -> bool {
    // someone changed the lights meanwhile, or nothing was switched off: leave them as they are
    if camera::generation() != l.gen || !(l.front || l.back) {
        return true;
    }
    let snap = app.state::<Shared>().snap.lock().unwrap().clone();
    if !snap.connected {
        return false;
    }
    // A call started on the way back and owns the lights now: make sure its restore ends
    // with them on, as they were before the desk emptied.
    if camera::holding() {
        camera::owe_power(l.front, l.back);
    }
    eprintln!("[away] display awake: front {} back {} on", l.front, l.back);
    let back = !l.back || snap.back_on || device::run(app, |l| l.set_back_on(true), |s| s.back_on = true).is_ok();
    let front = !l.front || snap.front_on || device::run(app, |l| l.set_on(true), |s| s.front_on = true).is_ok();
    back && front
}

#[cfg(target_os = "macos")]
fn display_asleep() -> bool {
    use objc2_core_graphics::{CGDisplayIsAsleep, CGMainDisplayID};
    CGDisplayIsAsleep(CGMainDisplayID())
}

#[cfg(not(target_os = "macos"))]
fn display_asleep() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: Left = Left { front: true, back: false, gen: 3 };

    #[test]
    fn leaves_only_after_the_display_has_slept_a_while() {
        assert_eq!(decide(Some(Duration::from_secs(3)), false, None), Step::Stay);
        assert_eq!(decide(Some(LEAVE_AFTER), false, None), Step::Leave);
        assert_eq!(decide(None, true, None), Step::Stay);
    }

    #[test]
    fn comes_back_on_wake_even_with_a_camera_on_and_never_leaves_twice() {
        // a camera started while away: not "gone", but the display is awake, so come back
        assert_eq!(decide(None, true, Some(L)), Step::Return(L));
        assert_eq!(decide(None, false, Some(L)), Step::Stay);
        assert_eq!(decide(Some(Duration::from_secs(600)), false, Some(L)), Step::Stay);
    }

    #[test]
    fn older_configs_keep_it_off() {
        let a: Away = serde_json::from_str("{}").unwrap();
        assert!(!a.enabled);
    }
}
