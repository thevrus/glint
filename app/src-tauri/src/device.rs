//! All HID I/O lives on one dedicated thread that owns the HidApi and the Light.
//! Everything else sends it jobs over a channel and waits for the answer, so no UI or
//! command thread ever touches the device directly. The same thread polls for
//! plug/unplug, sleep/wake and out-of-range, and re-discovers with backoff.
use crate::adaptive;
use crate::store::{numbered, zones_or_default, Preset, Store};
use glint_core::{list, Error, HidApi, Light};
use serde::Serialize;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Serialize, Clone, Default, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub connected: bool,
    /// Name of the first light; every other light mirrors it.
    pub model: String,
    /// How many lights are connected. All of them get every command.
    pub lights: usize,
    pub has_back: bool,
    pub front_on: bool,
    pub brightness: u16,
    pub temperature: u16,
    pub back_on: bool,
    pub back_brightness: u8,
    pub zones: Vec<String>,
    /// A real failure other than "no light found" (for example a permission problem).
    pub error: Option<String>,
}

pub struct Dev {
    /// Every connected light, in discovery order. The first one is read for state; the
    /// rest are kept in step with it.
    pub lights: Vec<Light>,
}

impl Dev {
    fn meta(&self) -> Meta {
        Meta {
            model: self.lights.first().map(|l| l.info.name.clone()).unwrap_or_default(),
            has_back: self.lights.iter().any(|l| l.info.has_back),
            lights: self.lights.len(),
        }
    }
}

/// What the snapshot says about the set of lights, refreshed whenever one joins or drops.
#[derive(Clone)]
struct Meta {
    model: String,
    has_back: bool,
    lights: usize,
}

fn apply_meta(s: &mut Snapshot, m: Meta) {
    s.model = m.model;
    s.has_back = m.has_back;
    s.lights = m.lights;
}

pub enum Msg {
    Job(Box<dyn FnOnce(&mut Dev) + Send>),
    Retry,
}

pub struct Shared {
    pub tx: Sender<Msg>,
    pub snap: Mutex<Snapshot>,
    pub store: Mutex<Store>,
    pub adaptive: Mutex<adaptive::Runtime>,
    pub adaptive_wake: Sender<()>,
    /// Asks the saver thread to write the config once changes go quiet.
    pub save_tx: Sender<()>,
}

fn is_link_error(e: &Error) -> bool {
    matches!(e, Error::Hid(_) | Error::Timeout)
}

/// Run `op` on every light, on the device thread. `upd` runs afterwards on the caller to update the cache.
pub fn run<T: Send + 'static>(
    app: &AppHandle,
    op: impl Fn(&Light) -> glint_core::Result<T> + Send + 'static,
    upd: impl FnOnce(&mut Snapshot),
) -> Result<T, String> {
    let v = exec(app, op)?;
    upd(&mut app.state::<Shared>().snap.lock().unwrap());
    publish(app);
    Ok(v)
}

/// What one job did across all the lights.
struct Outcome<T> {
    /// The first light's answer, if it gave one.
    value: Option<T>,
    /// The first error that is neither a lost link nor a missing back light.
    failed: Option<Error>,
    /// A light without a back light was asked for one. Only an error when no light could.
    unsupported: Option<Error>,
    /// Set when a light dropped off: the lights that are left.
    dropped: Option<Meta>,
    had_any: bool,
}

