#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adaptive;
mod away;
mod camera;
mod device;
mod effects;
mod hotkeys;
mod link;
mod login;
mod popover;
mod screen;
mod store;
mod tray;
mod updater;

use device::{run, Msg, Shared, Snapshot};
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use store::{parse_hex, to_hex, Preset, Store};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewWindowBuilder};

static START: OnceLock<Instant> = OnceLock::new();
static SHOW_T0: Mutex<Option<Instant>> = Mutex::new(None);

type Res<T> = Result<T, String>;

pub fn show_window(app: &AppHandle) {
    *SHOW_T0.lock().unwrap() = Some(Instant::now());
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    if let Some(c) = app.config().app.windows.first().cloned() {
        // Hand the page its data before any script runs, so the first frame is already the
        // real state instead of defaults that pop once three IPC round trips come back.
        let boot = serde_json::json!({
            "state": *app.state::<Shared>().snap.lock().unwrap(),
            "presets": tray::all_presets(app),
            "adaptive": adaptive::current_view(app),
        });
        let script = format!("window.__BOOT__={boot};");
        if let Err(e) = WebviewWindowBuilder::from_config(app, &c).and_then(|b| b.initialization_script(script).build()) {
            eprintln!("could not open window: {e}");
        }
    }
}

pub fn notice(app: &AppHandle, msg: String) {
    eprintln!("[notice] {msg}");
    let _ = app.emit("notice", msg);
}

// ---------------------------------------------------------------- commands

/// A value changed by hand: Adaptive pauses and the camera and away hand the lights back.
fn by_hand(app: &AppHandle) {
    adaptive::manual(app);
    camera::manual();
}

#[tauri::command]
fn get_state(app: AppHandle) -> Snapshot {
    app.state::<Shared>().snap.lock().unwrap().clone()
}

// One function per control, shared by the window, glint:// links and keyboard shortcuts.

pub fn front_power(app: &AppHandle, on: bool) -> Res<()> {
    camera::manual();
    run(app, move |l| l.set_on(on), move |s| s.front_on = on)
}

pub fn front_brightness(app: &AppHandle, lm: u16) -> Res<()> {
    by_hand(app);
    run(app, move |l| l.set_brightness(lm), move |s| s.brightness = lm)
}

pub fn temperature(app: &AppHandle, kelvin: u16) -> Res<()> {
    by_hand(app);
    run(app, move |l| l.set_temperature(kelvin), move |s| s.temperature = kelvin)
}

pub fn back_power(app: &AppHandle, on: bool) -> Res<()> {
    camera::manual();
    run(app, move |l| l.set_back_on(on), move |s| s.back_on = on)
}

pub fn back_brightness(app: &AppHandle, pct: u8) -> Res<()> {
    by_hand(app);
    run(app, move |l| l.set_back_brightness(pct), move |s| s.back_brightness = pct)
}

#[tauri::command]
async fn set_front_power(app: AppHandle, on: bool) -> Res<()> {
    front_power(&app, on)
}

#[tauri::command]
async fn set_front_brightness(app: AppHandle, lm: u16) -> Res<()> {
    front_brightness(&app, lm)
}

#[tauri::command]
async fn set_temperature(app: AppHandle, kelvin: u16) -> Res<()> {
    temperature(&app, kelvin)
}

#[tauri::command]
async fn set_back_power(app: AppHandle, on: bool) -> Res<()> {
    back_power(&app, on)
}

#[tauri::command]
async fn set_back_brightness(app: AppHandle, pct: u8) -> Res<()> {
    back_brightness(&app, pct)
}

fn not_syncing() -> Res<()> {
    if screen::active() {
        let name = screen::mode().map_or("the effect", screen::Mode::name);
        return Err(format!("Turn off {name} to pick colours."));
    }
    Ok(())
}

#[tauri::command]
async fn set_back_zone(app: AppHandle, zone: u8, color: String) -> Res<()> {
    not_syncing()?;
    let rgb = parse_hex(&color).ok_or("Not a valid colour.")?;
    let hex = to_hex(rgb);
    by_hand(&app);
    let mut zones = store::zones_or_default(app.state::<Shared>().snap.lock().unwrap().zones.clone());
    run(&app, move |l| l.set_back_zone(zone, rgb), |s| {
        if (1..=store::ZONES as u8).contains(&zone) {
            zones[zone as usize - 1] = hex;
        }
        s.zones = zones.clone();
        device::save_zones(&app, zones);
    })
}

#[tauri::command]
async fn set_back_all(app: AppHandle, color: String) -> Res<()> {
    not_syncing()?;
    let rgb = parse_hex(&color).ok_or("Not a valid colour.")?;
    let hex = to_hex(rgb);
    by_hand(&app);
    run(&app, move |l| l.set_back_color(rgb), |s| {
        s.zones = vec![hex.clone(); store::ZONES];
        device::save_zones(&app, s.zones.clone());
    })
}

