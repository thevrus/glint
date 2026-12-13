//! Self-update from GitHub Releases. This is the only network request the app makes: one
//! small JSON fetch after launch and then once a day, and the download itself when the user
//! picks "Install". Updates are verified against the public key in tauri.conf.json before they
//! replace the app.
//!
//! When a check finds a new version, the update window opens with its release notes, unless a
//! background check finds the version the user chose to skip. "Later" closes it; the next
//! daily check opens it again. The tray menu and the Settings sheet carry the same item.
use crate::device::Shared;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_updater::UpdaterExt;

const WINDOW: &str = "update";

/// A version found by a check, with its release notes.
#[derive(Clone, PartialEq)]
struct Offer {
    version: String,
    notes: String,
}

/// What the user sees. A background check does not show up here until it has a result, so
/// an offer stays on screen while the next daily check runs, and stays if that check fails.
#[derive(Clone, PartialEq)]
enum State {
    Idle,
    Checking,
    UpToDate,
    Available(Offer),
    Installing(Offer),
    /// With the offer when its install failed: trying again installs it.
    Failed(Option<Offer>),
}

static STATE: Mutex<State> = Mutex::new(State::Idle);
/// A check or an install is running.
static BUSY: AtomicBool = AtomicBool::new(false);
/// Bytes downloaded and the total, if the server sent one, while installing.
static PROGRESS: Mutex<(u64, Option<u64>)> = Mutex::new((0, None));

/// What the Settings sheet and the update window show.
#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct View {
    label: String,
    enabled: bool,
    auto: bool,
    version: String,
    /// idle, checking, upToDate, available, installing or failed.
    phase: &'static str,
    /// The version on offer, while one is available or installing.
    next: Option<String>,
    notes: String,
    downloaded: u64,
    total: Option<u64>,
}

fn view(app: &AppHandle) -> View {
    let (label, enabled) = menu_item();
    let (phase, offer) = match STATE.lock().unwrap().clone() {
        State::Idle => ("idle", None),
        State::Checking => ("checking", None),
        State::UpToDate => ("upToDate", None),
        State::Available(o) => ("available", Some(o)),
        State::Installing(o) => ("installing", Some(o)),
        State::Failed(o) => ("failed", o),
    };
    let (next, notes) = offer.map_or((None, String::new()), |o| (Some(o.version), o.notes));
    let (downloaded, total) = *PROGRESS.lock().unwrap();
    View {
        label,
        enabled,
        auto: auto(app),
        version: app.package_info().version.to_string(),
        phase,
        next,
        notes,
        downloaded,
        total,
    }
}

/// Something the tray item, the Settings sheet or the update window shows has changed.
fn announce(app: &AppHandle) {
    let _ = app.emit("update", view(app));
    crate::tray::refresh(app);
}

fn set(app: &AppHandle, s: State) {
    *STATE.lock().unwrap() = s;
    announce(app);
}

/// Label and enabled flag for the tray item.
pub fn menu_item() -> (String, bool) {
    match STATE.lock().unwrap().clone() {
        State::Idle => ("Check for Updates…".into(), true),
        State::Checking => ("Checking for Updates…".into(), false),
        State::UpToDate => ("Glint is Up to Date".into(), true),
        State::Available(o) => (format!("Install Glint {} and Restart", o.version), true),
        State::Installing(o) => (format!("Installing Glint {}…", o.version), false),
        State::Failed(_) => ("Update Failed. Try Again".into(), true),
    }
}

pub fn auto(app: &AppHandle) -> bool {
    !app.state::<Shared>().store.lock().unwrap().cfg.skip_update_check
}

pub fn set_auto(app: &AppHandle, on: bool) {
    {
        let sh = app.state::<Shared>();
        let mut st = sh.store.lock().unwrap();
        st.cfg.skip_update_check = !on;
        st.save();
    }
    announce(app);
}

pub fn toggle_auto(app: &AppHandle) {
    set_auto(app, !auto(app));
}

fn skipped(app: &AppHandle, v: &str) -> bool {
    app.state::<Shared>().store.lock().unwrap().cfg.skip_version.as_deref() == Some(v)
}

/// Open the update window, or bring it forward. Shorter when there are no notes to show.
fn show_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(WINDOW) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let no_notes = matches!(&*STATE.lock().unwrap(), State::Available(o) if o.notes.is_empty());
    let height = if no_notes { 172.0 } else { 380.0 };
    let b = WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::App("update.html".into()))
        .title("Software Update")
        .inner_size(480.0, height)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .center()
        .focused(true);
    #[cfg(target_os = "macos")]
    let b = b.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
    if let Err(e) = b.build() {
        eprintln!("[update] could not open the update window: {e}");
    }
}

