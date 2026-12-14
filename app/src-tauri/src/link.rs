//! `glint://` links, for launchers, Stream Deck and Shortcuts: the `glint` command's actions,
//! carried out by the running app, so the window, the menu and the camera and away features all
//! see the change the moment it happens.
//!
//! ```text
//! glint://on   glint://off   glint://toggle              front light
//! glint://back-on   glint://back-off   glint://back-toggle
//! glint://brightness/250   /60%25   /+50   /-10%25      lumens; %25 is a percent sign
//! glint://temp/4400   /+300                              kelvin
//! glint://back-brightness/70   /+10                      percent
//! glint://preset/call   glint://preset/Video%20Call      a preset's id or name
//! glint://show                                           open the window
//! ```
//!
//! Any web page can ask the browser to open one, so a link only ever changes the lights: never a
//! setting, a preset or anything stored.
use crate::device::Shared;
use glint_core::value::{parse as value, step100, target, Value};
use glint_core::{FRONT_BRIGHTNESS, FRONT_TEMP};
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use std::time::Duration;
use tauri::{AppHandle, Manager};

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Power {
    On,
    Off,
    Toggle,
}

impl Power {
    fn from(self, cur: bool) -> bool {
        match self {
            Power::On => true,
            Power::Off => false,
            Power::Toggle => !cur,
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Front(Power),
    Back(Power),
    Brightness(Value),
    Temp(Value),
    BackBrightness(Value),
    Preset(String),
    Show,
}

fn decode(s: &str) -> String {
    percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned()
}

fn parse(url: &str) -> Result<Action, String> {
    let rest = url.get(..6).filter(|s| s.eq_ignore_ascii_case("glint:")).map(|_| &url[6..]).ok_or("not a glint:// link")?;
    let rest = rest.trim_start_matches('/').split(['?', '#']).next().unwrap_or("");
    let (cmd, arg) = rest.split_once('/').unwrap_or((rest, ""));
    let arg = decode(arg.trim_end_matches('/'));
    let num = |pct_ok| value(&arg, pct_ok).map_err(|e| e.to_string());
    Ok(match cmd.to_ascii_lowercase().as_str() {
        "on" => Action::Front(Power::On),
        "off" => Action::Front(Power::Off),
        "toggle" => Action::Front(Power::Toggle),
        "back-on" => Action::Back(Power::On),
        "back-off" => Action::Back(Power::Off),
        "back-toggle" => Action::Back(Power::Toggle),
        "brightness" => Action::Brightness(num(true)?),
        "temp" => Action::Temp(num(false)?),
        "back-brightness" => Action::BackBrightness(num(false)?),
        "preset" if !arg.is_empty() => Action::Preset(arg),
        "show" => Action::Show,
        _ => return Err("unknown command".into()),
    })
}

/// An action and what to call it if it fails.
type Job = (Action, String);

/// One worker carries out links and keyboard shortcuts in order, off the main thread (each waits on
/// the light), so three quick presses of Brighter each start from where the last one left the light.
fn queue(app: &AppHandle) -> Sender<Job> {
    static TX: OnceLock<Sender<Job>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        let app = app.clone();
        std::thread::spawn(move || {
            for (a, what) in rx {
                if let Err(e) = apply(&app, a) {
                    crate::notice(&app, format!("Could not {what}: {e}"));
                }
            }
        });
        tx
    })
    .clone()
}

/// Links macOS handed the app.
pub fn opened(app: &AppHandle, urls: Vec<String>) {
    let q = queue(app);
    for url in urls {
        match parse(&url) {
            Ok(a) => {
                let _ = q.send((a, format!("open {url}")));
            }
            Err(e) => crate::notice(app, format!("Could not open {url}: {e}")),
        }
    }
}

/// Carry out `a` after anything already waiting; `what` names it in an error ("run Brighter").
pub fn act(app: &AppHandle, a: Action, what: String) {
    let _ = queue(app).send((a, what));
}

