//! Lights on with the camera: the front light (and, if asked, the back light) comes on when
//! any camera starts and goes off once the last one stops. Camera state comes from
//! CoreMediaIO's "running somewhere" flag, which needs no camera permission and never sees a
//! frame.
//!
//! Only what this module turned on is turned off again. A light that was already on stays on,
//! and any power change by hand during the call hands the light back to the user.
use crate::device::{self, Shared};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Camera {
    pub enabled: bool,
    /// The back light comes on and off with the front one.
    pub back: bool,
}

impl Default for Camera {
    fn default() -> Self {
        Camera { enabled: false, back: true }
    }
}

/// A camera opening fires a burst of start/stop changes; act only once it has held this long.
const ON_AFTER: Duration = Duration::from_millis(1500);
/// Apps close and reopen the camera when switching devices or rooms; wait before going dark.
const OFF_AFTER: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_secs(1);

/// What this module turned on and will turn off again when the cameras stop, and a count of
/// hand changes so a write racing one can tell it lost.
#[derive(Default, Clone, Copy)]
struct Owned {
    front: bool,
    back: bool,
    gen: u64,
}

static OWNED: Mutex<Owned> = Mutex::new(Owned { front: false, back: false, gen: 0 });

/// The user changed a light's power by hand (window, menu bar, preset): it is theirs now.
pub fn manual() {
    let mut o = OWNED.lock().unwrap();
    *o = Owned { gen: o.gen + 1, ..Owned::default() };
}

pub fn settings(app: &AppHandle) -> Camera {
    app.state::<Shared>().store.lock().unwrap().cfg.camera
}

pub fn set_settings(app: &AppHandle, c: Camera) {
    let sh = app.state::<Shared>();
    sh.store.lock().unwrap().cfg.camera = c;
    let _ = sh.save_tx.send(());
    // Turning the option off mid-call leaves the lights as they are.
    if !c.enabled {
        manual();
    }
    let _ = app.emit("camera", c);
    crate::tray::refresh(app);
}

pub fn toggle(app: &AppHandle) {
    let c = settings(app);
    set_settings(app, Camera { enabled: !c.enabled, ..c });
}

#[tauri::command]
pub fn get_camera(app: AppHandle) -> Camera {
    settings(&app)
}

#[tauri::command]
pub fn set_camera(app: AppHandle, settings: Camera) {
    set_settings(&app, settings);
}

/// Debounces the raw camera flag: `settled` changes only after `raw` has held for the delay.
struct Debounce {
    settled: bool,
    raw: bool,
    since: Instant,
}

impl Debounce {
    /// Starts settled on `raw`: a camera already running counts as running, with no edge.
    fn new(raw: bool, now: Instant) -> Self {
        Debounce { settled: raw, raw, since: now }
    }

    /// Feed one reading; returns the new settled value when it changes.
    fn feed(&mut self, raw: bool, now: Instant) -> Option<bool> {
        if raw != self.raw {
            self.raw = raw;
            self.since = now;
        }
        let wait = if raw { ON_AFTER } else { OFF_AFTER };
        (self.raw != self.settled && now.duration_since(self.since) >= wait).then(|| {
            self.settled = self.raw;
            self.settled
        })
    }
}

pub fn spawn(app: AppHandle) {
    std::thread::spawn(move || {
        // Starting Glint mid-call never flips the lights: only the next start counts.
        let mut d = Debounce::new(in_use(), Instant::now());
        // A call started while no light was connected (lid opened straight into a meeting, the
        // Bluetooth link still coming back): keep trying until the light shows up or it ends.
        let mut pending = false;
        loop {
            std::thread::sleep(POLL);
            let cfg = settings(&app);
            if !cfg.enabled {
                // Track the cameras anyway, so switching the option on mid-call waits for the next call.
                d = Debounce::new(in_use(), Instant::now());
                pending = false;
                continue;
            }
            match d.feed(in_use(), Instant::now()) {
                Some(true) => pending = true,
                Some(false) => {
                    pending = false;
                    stopped(&app);
                }
                None => {}
            }
            if pending {
                pending = !started(&app, cfg);
            }
        }
    });
}

/// Switch the front or back light; false (after telling the user) if the write failed.
fn power(app: &AppHandle, back: bool, on: bool) -> bool {
    let r = if back {
        device::run(app, move |l| l.set_back_on(on), move |s| s.back_on = on)
    } else {
        device::run(app, move |l| l.set_on(on), move |s| s.front_on = on)
    };
    r.map_err(|e| crate::notice(app, format!("Turn on with camera: {e}"))).is_ok()
}

