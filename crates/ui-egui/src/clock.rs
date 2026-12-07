//! One place for the app's own clock text (Bryan, 2026-12-07: "use a 12 hour clock and have it changeable in the
//! settings"): `2:02 pm` or `14:02`, by Settings ▸ General ▸ clock. (`AppSettings::clock_24h`, 12 hour by default).
//!
//! Every time of day the UI shows goes through here (Bryan, 2026-12-07: "make every time follow the setting"): the
//! moment headers and camera offsets ([`crate::moments_ui`]), the grid captions and tooltips, the capture. panel and
//! its dialogs ([`crate::time_sync`]), the Quick Look caption, the loupe info overlay, the metadata and history
//! panels, backup lists and the export page's recent list. Display only: stored times, file names, EXIF / XMP and
//! logs keep the 24 hour ISO form.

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

/// `hour`, `minute` and `second` as `3:30:12 pm` (12 hour) or `15:30:12` (24 hour).
pub fn time_s(hour: u32, minute: u32, second: u32, h24: bool) -> String {
    let second = second % 60;
    if h24 {
        return format!("{:02}:{:02}:{second:02}", hour % 24, minute % 60);
    }
    let t = time(hour, minute, false);
    match t.split_once(' ') {
        Some((hm, ap)) => format!("{hm}:{second:02} {ap}"),
        None => t,
    }
}

/// (hour, minute, second) of an ISO time (`2030-06-13T15:42:07`; fractions and zones ignored; a bare date is midnight),
/// `None` when it doesn't parse.
pub fn hms(iso: &str) -> Option<(u32, u32, u32)> {
    let c = lightcraft_catalog::dates::civil(lightcraft_catalog::dates::iso_seconds(iso)?);
    let n = |r: std::ops::Range<usize>| c.get(r).and_then(|v| v.parse::<u32>().ok());
    Some((n(11..13)?, n(14..16)?, n(17..19)?))
}

/// The time of day of an ISO time with seconds (`3:42:07 pm` / `15:42:07`); empty when it doesn't parse.
pub fn iso_time_s(iso: &str, h24: bool) -> String {
    hms(iso).map(|(h, m, s)| time_s(h, m, s, h24)).unwrap_or_default()
}

/// A text the catalog wrote on the 12 hour clock ("March 30, 2022 at 10:11:11 PM", as the export page's recent list
/// keeps it) shown on the 24 hour one when `h24` ("March 30, 2022 at 22:11:11"); anything else comes back unchanged.
pub fn restyle(text: &str, h24: bool) -> String {
    if !h24 {
        return text.to_string();
    }
    let Some((date, clock)) = text.split_once(" at ") else { return text.to_string() };
    let Some((hms, ap)) = clock.rsplit_once(' ') else { return text.to_string() };
    let mut it = hms.split(':').map(|v| v.parse::<u32>().ok());
    let (Some(Some(h)), Some(Some(m)), Some(Some(s)), None) = (it.next(), it.next(), it.next(), it.next()) else { return text.to_string() };
    let pm = match ap.to_ascii_lowercase().as_str() {
        "pm" => true,
        "am" => false,
        _ => return text.to_string(),
    };
    if !(1..=12).contains(&h) {
        return text.to_string();
    }
    format!("{date} at {}", time_s(h % 12 + if pm { 12 } else { 0 }, m, s, true))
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
    fn seconds_follow_the_clock_too() {
        assert_eq!(time_s(15, 30, 12, false), "3:30:12 pm");
        assert_eq!(time_s(15, 30, 12, true), "15:30:12");
        assert_eq!(time_s(0, 5, 9, false), "12:05:09 am");
        assert_eq!(iso_time_s("2030-06-13T15:42:07", false), "3:42:07 pm");
        assert_eq!(iso_time_s("2030-06-13T15:42:07.5-04:00", true), "15:42:07");
        assert_eq!(iso_time_s("nope", true), "");
    }

    #[test]
    fn a_stored_12_hour_text_restyles_to_24() {
        assert_eq!(restyle("March 30, 2022 at 10:11:11 PM", true), "March 30, 2022 at 22:11:11");
        assert_eq!(restyle("March 30, 2022 at 12:00:00 AM", true), "March 30, 2022 at 00:00:00");
        assert_eq!(restyle("March 30, 2022 at 12:00:00 PM", true), "March 30, 2022 at 12:00:00");
        assert_eq!(restyle("March 30, 2022 at 10:11:11 PM", false), "March 30, 2022 at 10:11:11 PM");
        assert_eq!(restyle("July 4, 2022", true), "July 4, 2022");
        assert_eq!(restyle("someday at noon", true), "someday at noon");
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