fn apply(app: &AppHandle, a: Action) -> Result<(), String> {
    // A link can be what launched the app: give the light a moment to connect, but only then, so
    // presses made while it is unplugged fail at once instead of queueing behind a wait each.
    let sh = app.try_state::<Shared>().ok_or("Glint is still starting")?;
    let starting = || crate::START.get().is_some_and(|t| t.elapsed() < Duration::from_secs(8));
    while a != Action::Show && !sh.snap.lock().unwrap().connected && starting() {
        std::thread::sleep(Duration::from_millis(100));
    }
    let snap = sh.snap.lock().unwrap().clone();
    let num = |v: &Value, min: u16, max: u16, cur: u16| target(v, min as i32, max as i32, || Ok(cur as i32)).map_err(|e| e.to_string());
    match a {
        Action::Front(p) => crate::front_power(app, p.from(snap.front_on)),
        Action::Back(p) => crate::back_power(app, p.from(snap.back_on)),
        Action::Brightness(v) => crate::front_brightness(app, num(&v, FRONT_BRIGHTNESS.min, FRONT_BRIGHTNESS.max, snap.brightness)? as u16),
        Action::Temp(v) => crate::temperature(app, step100(num(&v, FRONT_TEMP.min, FRONT_TEMP.max, snap.temperature)?) as u16),
        Action::BackBrightness(v) => crate::back_brightness(app, num(&v, 1, 100, snap.back_brightness as u16)? as u8),
        Action::Preset(name) => crate::apply_preset_by_id(app, &name),
        Action::Show => {
            crate::show_window(app);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power() {
        assert_eq!(parse("glint://on"), Ok(Action::Front(Power::On)));
        assert_eq!(parse("glint://off/"), Ok(Action::Front(Power::Off)));
        assert_eq!(parse("GLINT://Toggle"), Ok(Action::Front(Power::Toggle)));
        assert_eq!(parse("glint:back-toggle"), Ok(Action::Back(Power::Toggle)));
        assert_eq!(parse("glint://back-off?from=raycast"), Ok(Action::Back(Power::Off)));
    }

    #[test]
    fn values() {
        assert_eq!(parse("glint://brightness/250"), Ok(Action::Brightness(Value::Abs(250))));
        assert_eq!(parse("glint://brightness/60%25"), Ok(Action::Brightness(Value::Pct(60))));
        assert_eq!(parse("glint://brightness/-10%25"), Ok(Action::Brightness(Value::RelPct(-10))));
        assert_eq!(parse("glint://brightness/+50"), Ok(Action::Brightness(Value::Rel(50))));
        // what a launcher may hand over without encoding the plus or the percent sign
        assert_eq!(parse("glint://brightness/%2B50"), Ok(Action::Brightness(Value::Rel(50))));
        assert_eq!(parse("glint://brightness/60%"), Ok(Action::Brightness(Value::Pct(60))));
        assert_eq!(parse("glint://temp/+300"), Ok(Action::Temp(Value::Rel(300))));
        assert_eq!(parse("glint://back-brightness/70"), Ok(Action::BackBrightness(Value::Abs(70))));
    }

    #[test]
    fn presets_by_id_or_name() {
        assert_eq!(parse("glint://preset/call"), Ok(Action::Preset("call".into())));
        assert_eq!(parse("glint://preset/Video%20Call"), Ok(Action::Preset("Video Call".into())));
    }

    #[test]
    fn refuses_what_it_does_not_know() {
        for u in ["glint://", "glint://quit", "glint://preset", "glint://temp/50%25", "glint://brightness/lots", "https://on", "glin"] {
            assert!(parse(u).is_err(), "{u}");
        }
    }

    #[test]
    fn decode_keeps_stray_percent_signs() {
        assert_eq!(decode("a%20b"), "a b");
        assert_eq!(decode("50%"), "50%");
        assert_eq!(decode("%zz"), "%zz");
        assert_eq!(decode("%E2%9C%93"), "✓");
    }
}