/// Like `run`, but leaves the cache alone and publishes nothing on success (Match Screen and
/// the effects write many times a second and pace their own state events).
///
/// `op` runs on every connected light in turn, so they all stay in step. The answer is the
/// first light's.
pub fn exec<T: Send + 'static>(
    app: &AppHandle,
    op: impl Fn(&Light) -> glint_core::Result<T> + Send + 'static,
) -> Result<T, String> {
    let sh = app.state::<Shared>();
    let (rtx, rrx) = mpsc::channel();
    let job = Msg::Job(Box::new(move |dev: &mut Dev| {
        let mut o = Outcome { value: None, failed: None, unsupported: None, dropped: None, had_any: !dev.lights.is_empty() };
        let before = dev.lights.len();
        // The lead is the first light still connected; one that drops passes the lead on.
        let mut lead_seen = false;
        dev.lights.retain(|l| {
            // The lead refused: nothing else changes, so the lights and the cache still agree.
            if o.failed.is_some() {
                return true;
            }
            match op(l) {
                Err(e) if is_link_error(&e) => false,
                // A light without a back light neither leads nor refuses.
                Err(e @ Error::Unsupported(_)) => {
                    o.unsupported.get_or_insert(e);
                    true
                }
                r => {
                    let lead = !std::mem::replace(&mut lead_seen, true);
                    match r {
                        Ok(v) => {
                            o.value.get_or_insert(v);
                        }
                        // The lead's refusal is the user's error. A later light that refuses
                        // what the lead took (a model with another range) must not undo the
                        // command for all of them: it is logged and left as it is.
                        Err(e) if lead => {
                            o.failed.get_or_insert(e);
                        }
                        Err(e) => eprintln!("[device] {}: {e}", l.info.name),
                    }
                    true
                }
            }
        });
        if dev.lights.len() != before {
            o.dropped = Some(dev.meta());
        }
        let _ = rtx.send(o);
    }));
    sh.tx.send(job).map_err(|_| "Device thread stopped".to_string())?;
    let o = rrx.recv().map_err(|_| "Device thread stopped".to_string())?;
    if !o.had_any {
        return Err("Light not connected.".to_string());
    }
    if let Some(m) = o.dropped {
        // Look again soon: the light that dropped may come back, and if none are left the
        // user sees it at once.
        if m.lights == 0 {
            mark_disconnected(app, None);
            let _ = sh.tx.send(Msg::Retry);
            return Err("Lost contact with the light.".to_string());
        }
        apply_meta(&mut sh.snap.lock().unwrap(), m);
        publish(app);
        let _ = sh.tx.send(Msg::Retry);
    }
    if let Some(e) = o.failed {
        return Err(e.to_string());
    }
    match (o.value, o.unsupported) {
        (Some(v), _) => Ok(v),
        (None, Some(e)) => Err(e.to_string()),
        (None, None) => Err("Lost contact with the light.".to_string()),
    }
}

pub fn mark_disconnected(app: &AppHandle, error: Option<String>) {
    let sh = app.state::<Shared>();
    {
        let mut s = sh.snap.lock().unwrap();
        s.connected = false;
        s.lights = 0;
        s.error = error;
    }
    publish(app);
}

pub fn publish(app: &AppHandle) {
    let sh = app.state::<Shared>();
    let snap = sh.snap.lock().unwrap().clone();
    let _ = app.emit("state", &snap);
    crate::tray::refresh(app);
}

pub fn save_zones(app: &AppHandle, zones: Vec<String>) {
    let sh = app.state::<Shared>();
    // Called on every colour-drag tick: the disk write is debounced on the saver thread.
    sh.store.lock().unwrap().cfg.zones = Some(zones);
    let _ = sh.save_tx.send(());
}

fn read_full(l: &Light, s: &mut Snapshot) -> glint_core::Result<()> {
    s.front_on = l.is_on()?;
    s.brightness = l.brightness()?.clamp(30, 400);
    s.temperature = l.temperature()?.clamp(2700, 6500);
    if l.info.has_back {
        s.back_on = l.back_is_on()?;
        s.back_brightness = l.back_brightness()?.clamp(1, 100);
    }
    Ok(())
}

fn window_open(app: &AppHandle) -> bool {
    // the menu bar panel always exists, hidden; it only counts while it is showing
    app.get_webview_window("main").is_some()
        || app.get_webview_window(crate::popover::LABEL).is_some_and(|w| w.is_visible().unwrap_or(false))
}

fn backoff(misses: u32) -> Duration {
    Duration::from_secs(match misses {
        0..=3 => 2,
        4..=9 => 4,
        _ => 6,
    })
}

