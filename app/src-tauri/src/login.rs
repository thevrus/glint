//! Open at Login through SMAppService, the macOS 13+ API: Glint shows under System Settings >
//! General > Login Items as itself, with no launch agent plist or helper. The system keeps
//! the setting, so there is nothing in config.json to drift out of step with it.
use serde::Serialize;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter};

/// The last status read from the system. The tray menu reads this on every refresh, so it never
/// waits on an XPC round trip; it is refreshed at launch, on each change and when the window asks.
static CACHED: Mutex<Status> = Mutex::new(Status::Off);

pub fn cached() -> Status {
    *CACHED.lock().unwrap()
}

/// Ask the system again and remember the answer.
pub fn refresh() -> Status {
    let s = status();
    *CACHED.lock().unwrap() = s;
    s
}

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    On,
    Off,
    /// Registered, but switched off in System Settings; only the user can turn it back on there.
    NeedsApproval,
}

#[cfg(target_os = "macos")]
fn status() -> Status {
    use objc2_service_management::{SMAppService, SMAppServiceStatus};
    // Called from plain Rust threads, which have no pool of their own.
    // SAFETY: plain Objective-C calls with no arguments.
    let s = objc2::rc::autoreleasepool(|_| unsafe { SMAppService::mainAppService().status() });
    // NotFound also covers an app that was simply never registered; registering then works.
    match s {
        SMAppServiceStatus::Enabled => Status::On,
        SMAppServiceStatus::RequiresApproval => Status::NeedsApproval,
        _ => Status::Off,
    }
}

#[cfg(target_os = "macos")]
fn set(on: bool) -> Result<(), String> {
    use objc2_service_management::SMAppService;
    // SAFETY: plain Objective-C calls; errors come back as NSError.
    objc2::rc::autoreleasepool(|_| {
        let r = unsafe {
            let s = SMAppService::mainAppService();
            if on { s.registerAndReturnError() } else { s.unregisterAndReturnError() }
        };
        r.map_err(|e| e.localizedDescription().to_string())
    })
}

/// Login Items in System Settings, where a switched-off item has to be turned back on.
#[cfg(target_os = "macos")]
fn open_settings() {
    // SAFETY: no arguments, no return value.
    objc2::rc::autoreleasepool(|_| unsafe { objc2_service_management::SMAppService::openSystemSettingsLoginItems() })
}

#[cfg(not(target_os = "macos"))]
fn status() -> Status {
    Status::Off
}
#[cfg(not(target_os = "macos"))]
fn set(_: bool) -> Result<(), String> {
    Err("Open at Login is only available on macOS.".into())
}
#[cfg(not(target_os = "macos"))]
fn open_settings() {}

pub fn toggle(app: &AppHandle) {
    if let Err(e) = set_login(app.clone(), cached() != Status::On) {
        crate::notice(app, e);
    }
}

#[tauri::command]
pub fn get_login() -> Status {
    refresh()
}

/// The `login` event carries the result, failed or not, so the switch always shows the truth.
#[tauri::command]
pub fn set_login(app: AppHandle, on: bool) -> Result<(), String> {
    let r = match refresh() {
        // Registering again does nothing while the user has it off in System Settings.
        Status::NeedsApproval if on => {
            open_settings();
            Ok(())
        }
        _ => set(on),
    };
    let s = refresh();
    let _ = app.emit("login", s);
    crate::tray::refresh(&app);
    r.map_err(|e| format!("Could not change Open at Login: {e}"))
}
