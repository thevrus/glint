//! Lights on with the camera: the front light (and, if asked, the back light) comes on when
//! any camera starts and goes off once the last one stops. Camera state comes from
//! CoreMediaIO's "running somewhere" flag, which needs no camera permission and never sees a
//! frame.
//!
//! With the call look on, the front light also eases into the Video Call preset's brightness
//! and temperature, and with the on-air wall the back light turns one colour, so someone
//! walking in can see a call is on.
//!
//! When the cameras stop, the lights go back to exactly what they showed before: a light
//! that was already on stays on, at its old values. Any change by hand during the call hands
//! the lights back to the user, and nothing is put back.
use crate::device::{self, Shared};
use crate::screen;
use crate::store::{numbered, snap_temp, zones_or_default, Preset, ZONES};
use glint_core::Light;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Camera {
    pub enabled: bool,
    /// The back light comes on and off with the front one.
    pub back: bool,
    /// Take brightness and temperature (and, with `back`, the back light) from the Video Call preset.
    /// On for new installs; a config from before it existed keeps the old power-only behaviour.
    #[serde(default)]
    pub scene: bool,
    /// The back light shows `ON_AIR` across every zone while a camera is on.
    pub on_air: bool,
}

impl Default for Camera {
    fn default() -> Self {
        Camera { enabled: false, back: true, scene: true, on_air: false }
    }
}

/// The preset whose look a call takes. Editing it in the window edits the call look.
const CALL: &str = "call";
/// A warm red: reads as "on air" from across the room without glaring on a white wall.
const ON_AIR: &str = "#ff2a14";
/// A change of brightness or temperature on a light that stays on is spread over this long,
/// so a camera's auto-exposure follows it instead of hunting.
const EASE: Duration = Duration::from_millis(1000);
const EASE_STEPS: u32 = 10;

/// A camera opening fires a burst of start/stop changes; act only once it has held this long.
const ON_AFTER: Duration = Duration::from_millis(1500);
/// Apps close and reopen the camera when switching devices or rooms; wait before going dark.
const OFF_AFTER: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_secs(1);

/// What to put back when the cameras stop.
struct Restore {
    /// The lights as they were, with the user's own zone colours (not a Match Screen frame).
    look: Preset,
    /// What the call put up. Only the values that differ from `look` are put back.
    target: Preset,
    /// A back-light mode the call stopped, started again afterwards.
    mode: Option<screen::Mode>,
}

/// The lights this module changed, and a count of hand changes so a write racing one can
/// tell it lost.
struct Owned {
    restore: Option<Restore>,
    gen: u64,
}

static OWNED: Mutex<Owned> = Mutex::new(Owned { restore: None, gen: 0 });

/// The user changed a light by hand (window, menu bar, preset, back-light mode): it is theirs now.
pub fn manual() {
    let mut o = OWNED.lock().unwrap();
    o.gen += 1;
    o.restore = None;
}

/// The call changed the lights: Adaptive leaves them alone until they are put back, so it
/// neither walks the light off the call look nor paints over the on-air wall.
pub fn holding() -> bool {
    OWNED.lock().unwrap().restore.is_some()
}

/// The lights were on before a call that started with them off for an empty desk: the end of
/// the call leaves them on.
pub fn owe_power(front: bool, back: bool) {
    if let Some(r) = OWNED.lock().unwrap().restore.as_mut() {
        r.look.front_on |= front;
        r.look.back_on |= back;
    }
}