#[tauri::command]
fn list_presets(app: AppHandle) -> Vec<Preset> {
    tray::all_presets(&app)
}

fn presets_changed(app: &AppHandle) {
    let _ = app.emit("presets", tray::all_presets(app));
    tray::refresh(app);
}

pub fn apply_preset_by_id(app: &AppHandle, id: &str) -> Res<()> {
    let p = find_preset(app, id)?.clamped();
    // The preset sets the zones itself, so no restore first.
    screen::stop(app, false);
    let has_back = app.state::<Shared>().snap.lock().unwrap().has_back;
    by_hand(app);
    let q = p.clone();
    run(app, move |l| device::apply_to(l, &q), |s| {
        device::show_preset(s, &p, true);
        if has_back {
            device::save_zones(app, p.zones);
        }
    })
}

#[tauri::command]
async fn apply_preset(app: AppHandle, id: String) -> Res<()> {
    apply_preset_by_id(&app, &id)
}

/// A preset holding what the lights show now.
fn current_preset(app: &AppHandle, id: String, name: String, icon: String) -> Preset {
    let mut p = device::preset_of(&app.state::<Shared>().snap.lock().unwrap());
    // While Match Screen runs the snapshot holds a screen frame; a preset keeps the user's own colours.
    if let Some(z) = screen::saved_zones() {
        p.zones = store::zones_or_default(z);
    }
    Preset { id, name, icon, ..p }
}

fn preset_name(name: &str) -> Res<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the preset a name.".into());
    }
    Ok(name.chars().take(32).collect())
}

/// Put `p` in the saved list, replacing the entry with its id. A built-in's id stores the
/// user's version of that built-in.
fn store_preset(app: &AppHandle, mut p: Preset) {
    // derived on the way out by merge_presets, never stored
    p.builtin = false;
    p.edited = false;
    {
        let sh = app.state::<Shared>();
        let mut st = sh.store.lock().unwrap();
        match st.cfg.presets.iter_mut().find(|q| q.id == p.id) {
            Some(q) => *q = p,
            None => st.cfg.presets.push(p),
        }
        st.save();
    }
    presets_changed(app);
}

/// By id, or for a glint:// link by name ("Video Call").
fn find_preset(app: &AppHandle, id: &str) -> Res<Preset> {
    let all = tray::all_presets(app);
    let i = all.iter().position(|p| p.id == id).or_else(|| all.iter().position(|p| p.name.eq_ignore_ascii_case(id)));
    i.map(|i| all[i].clone()).ok_or_else(|| "Preset not found.".into())
}

#[tauri::command]
fn save_preset(app: AppHandle, name: String) -> Res<Preset> {
    let name = preset_name(&name)?;
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let p = current_preset(&app, format!("u{ms}"), name, "slider".into());
    store_preset(&app, p.clone());
    Ok(p)
}

/// Overwrite a preset, built-in or not, with what the lights show now. Name and icon stay.
#[tauri::command]
fn update_preset(app: AppHandle, id: String) -> Res<()> {
    let old = find_preset(&app, &id)?;
    let sh = app.state::<Shared>();
    let (connected, has_back) = {
        let s = sh.snap.lock().unwrap();
        (s.connected, s.has_back)
    };
    if !connected {
        return Err("Connect a light to update a preset.".into());
    }
    let mut p = current_preset(&app, old.id.clone(), old.name.clone(), old.icon.clone());
    // no back light connected: the preset's back light stays as it was
    if !has_back {
        p.back_on = old.back_on;
        p.back_brightness = old.back_brightness;
        p.zones = old.zones;
    }
    store_preset(&app, p);
    Ok(())
}

#[tauri::command]
fn rename_preset(app: AppHandle, id: String, name: String) -> Res<()> {
    let name = preset_name(&name)?;
    let mut p = find_preset(&app, &id)?;
    p.name = name;
    store_preset(&app, p);
    Ok(())
}

/// Delete a preset of the user's own, or put a changed built-in back as it shipped.
#[tauri::command]
fn delete_preset(app: AppHandle, id: String) -> Res<()> {
    {
        let sh = app.state::<Shared>();
        let mut st = sh.store.lock().unwrap();
        st.cfg.presets.retain(|p| p.id != id);
        st.save();
    }
    presets_changed(&app);
    Ok(())
}

#[tauri::command]
fn retry_connect(app: AppHandle) {
    let _ = app.state::<Shared>().tx.send(Msg::Retry);
}

#[tauri::command]
fn get_adaptive(app: AppHandle) -> adaptive::View {
    adaptive::current_view(&app)
}

#[tauri::command]
fn set_adaptive(app: AppHandle, settings: adaptive::Adaptive) {
    adaptive::set_settings(&app, settings);
}

