//! The panel that drops from the menu bar icon on a left click. It is made once, kept hidden,
//! and shown under the icon; it hides again when it loses focus, like any menu bar extra.
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, LogicalPosition, Manager, Rect, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

pub const LABEL: &str = "popover";
const WIDTH: f64 = 320.0;
/// Gap between the menu bar and the panel, in points.
const GAP: f64 = 6.0;

/// When the panel last hid because it lost focus. A click on the icon first takes the focus
/// away (hiding it) and then arrives as a click; without this it would open straight again.
static HIDDEN_AT: Mutex<Option<Instant>> = Mutex::new(None);
/// Where the icon is, in points (centre x, bottom), so a height change keeps the panel under it.
static ANCHOR: Mutex<Option<(f64, f64)>> = Mutex::new(None);

fn build(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let boot = serde_json::json!({
        "state": *app.state::<crate::device::Shared>().snap.lock().unwrap(),
        "presets": crate::tray::all_presets(app),
        "adaptive": crate::adaptive::current_view(app),
    });
    let b = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("popover.html".into()))
        .title("Glint")
        .inner_size(WIDTH, 400.0)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible_on_all_workspaces(true)
        .accept_first_mouse(true)
        .visible(false)
        .focused(false)
        .initialization_script(format!("window.__BOOT__={boot};"));
    #[cfg(target_os = "macos")]
    let b = {
        use tauri::utils::config::WindowEffectsConfig;
        use tauri::window::{Effect, EffectState};
        // Liquid Glass on macOS 26 and later; the popover material before that.
        b.effects(WindowEffectsConfig {
            effects: vec![Effect::LiquidGlassRegular, Effect::Popover],
            state: Some(EffectState::Active),
            radius: Some(24.0),
            ..Default::default()
        })
    };
    let w = b.build()?;
    let app2 = app.clone();
    w.on_window_event(move |e| {
        if let WindowEvent::Focused(false) = e {
            if let Some(w) = app2.get_webview_window(LABEL) {
                if w.is_visible().unwrap_or(false) {
                    *HIDDEN_AT.lock().unwrap() = Some(Instant::now());
                    let _ = w.hide();
                }
            }
        }
    });
    Ok(w)
}

/// Make the panel ahead of time, so the first click opens it at once.
pub fn init(app: &AppHandle) {
    if let Err(e) = build(app) {
        eprintln!("could not make the menu bar panel: {e}");
    }
}

/// Centre `w` under the icon at (`cx`, `bottom`), in points, kept inside that screen. Points,
/// not pixels: the tray rect arrives in the menu bar screen's pixels, and with a Retina laptop
/// beside a 1x display no single pixel scale fits both.
fn place(w: &WebviewWindow, cx: f64, bottom: f64) {
    let screen = w.available_monitors().unwrap_or_default().into_iter().find_map(|m| {
        let s = m.scale_factor();
        let wa = m.work_area();
        let (ax, aw) = (wa.position.x as f64 / s, wa.size.width as f64 / s);
        let (p, z) = (m.position().to_logical::<f64>(s), m.size().to_logical::<f64>(s));
        (cx >= p.x && cx < p.x + z.width && bottom - 1.0 >= p.y && bottom - 1.0 < p.y + z.height).then_some((ax, aw))
    });
    let x = match screen {
        Some((ax, aw)) => (cx - WIDTH / 2.0).clamp(ax + 8.0, (ax + aw - WIDTH - 8.0).max(ax + 8.0)),
        None => cx - WIDTH / 2.0,
    };
    let _ = w.set_position(LogicalPosition::new(x.round(), (bottom + GAP).round()));
}

/// The icon's rect in points. Find the screen whose pixel bounds hold it and divide by that
/// screen's scale.
fn icon_points(w: &WebviewWindow, icon: Rect) -> (f64, f64) {
    let px = icon.position.to_physical::<f64>(1.0);
    let sz = icon.size.to_physical::<f64>(1.0);
    let s = w
        .available_monitors()
        .unwrap_or_default()
        .into_iter()
        .find(|m| {
            let (p, z) = (m.position(), m.size());
            px.x >= p.x as f64 && px.x < p.x as f64 + z.width as f64 && px.y >= p.y as f64 && px.y < p.y as f64 + z.height as f64
        })
        .map_or(1.0, |m| m.scale_factor());
    ((px.x + sz.width / 2.0) / s, (px.y + sz.height) / s)
}

/// A left click on the menu bar icon: open the panel under it, or close it if it is open.
/// The panel is off: left click shows the plain menu instead.
pub fn plain(app: &AppHandle) -> bool {
    app.state::<crate::device::Shared>().store.lock().unwrap().cfg.plain_menu
}

#[tauri::command]
pub fn get_menu_panel(app: AppHandle) -> bool {
    !plain(&app)
}

#[tauri::command]
pub fn set_menu_panel(app: AppHandle, on: bool) {
    let sh = app.state::<crate::device::Shared>();
    sh.store.lock().unwrap().cfg.plain_menu = !on;
    let _ = sh.save_tx.send(());
    if let Some(t) = app.tray_by_id(crate::tray::ID) {
        let _ = t.set_show_menu_on_left_click(!on);
    }
    if !on {
        hide(&app);
    }
    let _ = tauri::Emitter::emit(&app, "menu-panel", on);
}

pub fn toggle(app: &AppHandle, icon: Rect) {
    if plain(app) {
        return;
    }
    let w = match app.get_webview_window(LABEL) {
        Some(w) => w,
        None => match build(app) {
            Ok(w) => w,
            Err(e) => return eprintln!("could not make the menu bar panel: {e}"),
        },
    };
    if w.is_visible().unwrap_or(false) {
        let _ = w.hide();
        return;
    }
    if HIDDEN_AT.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_millis(250)) {
        return;
    }
    let (cx, bottom) = icon_points(&w, icon);
    *ANCHOR.lock().unwrap() = Some((cx, bottom));
    place(&w, cx, bottom);
    let _ = w.show();
    let _ = w.set_focus();
}

pub fn hide(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.hide();
    }
}

/// The page measured itself: fit the window to it, still under the icon.
#[tauri::command]
pub fn popover_fit(app: AppHandle, height: f64) {
    let Some(w) = app.get_webview_window(LABEL) else { return };
    let _ = w.set_size(tauri::LogicalSize::new(WIDTH, height.clamp(120.0, 720.0).ceil()));
    if let Some((cx, bottom)) = *ANCHOR.lock().unwrap() {
        place(&w, cx, bottom);
    }
}

#[tauri::command]
pub fn popover_close(app: AppHandle) {
    hide(&app);
}

#[tauri::command]
pub fn popover_open_window(app: AppHandle) {
    hide(&app);
    crate::show_window(&app);
}

/// The ⋯ button: the settings that used to live in the menu, as the same native menu.
#[tauri::command]
pub fn popover_menu(app: AppHandle) {
    let Some(w) = app.get_webview_window(LABEL) else { return };
    match crate::tray::settings_menu(&app) {
        Ok(m) => {
            let _ = w.popup_menu(&m);
        }
        Err(e) => eprintln!("could not build the menu: {e}"),
    }
}
