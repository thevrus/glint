//! Values given as text: absolute, relative, percent of the range, or relative percent.
use crate::{Error, Result};

/// A number as the `glint` command and `glint://` links take it: `250`, `+50`, `60%`, `+10%`.
#[derive(Debug, PartialEq)]
pub enum Value { Abs(i32), Rel(i32), Pct(i32), RelPct(i32) }

pub fn parse(s: &str, pct_ok: bool) -> Result<Value> {
    let (body, pct) = match s.strip_suffix('%') { Some(b) => (b, true), None => (s, false) };
    if pct && !pct_ok { return Err(Error::Range("a plain number")); }
    let n: i32 = body.parse().map_err(|_| Error::Range("number, +n, -n or n%"))?;
    let rel = body.starts_with(['+', '-']);
    Ok(match (rel, pct) { (false, false) => Value::Abs(n), (true, false) => Value::Rel(n), (false, true) => Value::Pct(n), (true, true) => Value::RelPct(n) })
}

/// Target for `v`, clamped to `min..=max`; percent is of that span. `cur` reads the light's
/// current value, and only a relative value calls it, so an absolute one costs no extra read.
pub fn target(v: &Value, min: i32, max: i32, cur: impl FnOnce() -> Result<i32>) -> Result<i32> {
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
pub fn step100(k: i32) -> i32 {
    (k + 50) / 100 * 100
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