#[tauri::command]
fn adaptive_resume(app: AppHandle) {
    adaptive::resume(&app);
}

#[tauri::command]
fn window_ready(connected: bool) {
    let since_show = SHOW_T0.lock().unwrap().map(|t| t.elapsed().as_millis());
    let since_start = START.get().map(|t| t.elapsed().as_millis());
    eprintln!("[timing] window ready: {:?} ms after show request, {:?} ms after process start, connected={connected}", since_show, since_start);
}

// ---------------------------------------------------------------- tray actions

pub fn tray_action(app: &AppHandle, id: &str) {
    let sh = app.state::<Shared>();
    let snap = sh.snap.lock().unwrap().clone();
    let r = match id {
        "front" => front_power(app, !snap.front_on),
        "back" => back_power(app, !snap.back_on),
        "adaptive" => {
            let mut a = sh.store.lock().unwrap().cfg.adaptive.clone();
            a.enabled = !a.enabled;
            adaptive::set_settings(app, a);
            Ok(())
        }
        _ => match id.strip_prefix("preset:") {
            Some(pid) => apply_preset_by_id(app, pid),
            None => Ok(()),
        },
    };
    if let Err(e) = r {
        notice(app, e);
    }
}

fn main() {
    START.get_or_init(Instant::now);
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(hotkeys::plugin())
        .invoke_handler(tauri::generate_handler![
            get_state,
            set_front_power,
            set_front_brightness,
            set_temperature,
            set_back_power,
            set_back_brightness,
            set_back_zone,
            set_back_all,
            list_presets,
            apply_preset,
            save_preset,
            update_preset,
            rename_preset,
            delete_preset,
            retry_connect,
            get_adaptive,
            set_adaptive,
            adaptive_resume,
            window_ready,
            screen::set_back_mode,
            screen::get_back_mode,
            updater::get_update,
            updater::update_click,
            updater::update_set_auto,
            updater::update_later,
            updater::update_skip,
            away::get_away,
            away::set_away,
            camera::get_camera,
            camera::set_camera,
            login::get_login,
            login::set_login,
            hotkeys::get_hotkeys,
            hotkeys::set_hotkey,
            hotkeys::pause_hotkeys,
            popover::popover_fit,
            popover::popover_close,
            popover::popover_open_window,
            popover::popover_menu,
            popover::get_menu_panel,
            popover::set_menu_panel
        ])
        .setup(|app| {
            let dir = app.path().app_config_dir()?;
            let mut store = Store::load(dir);
            store.cfg.adaptive.sanitize();
            let zones = store.cfg.zones_or_white();
            let (tx, rx) = mpsc::channel();
            let (atx, arx) = mpsc::channel();
            let (stx, srx) = mpsc::channel::<()>();
            let saver = app.handle().clone();
            std::thread::spawn(move || {
                // Write once the requests have been quiet for 400 ms.
                while srx.recv().is_ok() {
                    while srx.recv_timeout(std::time::Duration::from_millis(400)).is_ok() {}
                    saver.state::<Shared>().store.lock().unwrap().save();
                }
            });
            app.manage(Shared {
                save_tx: stx,
                tx,
                snap: Mutex::new(Snapshot { zones, ..Default::default() }),
                store: Mutex::new(store),
                adaptive: Mutex::new(adaptive::Runtime::default()),
                adaptive_wake: atx,
            });
            let handle = app.handle().clone();
            tray::init(&handle)?;
            popover::init(&handle);
            device::spawn(handle.clone(), rx);
            adaptive::spawn(handle.clone(), arx);
            camera::spawn(handle.clone());
            away::spawn(handle.clone());
            hotkeys::resume(&handle);
            // An XPC round trip; the menu shows it once the answer is in.
            let h = handle.clone();
            std::thread::spawn(move || {
                login::refresh();
                tray::refresh(&h);
            });
            updater::spawn(handle.clone());
            show_window(&handle);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app, event| match event {
        // Closing the window destroys the webview; the tray process keeps running.
        RunEvent::ExitRequested { api, code, .. } if code.is_none() => api.prevent_exit(),
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show_window(app),
        // The window can go while a shortcut is being recorded; never leave the shortcuts paused.
        RunEvent::WindowEvent { label, event: tauri::WindowEvent::Destroyed, .. } if label == "main" => hotkeys::resume(app),
        // glint:// links (link.rs); the scheme is declared in Info.plist
        #[cfg(target_os = "macos")]
        RunEvent::Opened { urls } => link::opened(app, urls.iter().map(|u| u.to_string()).collect()),
        // Flush a zone colour still waiting on the debounced saver.
        RunEvent::Exit => {
            screen::stop(app, true);
            app.state::<Shared>().store.lock().unwrap().save()
        }
        _ => {}
    });
}