pub fn spawn(app: AppHandle, rx: Receiver<Msg>) {
    std::thread::Builder::new()
        .name("device".into())
        .spawn(move || {
            let mut api = loop {
                match glint_core::hid() {
                    Ok(a) => break a,
                    Err(e) => {
                        mark_disconnected(&app, Some(e.to_string()));
                        std::thread::sleep(Duration::from_secs(2));
                    }
                }
            };
            let mut dev = Dev { lights: vec![] };
            let mut misses = 0u32;
            let mut polls = 0u64;
            let mut due = Instant::now();
            let mut last_poll = Instant::now();
            // set by Retry: look for lights on the next poll, not only every third
            let mut force = false;
            loop {
                match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
                    Ok(Msg::Job(j)) => {
                        j(&mut dev);
                        // A job that just ran proves the link; keep the health poll out of
                        // the way of the writes queued behind it (a slider drag).
                        // Not forever, though: Match Screen and the effects write without pause, and
                        // a dropped or newly plugged light must still be found meanwhile.
                        let min = Instant::now() + Duration::from_secs(1);
                        if !dev.lights.is_empty() && due < min && last_poll.elapsed() < Duration::from_secs(6) {
                            due = min;
                        }
                    }
                    Ok(Msg::Retry) => {
                        misses = 0;
                        force = true;
                        due = Instant::now();
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        polls += 1;
                        last_poll = Instant::now();
                        let next = poll(&app, &mut api, &mut dev, &mut misses, polls, std::mem::take(&mut force));
                        due = Instant::now() + next;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .expect("spawn device thread");
}

fn poll(app: &AppHandle, api: &mut HidApi, dev: &mut Dev, misses: &mut u32, polls: u64, force: bool) -> Duration {
    // With no light, look for one every poll. With one, look for more now and then: a second
    // light plugged in or switched on joins within a few polls.
    if (force || dev.lights.is_empty() || polls.is_multiple_of(3)) && discover(app, api, dev, misses) {
        // just read in full; no health check this round
        return backoff(0);
    }
    if dev.lights.is_empty() {
        return backoff(*misses);
    }
    check(app, dev, polls)
}

/// Open every light not yet connected. The first light sets the state; each later one is
/// brought in line with it.
/// True when a light joined.
fn discover(app: &AppHandle, api: &mut HidApi, dev: &mut Dev, misses: &mut u32) -> bool {
    let sh = app.state::<Shared>();
    let _ = api.refresh_devices();
    // Not already open. A lamp open over USB that then pairs over Bluetooth shows up under a
    // new path, and is still the same lamp when it reports its serial.
    let fresh: Vec<_> = list(api)
        .into_iter()
        .filter(|i| !dev.lights.iter().any(|l| l.info.may_be_same_lamp(i)))
        .collect();
    if fresh.is_empty() && dev.lights.is_empty() {
        *misses += 1;
        let changed = {
            let s = sh.snap.lock().unwrap();
            s.connected || s.error.is_some()
        };
        if changed {
            mark_disconnected(app, None);
        }
        return false;
    }
    let mut joined = false;
    let mut failed = None;
    for info in fresh {
        let first = dev.lights.is_empty();
        let r = Light::open(api, &info).and_then(|l| {
            if first {
                take_state(app, &l)?;
            } else {
                follow(app, &l)?;
            }
            Ok(l)
        });
        match r {
            Ok(l) => {
                dev.lights.push(l);
                let mut s = sh.snap.lock().unwrap();
                apply_meta(&mut s, dev.meta());
                s.connected = true;
                s.error = None;
                drop(s);
                publish(app);
                joined = true;
            }
            // A second light that will not open must not hide the first one.
            Err(e) if !first => eprintln!("[device] {}: {e}", info.name),
            Err(e) => failed = Some(e),
        }
    }
    if let (Some(e), true) = (failed, dev.lights.is_empty()) {
        *misses += 1;
        mark_disconnected(app, Some(e.to_string()));
    }
    if joined {
        *misses = 0;
        // Adaptive writes its own values to every light, the new one included.
        adaptive::wake(app);
    }
    joined
}

/// The first light to connect: read its state into the snapshot, then restore the zone colours.
fn take_state(app: &AppHandle, l: &Light) -> glint_core::Result<()> {
    let sh = app.state::<Shared>();
    let mut s = sh.snap.lock().unwrap().clone();
    let (restore, zones) = {
        let st = sh.store.lock().unwrap();
        (st.cfg.zones.clone(), st.cfg.zones_or_white())
    };
    read_full(l, &mut s)?;
    // Show the light as soon as its state is read. Restoring the zone colours is 14 more
    // round trips; commands sent meanwhile queue up.
    s.connected = true;
    s.error = None;
    s.model = l.info.name.clone();
    s.has_back = l.info.has_back;
    s.lights = 1;
    s.zones = zones;
    *sh.snap.lock().unwrap() = s;
    publish(app);
    if let (true, Some(z)) = (l.info.has_back, restore) {
        l.set_back_zones(&numbered(&z))?;
    }
    Ok(())
}

/// A light that joins while another is connected: give it the state the others show.
fn follow(app: &AppHandle, l: &Light) -> glint_core::Result<()> {
    let sh = app.state::<Shared>();
    let (mut p, others_back) = {
        let s = sh.snap.lock().unwrap();
        (preset_of(&s), s.has_back)
    };
    if l.info.has_back && !others_back {
        // The lights so far have no back light, so there is nothing to copy: this one's own
        // back light becomes the state, with the saved zone colours.
        p.back_on = l.back_is_on()?;
        p.back_brightness = l.back_brightness()?.clamp(1, 100);
        p.zones = sh.store.lock().unwrap().cfg.zones_or_white();
        let mut cur = sh.snap.lock().unwrap();
        cur.back_on = p.back_on;
        cur.back_brightness = p.back_brightness;
        cur.zones = p.zones.clone();
    }
    apply_to(l, &p)
}

/// What the lights show now, as a preset with no name.
pub fn preset_of(s: &Snapshot) -> Preset {
    let p = Preset {
        id: String::new(),
        name: String::new(),
        builtin: false,
        edited: false,
        icon: String::new(),
        front_on: s.front_on,
        brightness: s.brightness,
        temperature: s.temperature,
        back_on: s.back_on,
        back_brightness: s.back_brightness,
        zones: zones_or_default(s.zones.clone()),
    };
    p.clamped()
}

/// Put `p` into the snapshot. The back light's values only on lights that have one; `zones`
/// false keeps the snapshot's (a running mode's frame).
pub fn show_preset(s: &mut Snapshot, p: &Preset, zones: bool) {
    s.front_on = p.front_on;
    s.brightness = p.brightness;
    s.temperature = p.temperature;
    if s.has_back {
        s.back_on = p.back_on;
        s.back_brightness = p.back_brightness;
        if zones {
            s.zones = p.zones.clone();
        }
    }
}

/// Bring one light to `p`. Whatever goes off goes dark first, so its other values never show
/// on the way out (Cool Focus's pale blue zones flashing after Video Call). Whatever comes on
/// comes on last, already holding the new values. The back light is set only on a light that
/// has one, so a Beam and a Beam LX can take the same preset. `p` holds values the light
/// accepts: see `Preset::clamped`.
pub fn apply_to(l: &Light, p: &Preset) -> glint_core::Result<()> {
    let back = l.info.has_back;
    if !p.front_on {
        l.set_on(false)?;
    }
    if back && !p.back_on {
        l.set_back_on(false)?;
    }
    l.set_brightness(p.brightness)?;
    l.set_temperature(p.temperature)?;
    if back {
        l.set_back_brightness(p.back_brightness)?;
        l.set_back_zones(&numbered(&p.zones))?;
        // off again after the colours, in case committing them wakes the strip
        l.set_back_on(p.back_on)?;
    }
    if p.front_on {
        l.set_on(true)?;
    }
    Ok(())
}

/// Connected: health check. Full read of the first light when the window is open, otherwise
/// a cheap is_on every poll and a full read now and then so the cache stays honest. The other
/// lights only answer is_on, to prove they are still there.
fn check(app: &AppHandle, dev: &mut Dev, polls: u64) -> Duration {
    let sh = app.state::<Shared>();
    let full = window_open(app) || polls.is_multiple_of(6);
    let mut s = sh.snap.lock().unwrap().clone();
    let mut first = true;
    // the cache takes the first light's reading only when all of it came back
    let mut read_ok = false;
    let mut lead_lost = false;
    dev.lights.retain(|l| {
        let lead = std::mem::replace(&mut first, false);
        let r = if lead {
            let mut t = s.clone();
            let r = if full { read_full(l, &mut t) } else { l.is_on().map(|v| t.front_on = v) };
            if r.is_ok() {
                s = t;
                read_ok = true;
            }
            r
        } else {
            l.is_on().map(drop)
        };
        let lost = matches!(&r, Err(e) if is_link_error(e));
        lead_lost |= lead && lost;
        !lost
    });
    if dev.lights.is_empty() {
        mark_disconnected(app, None);
        return Duration::from_secs(2);
    }
    if lead_lost {
        // Another light leads now: read it before trusting the cache.
        read_ok = read_full(&dev.lights[0], &mut s).is_ok();
    }
    // always from the lights themselves, so a stale count or model never survives a race
    let m = dev.meta();
    apply_meta(&mut s, m.clone());
    if !read_ok {
        let mut cur = sh.snap.lock().unwrap();
        let c = (cur.lights, cur.has_back, &cur.model) != (m.lights, m.has_back, &m.model);
        apply_meta(&mut cur, m);
        drop(cur);
        if c {
            publish(app);
        }
        return Duration::from_secs(2);
    }
    // Zones are never read back; keep the live ones (Match Screen updates them meanwhile).
    let changed = {
        let mut cur = sh.snap.lock().unwrap();
        s.zones = cur.zones.clone();
        let c = *cur != s;
        if c {
            *cur = s;
        }
        c
    };
    if changed {
        publish(app);
    }
    if window_open(app) { Duration::from_secs(2) } else { Duration::from_secs(5) }
}
