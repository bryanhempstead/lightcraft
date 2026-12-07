//! One place for the app's own clock text (Bryan, 2026-12-07: "use a 12 hour clock and have it changeable in the
//! settings"): `2:02 pm` or `14:02`, by Settings ▸ General ▸ clock. (`AppSettings::clock_24h`, 12 hour by default).
//!
//! Used by the moment headers and the camera offsets ([`crate::moments_ui`]); other time displays can move to it
//! one at a time.

/// `hour` (0–23) and `minute` as `2:02 pm` (12 hour) or `14:02` (24 hour).
pub fn time(hour: u32, minute: u32, h24: bool) -> String {
    let (hour, minute) = (hour % 24, minute % 60);
    if h24 {
        return format!("{hour:02}:{minute:02}");
    }
    let (h12, ap) = match hour {
        0 => (12, "am"),
        1..=11 => (hour, "am"),
        12 => (12, "pm"),
        _ => (hour - 12, "pm"),
    };
    format!("{h12}:{minute:02} {ap}")
}

/// A span of seconds as the offsets show it: `+47 s`, `−2:05` (minutes and seconds), `+1:00:03` (with hours).
pub fn offset(secs: i64) -> String {
    let sign = if secs < 0 { '−' } else { '+' };
    let a = secs.unsigned_abs();
    match a {
        0..=119 => format!("{sign}{a} s"),
        120..=3599 => format!("{sign}{}:{:02}", a / 60, a % 60),
        _ => format!("{sign}{}:{:02}:{:02}", a / 3600, a % 3600 / 60, a % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twelve_and_twenty_four_hour_forms() {
        assert_eq!(time(14, 2, false), "2:02 pm");
        assert_eq!(time(14, 2, true), "14:02");
        assert_eq!(time(0, 5, false), "12:05 am");
        assert_eq!(time(12, 0, false), "12:00 pm");
        assert_eq!(time(9, 30, false), "9:30 am");
        assert_eq!(time(0, 5, true), "00:05");
    }

    #[test]
    fn offsets_read_short() {
        assert_eq!(offset(47), "+47 s");
        assert_eq!(offset(-3), "−3 s");
        assert_eq!(offset(0), "+0 s");
        assert_eq!(offset(-125), "−2:05");
        assert_eq!(offset(3603), "+1:00:03");
    }
}
