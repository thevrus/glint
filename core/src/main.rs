use glint_core::value::{parse, step100, target};
use glint_core::*;

fn hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim_start_matches('#');
    let v = u32::from_str_radix(s, 16).ok()?;
    (s.len() == 6).then_some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

fn main() -> Result<()> {
    let api = glint_core::hid()?;
    let mut a: Vec<String> = std::env::args().skip(1).collect();
    let all = a.first().map(String::as_str) == Some("--all");
    if all { a.remove(0); }
    if a.first().map(String::as_str) == Some("devices") {
        for i in list(&api) { println!("{i:?}"); }
        return Ok(());
    }
    let lights = if all { Light::open_all(&api)? } else { vec![Light::open_first(&api)?] };
    // toggle reads the first light once, so with --all every light lands in the same state
    let cmd = a.first().map(String::as_str);
    let inv = match cmd {
        Some("toggle") => Some(!lights[0].is_on()?),
        Some("back-toggle") => match lights.iter().find(|l| l.info.has_back) { Some(l) => Some(!l.back_is_on()?), None => None },
        _ => None,
    };
    // A light that fails does not stop the rest; the run still fails at the end.
    let mut failed = None;
    for l in &lights {
        if let Err(e) = run(l, &a, all, inv) {
            if lights.len() > 1 { eprintln!("{} ({}): {e}", l.info.name, l.info.path); }
            failed = Some(e);
        }
    }
    failed.map_or(Ok(()), Err)
}

fn run(l: &Light, a: &[String], all: bool, inv: Option<bool>) -> Result<()> {
    let n = |i: usize| a.get(i).and_then(|s| s.parse::<u16>().ok());
    let v = |pct_ok: bool| parse(a.get(1).map_or("", String::as_str), pct_ok);
    let cmd = a.first().map(String::as_str);
    // with --all, a back-light command passes over a light that has none
    let skip = all && cmd.is_some_and(|c| c.starts_with("back")) && !l.info.has_back;
    match if skip { None } else { cmd } {
        Some("on") => l.set_on(true)?,
        Some("off") => l.set_on(false)?,
        Some("toggle") => l.set_on(inv.unwrap_or(false))?,
        Some("brightness") => {
            let r = FRONT_BRIGHTNESS;
            l.set_brightness(target(&v(true)?, r.min as i32, r.max as i32, || Ok(l.brightness()? as i32))? as u16)?
        }
        Some("temp") => {
            let r = FRONT_TEMP;
            l.set_temperature(step100(target(&v(false)?, r.min as i32, r.max as i32, || Ok(l.temperature()? as i32))?) as u16)?
        }
        Some("back-on") => l.set_back_on(true)?,
        Some("back-off") => l.set_back_on(false)?,
        Some("back-toggle") => l.set_back_on(inv.unwrap_or(false))?,
        Some("back-brightness") => l.set_back_brightness(target(&v(false)?, 1, 100, || Ok(l.back_brightness()? as i32))? as u8)?,
        Some("back-color") => {
            let rgb = a.get(1).and_then(|s| hex(s)).ok_or(Error::Range("hex colour"))?;
            match n(2) { Some(z) => l.set_back_zone(z as u8, rgb)?, None => l.set_back_color(rgb)? }
        }
        // seven colours, one per zone, written as a single frame
        Some("back-zones") => {
            let c: Vec<[u8; 3]> = a[1..].iter().filter_map(|s| hex(s)).collect();
            if c.len() != 7 || a.len() != 8 { return Err(Error::Range("seven hex colours")); }
            let list: Vec<(u8, [u8; 3])> = c.into_iter().enumerate().map(|(i, c)| (i as u8 + 1, c)).collect();
            l.set_back_zones(&list)?
        }
        _ => {}
    }
    println!("{}: front {} {} lm {} K", l.info.name, if l.is_on()? { "on" } else { "off" }, l.brightness()?, l.temperature()?);
    if l.info.has_back { println!("back: {} {} %", if l.back_is_on()? { "on" } else { "off" }, l.back_brightness()?); }
    Ok(())
}