pub fn generation() -> u64 {
    OWNED.lock().unwrap().gen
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

/// The camera loop's latest reading, for Away, so the cameras are enumerated once a second
/// and not twice.
static IN_USE: AtomicBool = AtomicBool::new(false);

/// Whether a camera was in use at the last poll (about a second ago).
pub fn busy() -> bool {
    IN_USE.load(Ordering::Relaxed)
}

fn poll_in_use() -> bool {
    let v = in_use();
    IN_USE.store(v, Ordering::Relaxed);
    v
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
                d = Debounce::new(poll_in_use(), Instant::now());
                pending = false;
                continue;
            }
            match d.feed(poll_in_use(), Instant::now()) {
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

/// The look for a call, starting from what the lights show now (`b`). Pure, so it is tested
/// on its own.
fn call_look(b: &Preset, call: Option<&Preset>, cfg: Camera, has_back: bool) -> Preset {
    let mut t = b.clone();
    t.front_on = true;
    let call = call.filter(|_| cfg.scene);
    if let Some(c) = call {
        t.brightness = c.brightness;
        t.temperature = c.temperature;
    }
    if has_back {
        if cfg.back {
            t.back_on = true;
            if let Some(c) = call {
                t.back_brightness = c.back_brightness;
                t.zones = c.zones.clone();
            }
        }
        if cfg.on_air {
            t.back_on = true;
            t.zones = vec![ON_AIR.to_string(); ZONES];
        }
    }
    t
}

/// The lights as they are now. `zones` stands in for the snapshot's while a back-light mode
/// has put one of its frames there.
fn current(app: &AppHandle, zones: Option<Vec<String>>) -> (device::Snapshot, Preset) {
    let snap = app.state::<Shared>().snap.lock().unwrap().clone();
    let mut p = device::preset_of(&snap);
    if let Some(z) = zones {
        p.zones = zones_or_default(z);
    }
    (snap, p)
}

/// Bring one light from `from` to `to`, writing only what differs. Whatever goes off goes off
/// first and whatever comes on comes on last, as in `device::apply_to`.
fn transition(l: &Light, from: &Preset, to: &Preset, zones: bool) -> glint_core::Result<()> {
    let back = l.info.has_back;
    if from.front_on && !to.front_on {
        l.set_on(false)?;
    }
    if back && from.back_on && !to.back_on {
        l.set_back_on(false)?;
    }
    if from.brightness != to.brightness {
        l.set_brightness(to.brightness)?;
    }
    if from.temperature != to.temperature {
        l.set_temperature(to.temperature)?;
    }
    if back {
        if from.back_brightness != to.back_brightness {
            l.set_back_brightness(to.back_brightness)?;
        }
        if zones || from.zones != to.zones {
            l.set_back_zones(&numbered(&to.zones))?;
            // committing colours can wake the strip
            if !to.back_on {
                l.set_back_on(false)?;
            }
        }
        if !from.back_on && to.back_on {
            l.set_back_on(true)?;
        }
    }
    if !from.front_on && to.front_on {
        l.set_on(true)?;
    }
    Ok(())
}

/// Ease the brightness and temperature of a front light that stays on from `from` towards
/// `to`, stopping short of the last step (the final write makes it). False when a hand change
/// landed meanwhile: the user's choice wins, so it stops there.
fn ease(app: &AppHandle, gen: u64, from: &Preset, to: &Preset) -> bool {
    if !from.front_on || !to.front_on {
        return generation() == gen;
    }
    // what the light holds, so a step that rounds to the same value is not sent again
    let (mut b, mut k) = (from.brightness, from.temperature);
    for i in 1..EASE_STEPS {
        let t = i as f32 / EASE_STEPS as f32;
        let lerp = |a: u16, z: u16| (a as f32 + (z as f32 - a as f32) * t).round() as u16;
        let (nb, nk) = (lerp(from.brightness, to.brightness), snap_temp(lerp(from.temperature, to.temperature)));
        std::thread::sleep(EASE / EASE_STEPS);
        if generation() != gen {
            return false;
        }
        if (nb, nk) == (b, k) {
            continue;
        }
        let (wb, wk) = (nb != b, nk != k);
        // a failed step is not fatal: the final write reports it
        let r = device::exec(app, move |l| {
            if wb {
                l.set_brightness(nb)?;
            }
            if wk {
                l.set_temperature(nk)?;
            }
            Ok(())
        });
        if r.is_err() {
            break;
        }
        (b, k) = (nb, nk);
    }
    generation() == gen
}

/// The final write from `from` to `to`; `zones` forces the zone colours out even if they
/// look unchanged. False (after telling the user) if it failed.
fn write(app: &AppHandle, from: &Preset, to: &Preset, zones: bool) -> bool {
    let (f, t) = (from.clone(), to.clone());
    // a running mode keeps its own frame in the snapshot when the zones are not ours to set
    let set_zones = zones || from.zones != to.zones;
    let r = device::run(app, move |l| transition(l, &f, &t, zones), |s| device::show_preset(s, to, set_zones));
    r.map_err(|e| crate::notice(app, format!("Turn on with camera: {e}"))).is_ok()
}

/// What to put back when the call ends: only what the call changed (`look` to `target`), on
/// top of what the lights show `now`. Anything else that moved meanwhile stays.
fn put_back(now: &Preset, before: &Preset, target: &Preset) -> Preset {
    let mut p = now.clone();
    macro_rules! back {
        ($($f:ident),*) => { $( if target.$f != before.$f { p.$f = before.$f.clone(); } )* };
    }
    back!(front_on, brightness, temperature, back_on, back_brightness, zones);
    p
}

/// Returns false when no light was connected, so the caller tries again.
fn started(app: &AppHandle, cfg: Camera) -> bool {
    let gen = generation();
    let running = screen::mode();
    // with a mode running, its saved colours stand for the zones: they are the user's, and
    // they are what a restore puts back
    let (snap, before) = current(app, screen::saved_zones());
    if !snap.connected {
        return false;
    }
    let call = crate::tray::all_presets(app).into_iter().find(|p| p.id == CALL).map(Preset::clamped);
    let look = call_look(&before, call.as_ref(), cfg, snap.has_back);
    if look == before {
        eprintln!("[camera] in use: lights already right");
        return true;
    }
    // A running mode would paint over new zone colours, so it stops, but only once the ease is
    // through: a hand change during the ease then leaves the mode running untouched.
    let stopped = running.filter(|_| snap.has_back && look.zones != before.zones);
    let mut ok = ease(app, gen, &before, &look);
    if ok && stopped.is_some() {
        // stopped without a restore: the zones are written next
        screen::stop(app, false);
    }
    ok = ok && write(app, &before, &look, stopped.is_some());
    eprintln!("[camera] in use: {}", if ok { "call look up" } else { "left to the user" });
    let mut o = OWNED.lock().unwrap();
    if ok && o.gen == gen {
        o.restore = Some(Restore { look: before, target: look, mode: stopped });
    } else if let Some(m) = stopped.filter(|_| !screen::active()) {
        // the mode was stopped and the call look did not go up: give the user their mode back
        drop(o);
        let _ = screen::start(app, m);
    }
    true
}

fn stopped(app: &AppHandle) {
    let Some(r) = OWNED.lock().unwrap().restore.take() else { return };
    let gen = generation();
    let (snap, now) = current(app, screen::saved_zones());
    eprintln!("[camera] stopped: putting the lights back");
    let to = put_back(&now, &r.look, &r.target);
    // Disconnected now: nothing to write to. A light that comes back keeps what it shows.
    if snap.connected && ease(app, gen, &now, &to) && write(app, &now, &to, false) {
        if let Some(m) = r.mode {
            if let Err(e) = screen::start(app, m) {
                crate::notice(app, format!("{}: {e}", m.name()));
            }
        }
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
        let c: Camera = serde_json::from_str(r#"{"enabled":true,"back":false}"#).unwrap();
        assert_eq!(c, Camera { enabled: true, back: false, scene: false, on_air: false }, "an upgrade does not opt in");
        let d = Camera::default();
        assert!(!d.enabled && d.back && d.scene && !d.on_air);
    }

    fn evening() -> Preset {
        crate::store::builtins().into_iter().find(|p| p.id == "evening").unwrap()
    }

    fn call() -> Preset {
        crate::store::builtins().into_iter().find(|p| p.id == CALL).unwrap()
    }

    fn cam(back: bool, scene: bool, on_air: bool) -> Camera {
        Camera { enabled: true, back, scene, on_air }
    }

    #[test]
    fn power_only_keeps_every_value() {
        let b = Preset { front_on: false, back_on: false, ..evening() };
        let t = call_look(&b, Some(&call()), cam(true, false, false), true);
        assert!(t.front_on && t.back_on);
        assert_eq!((t.brightness, t.temperature, &t.zones), (b.brightness, b.temperature, &b.zones));
    }

    #[test]
    fn the_call_look_takes_the_video_call_preset() {
        let (b, c) = (evening(), call());
        let t = call_look(&b, Some(&c), cam(true, true, false), true);
        assert_eq!((t.brightness, t.temperature, t.back_brightness, &t.zones), (c.brightness, c.temperature, c.back_brightness, &c.zones));
        // without "back light too" the back light is not touched
        let t = call_look(&b, Some(&c), cam(false, true, false), true);
        assert_eq!((t.back_on, t.back_brightness, &t.zones), (b.back_on, b.back_brightness, &b.zones));
        assert_eq!(t.brightness, c.brightness);
    }

    #[test]
    fn on_air_paints_every_zone_and_needs_a_back_light() {
        let b = Preset { back_on: false, ..evening() };
        let t = call_look(&b, Some(&call()), cam(false, true, true), true);
        assert!(t.back_on && t.zones.iter().all(|z| z == ON_AIR));
        assert_eq!(t.zones.len(), ZONES);
        let t = call_look(&b, Some(&call()), cam(false, true, true), false);
        assert_eq!((t.back_on, &t.zones), (false, &b.zones));
    }

    #[test]
    fn the_restore_puts_back_only_what_the_call_changed() {
        let before = Preset { front_on: false, ..evening() };
        let target = call_look(&before, Some(&call()), cam(false, false, true), true);
        // meanwhile the brightness was moved (the call did not touch it)
        let now = Preset { brightness: 300, ..target.clone() };
        let p = put_back(&now, &before, &target);
        assert!(!p.front_on);
        assert_eq!((p.brightness, &p.zones, p.back_on), (300, &before.zones, before.back_on));
    }

    #[test]
    fn a_light_already_showing_the_look_needs_nothing() {
        let c = call();
        assert!(call_look(&c, Some(&c), cam(true, true, false), true) == c);
    }
}
