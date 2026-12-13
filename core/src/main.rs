use hidapi::HidApi;
use glint_core::*;

fn hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim_start_matches('#');
    let v = u32::from_str_radix(s, 16).ok()?;
    (s.len() == 6).then_some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// A command-line number: `250`, `+50`, `60%`, `+10%`.
#[derive(Debug, PartialEq)]
enum Value { Abs(i32), Rel(i32), Pct(i32), RelPct(i32) }

fn parse(s: &str, pct_ok: bool) -> Result<Value> {
    let (body, pct) = match s.strip_suffix('%') { Some(b) => (b, true), None => (s, false) };
    if pct && !pct_ok { return Err(Error::Range("a plain number")); }
    let n: i32 = body.parse().map_err(|_| Error::Range("number, +n, -n or n%"))?;
    let rel = body.starts_with(['+', '-']);
    Ok(match (rel, pct) { (false, false) => Value::Abs(n), (true, false) => Value::Rel(n), (false, true) => Value::Pct(n), (true, true) => Value::RelPct(n) })
}

/// Target for `v`, clamped to `min..=max`; percent is of that span. `cur` reads the light's
/// current value, and only a relative value calls it, so an absolute one costs no extra read.
fn target(v: &Value, min: i32, max: i32, cur: impl FnOnce() -> Result<i32>) -> Result<i32> {
    let part = |p: i32| (p as f64 * (max - min) as f64 / 100.0).round() as i32;
    let t = match *v {
        Value::Abs(n) => n,
        Value::Rel(n) => cur()?.saturating_add(n),
        Value::Pct(p) => min.saturating_add(part(p)),
        Value::RelPct(p) => cur()?.saturating_add(part(p)),
    };
    Ok(t.clamp(min, max))
}

/// The light only takes whole hundreds of kelvin. The range ends are hundreds, so this stays inside it.
fn step100(k: i32) -> i32 {
    (k + 50) / 100 * 100
}

fn main() -> Result<()> {
    let api = HidApi::new()?;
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

#[cfg(test)]
mod tests {
    use super::*;
    const B: (i32, i32) = (30, 400);
    fn lm(s: &str, cur: i32) -> i32 { target(&parse(s, true).unwrap(), B.0, B.1, || Ok(cur)).unwrap() }

    #[test]
    fn huge_values_clamp_instead_of_overflowing() {
        assert_eq!(lm("+2147483647", 400), 400);
        assert_eq!(lm("-2147483647", 30), 30);
        assert_eq!(lm("2147483647%", 30), 400);
        assert_eq!(lm("+2147483647%", 30), 400);
    }

    #[test]
    fn only_relative_values_read_the_light() {
        for s in ["250", "60%"] { assert!(target(&parse(s, true).unwrap(), B.0, B.1, || panic!("read for {s}")).is_ok()); }
    }
    fn k(s: &str, cur: i32) -> i32 { step100(target(&parse(s, false).unwrap(), 2700, 6500, || Ok(cur)).unwrap()) }

    #[test]
    fn absolute() { assert_eq!(lm("250", 100), 250); }
    #[test]
    fn percent() { assert_eq!(lm("0%", 100), 30); assert_eq!(lm("100%", 100), 400); assert_eq!(lm("50%", 100), 215); }
    #[test]
    fn relative_lumens() { assert_eq!(lm("+50", 100), 150); assert_eq!(lm("-50", 100), 50); }
    #[test]
    fn relative_percent() { assert_eq!(lm("+10%", 100), 137); assert_eq!(lm("-10%", 200), 163); }
    #[test]
    fn clamps() {
        assert_eq!(lm("999", 100), 400); assert_eq!(lm("5", 100), 30);
        assert_eq!(lm("+500", 100), 400); assert_eq!(lm("-500", 100), 30);
        assert_eq!(lm("150%", 100), 400); assert_eq!(lm("-90%", 100), 30);
        assert_eq!(target(&Value::Rel(20), 1, 100, || Ok(95)).unwrap(), 100);
        assert_eq!(target(&Value::Rel(-20), 1, 100, || Ok(5)).unwrap(), 1);
    }
    #[test]
    fn temp_rounds() {
        assert_eq!(k("4450", 0), 4500); assert_eq!(k("4449", 0), 4400);
        assert_eq!(k("+300", 4400), 4700); assert_eq!(k("-300", 4400), 4100);
        assert_eq!(k("9000", 0), 6500); assert_eq!(k("1000", 0), 2700);
    }
    #[test]
    fn forms() {
        assert_eq!(parse("70", false).unwrap(), Value::Abs(70));
        assert_eq!(parse("-10", false).unwrap(), Value::Rel(-10));
        assert_eq!(parse("60%", true).unwrap(), Value::Pct(60));
        assert_eq!(parse("+10%", true).unwrap(), Value::RelPct(10));
    }
    #[test]
    fn garbage() {
        for s in ["", "abc", "%", "+", "1.5", "+-5", "5%%", "12k"] { assert!(parse(s, true).is_err(), "{s}"); }
        assert!(parse("50%", false).is_err());
    }
}