fn close_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(WINDOW) {
        let _ = w.close();
    }
}

#[tauri::command]
pub fn get_update(app: AppHandle) -> View {
    view(&app)
}

#[tauri::command]
pub fn update_click(app: AppHandle) {
    clicked(&app);
}

#[tauri::command]
pub fn update_set_auto(app: AppHandle, on: bool) {
    set_auto(&app, on);
}

/// "Later": close the window. The tray item still offers the install, and the next daily
/// check opens the window again.
#[tauri::command]
pub fn update_later(app: AppHandle) {
    close_window(&app);
}

/// "Skip This Version": background checks stay quiet until a newer one is out.
#[tauri::command]
pub fn update_skip(app: AppHandle) {
    if let State::Available(o) = STATE.lock().unwrap().clone() {
        let sh = app.state::<Shared>();
        let mut st = sh.store.lock().unwrap();
        st.cfg.skip_version = Some(o.version);
        st.save();
    }
    close_window(&app);
}

/// Check, and with `install` also download, verify, replace the app and restart.
async fn run(app: &AppHandle, install: bool) -> tauri_plugin_updater::Result<State> {
    // Without a timeout a stalled connection would leave the menu item on "Checking" for good.
    let updater = app.updater_builder().timeout(Duration::from_secs(30)).build()?;
    let Some(mut update) = updater.check().await? else {
        return Ok(State::UpToDate);
    };
    if !install {
        let notes = update.body.as_deref().unwrap_or("").trim().to_string();
        return Ok(State::Available(Offer { version: update.version, notes }));
    }
    // The plugin hands the check's timeout to the download as a whole-request deadline, which
    // a slow link cannot meet for a full app bundle.
    update.timeout = Some(Duration::from_secs(30 * 60));
    // One event per whole percent (or per 256 KiB without a total), not one per chunk.
    let mut last = 0u64;
    let on_chunk = |n: usize, total: Option<u64>| {
        let done = {
            let mut p = PROGRESS.lock().unwrap();
            p.0 += n as u64;
            p.1 = total;
            p.0
        };
        let step = total.map_or(256 * 1024, |t| (t / 100).max(1));
        if done / step != last / step {
            last = done;
            let _ = app.emit_to(WINDOW, "update-progress", (done, total));
        }
    };
    update.download_and_install(on_chunk, || {}).await?;
    app.restart()
}

/// Claim the updater for one run: `Some(install)` if it was free, `None` if a check or an
/// install is already going. Only a click may start an install, and only a click shows
/// "Checking"; a background check changes nothing on screen until it has a result.
fn begin(app: &AppHandle, manual: bool) -> Option<bool> {
    if BUSY.swap(true, Ordering::AcqRel) {
        return None;
    }
    if !manual {
        return Some(false);
    }
    let install = {
        let mut s = STATE.lock().unwrap();
        let (next, install) = match &*s {
            State::Available(o) | State::Failed(Some(o)) => (State::Installing(o.clone()), true),
            _ => (State::Checking, false),
        };
        if install {
            *PROGRESS.lock().unwrap() = (0, None);
        }
        *s = next;
        install
    };
    announce(app);
    Some(install)
}

/// `manual` checks report "up to date" and failures; a background one that fails leaves the
/// state as it was.
async fn check(app: AppHandle, install: bool, manual: bool) {
    let next = match run(&app, install).await {
        Ok(State::UpToDate) if !manual => Some(State::Idle),
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("[update] {e}");
            match STATE.lock().unwrap().clone() {
                State::Installing(o) => Some(State::Failed(Some(o))),
                _ if manual => Some(State::Failed(None)),
                _ => None,
            }
        }
    };
    let found = matches!(&next, Some(State::Available(o)) if manual || !skipped(&app, &o.version));
    if let Some(next) = next {
        set(&app, next);
    }
    // Released only once the result is on screen, so a click never acts on the old state.
    BUSY.store(false, Ordering::Release);
    if found {
        show_window(&app);
    }
}

/// The tray item, the Settings button or the window's install button was clicked.
pub fn clicked(app: &AppHandle) {
    if let Some(install) = begin(app, true) {
        tauri::async_runtime::spawn(check(app.clone(), install, true));
    }
}

pub fn spawn(app: AppHandle) {
    // A dev build must not offer to replace itself with a release.
    if cfg!(debug_assertions) {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(15));
        loop {
            if auto(&app) && begin(&app, false).is_some() {
                tauri::async_runtime::block_on(check(app.clone(), false, false));
            }
            std::thread::sleep(Duration::from_secs(24 * 60 * 60));
        }
    });
}