/// Returns false when no light was connected, so the caller tries again.
fn started(app: &AppHandle, cfg: Camera) -> bool {
    let gen = OWNED.lock().unwrap().gen;
    let snap = app.state::<Shared>().snap.lock().unwrap().clone();
    if !snap.connected {
        return false;
    }
    let front = !snap.front_on && power(app, false, true);
    let back = cfg.back && snap.has_back && !snap.back_on && power(app, true, true);
    eprintln!("[camera] in use: front {front} back {back}");
    let mut o = OWNED.lock().unwrap();
    // A hand change landed while the lights were switching: the user's choice wins.
    if o.gen == gen {
        *o = Owned { front, back, gen };
    }
    true
}

fn stopped(app: &AppHandle) {
    let owned = {
        let mut o = OWNED.lock().unwrap();
        let gen = o.gen;
        std::mem::replace(&mut *o, Owned { gen, ..Owned::default() })
    };
    let snap = app.state::<Shared>().snap.lock().unwrap().clone();
    eprintln!("[camera] stopped: front {} back {}", owned.front, owned.back);
    // A light that dropped off mid-call is left alone when it comes back: never guess.
    if !snap.connected {
        return;
    }
    if owned.front && snap.front_on {
        power(app, false, false);
    }
    if owned.back && snap.back_on {
        power(app, true, false);
    }
}

/// Whether any camera on this Mac is in use by any app.
#[cfg(target_os = "macos")]
fn in_use() -> bool {
    use objc2_core_media_io::{
        kCMIODevicePropertyDeviceIsRunningSomewhere, kCMIOHardwarePropertyDevices, kCMIOObjectPropertyElementMain,
        kCMIOObjectPropertyScopeGlobal, kCMIOObjectSystemObject, CMIOObjectGetPropertyData, CMIOObjectGetPropertyDataSize,
        CMIOObjectID, CMIOObjectPropertyAddress,
    };
    use std::ffi::c_void;
    use std::ptr;
    let addr = |sel| CMIOObjectPropertyAddress { mSelector: sel, mScope: kCMIOObjectPropertyScopeGlobal, mElement: kCMIOObjectPropertyElementMain };
    let devices = addr(kCMIOHardwarePropertyDevices);
    let running = addr(kCMIODevicePropertyDeviceIsRunningSomewhere);
    let id_size = size_of::<CMIOObjectID>() as u32;
    // SAFETY: every pointer is to a live local whose size is passed alongside it.
    unsafe {
        let mut size = 0u32;
        if CMIOObjectGetPropertyDataSize(kCMIOObjectSystemObject, &devices, 0, ptr::null(), &mut size) != 0 {
            return false;
        }
        let mut ids: Vec<CMIOObjectID> = vec![0; (size / id_size) as usize];
        let mut used = 0u32;
        if CMIOObjectGetPropertyData(kCMIOObjectSystemObject, &devices, 0, ptr::null(), size, &mut used, ids.as_mut_ptr().cast::<c_void>()) != 0 {
            return false;
        }
        ids.truncate((used / id_size) as usize);
        ids.into_iter().any(|id| {
            let mut on = 0u32;
            let mut used = 0u32;
            CMIOObjectGetPropertyData(id, &running, 0, ptr::null(), size_of::<u32>() as u32, &mut used, ptr::from_mut(&mut on).cast::<c_void>()) == 0 && on != 0
        })
    }
}

#[cfg(not(target_os = "macos"))]
fn in_use() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn a_flicker_shorter_than_the_delay_changes_nothing() {
        let t0 = Instant::now();
        let mut d = Debounce::new(false, t0);
        assert_eq!(d.feed(true, at(t0, 0)), None);
        assert_eq!(d.feed(false, at(t0, 500)), None);
        assert_eq!(d.feed(false, at(t0, 5000)), None);
    }

    #[test]
    fn on_after_a_short_hold_off_after_a_longer_one() {
        let t0 = Instant::now();
        let mut d = Debounce::new(false, t0);
        assert_eq!(d.feed(true, at(t0, 0)), None);
        assert_eq!(d.feed(true, at(t0, 1000)), None);
        assert_eq!(d.feed(true, at(t0, 1500)), Some(true));
        assert_eq!(d.feed(true, at(t0, 2500)), None, "reports a change once");
        assert_eq!(d.feed(false, at(t0, 3000)), None);
        assert_eq!(d.feed(false, at(t0, 5000)), None, "a camera switch inside 3 s keeps the light");
        assert_eq!(d.feed(false, at(t0, 6000)), Some(false));
    }

    #[test]
    fn camera_reopened_before_the_off_delay_keeps_the_light_on() {
        let t0 = Instant::now();
        let mut d = Debounce::new(true, t0);
        assert_eq!(d.feed(false, at(t0, 0)), None);
        assert_eq!(d.feed(true, at(t0, 2000)), None);
        assert_eq!(d.feed(true, at(t0, 9000)), None);
    }

    #[test]
    fn settings_from_an_older_config_default_to_off() {
        let c: Camera = serde_json::from_str("{}").unwrap();
        assert_eq!(c, Camera::default());
        assert!(!c.enabled && c.back);
    }
}
