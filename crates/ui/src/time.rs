//! Dates the way GitHub writes them.

use std::sync::atomic::{AtomicBool, Ordering};

static FULL_DATES: AtomicBool = AtomicBool::new(false);
static TWELVE_HOUR: AtomicBool = AtomicBool::new(false);

/// Switches whether `ago`, `ago_unix` and `short_ago` show full local dates instead of relative ones.
pub fn set_full_dates(full: bool) {
    FULL_DATES.store(full, Ordering::Relaxed);
}

pub fn full_dates() -> bool {
    FULL_DATES.load(Ordering::Relaxed)
}

/// Switches whether formatted times use 12-hour ("2:05 PM") instead of 24-hour ("14:05") clocks.
pub fn set_twelve_hour(twelve: bool) {
    TWELVE_HOUR.store(twelve, Ordering::Relaxed);
}

pub fn twelve_hour() -> bool {
    TWELVE_HOUR.load(Ordering::Relaxed)
}

/// Unix seconds for "2026-12-23T01:02:03Z". GitHub always sends UTC.
pub fn parse(text: &str) -> Option<i64> {
    let number = |r: std::ops::Range<usize>| text.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (h, min, s) = (number(11..13)?, number(14..16)?, number(17..19)?);
    // Days since 1970, counting years from March so that leap days come last.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let of_era = y - era * 400;
    let of_year = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    Some(days * 86_400 + h * 3600 + min * 60 + s)
}

/// Year, month and day in UTC.
fn date(unix: i64) -> (i64, usize, i64) {
    let z = unix.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month as usize, doy - (153 * mp + 2) / 5 + 1)
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

const LONG_MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Year and month, counted from 1.
pub fn month_of(unix: i64) -> (i32, u32) {
    let (y, m, _) = date(unix);
    (y as i32, m as u32)
}

/// "December 2026"
pub fn month_name(year: i32, month: u32) -> String {
    format!("{} {year}", LONG_MONTHS[(month.clamp(1, 12) - 1) as usize])
}

/// "Dec" for the month in "2026-12-23".
pub fn short_month(day: &str) -> &'static str {
    let month = day.get(5..7).and_then(|m| m.parse::<usize>().ok()).unwrap_or(1);
    MONTHS[month.clamp(1, 12) - 1]
}

/// "December 23rd" for "2026-12-23".
pub fn long_day(day: &str) -> String {
    let number = |r: std::ops::Range<usize>| day.get(r).and_then(|n| n.parse::<usize>().ok()).unwrap_or(1);
    let (month, day) = (number(5..7).clamp(1, 12), number(8..10));
    let ending = match (day % 10, day / 10) {
        (1, n) if n != 1 => "st",
        (2, n) if n != 1 => "nd",
        (3, n) if n != 1 => "rd",
        _ => "th",
    };
    format!("{} {day}{ending}", LONG_MONTHS[month - 1])
}

fn count(n: i64, unit: &str) -> String {
    if n == 1 { format!("1 {unit} ago") } else { format!("{n} {unit}s ago") }
}

/// "2026-12-23", in UTC.
pub fn iso_day(unix: i64) -> String {
    let (y, m, d) = date(unix);
    format!("{y:04}-{m:02}-{d:02}")
}

/// "Dec 3" for a moment, in UTC.
pub fn short_day(unix: i64) -> String {
    let (_, m, d) = date(unix);
    format!("{} {d}", MONTHS[(m - 1).min(11)])
}

/// "Dec 3, 2024". The date as written, whatever the time zone.
pub fn day(text: &str) -> Option<String> {
    let (y, m, d) = date(parse(text)?);
    Some(format!("{} {d}, {y}", MONTHS[(m - 1).min(11)]))
}

/// "3 hours ago", then "yesterday", then "on Dec 3", then "on Dec 3, 2024".
/// When full dates are enabled, returns "26 Dec 2026, 14:05" in local time instead.
pub fn ago(text: &str, now: i64) -> String {
    parse(text).map_or(String::new(), |then| ago_unix(then, now))
}

pub fn ago_unix(then: i64, now: i64) -> String {
    if full_dates() { full_unix(then) } else { relative_unix(then, now) }
}

/// The width of a column of times: `relative` points, or enough for a full date when those are shown.
pub fn column(relative: f32) -> f32 {
    if full_dates() { relative.max(if twelve_hour() { 142. } else { 126. }) } else { relative }
}

/// Always the relative form ("3 hours ago", "yesterday", "on Dec 3").
pub fn relative_unix(then: i64, now: i64) -> String {
    let gone = (now - then).max(0);
    match gone {
        0..60 => "now".into(),
        60..3600 => count(gone / 60, "minute"),
        3600..86_400 => count(gone / 3600, "hour"),
        86_400..172_800 => "yesterday".into(),
        172_800..2_592_000 => count(gone / 86_400, "day"),
        _ => {
            let (y, m, d) = date(then);
            let month = MONTHS[(m - 1).min(11)];
            if y == date(now).0 { format!("on {month} {d}") } else { format!("on {month} {d}, {y}") }
        }
    }
}

fn clock_hm(mins: i64, twelve: bool) -> String {
    let (h, m) = (mins / 60, mins % 60);
    if !twelve {
        return format!("{h:02}:{m:02}");
    }
    let (h12, suffix) = match h {
        0 => (12, "AM"),
        1..=11 => (h, "AM"),
        12 => (12, "PM"),
        _ => (h - 12, "PM"),
    };
    format!("{h12}:{m:02} {suffix}")
}

fn full_unix_at_clock(unix: i64, offset: i64, twelve: bool) -> String {
    let local = unix + offset;
    let (y, m, d) = date(local);
    let mins = local.rem_euclid(86_400) / 60;
    format!("{d} {} {y}, {}", MONTHS[(m - 1).min(11)], clock_hm(mins, twelve))
}

/// "26 Dec 2026, 14:05" (or "26 Dec 2026, 2:05 PM") in the given time zone (`offset` seconds east of UTC).
pub fn full_unix_at(unix: i64, offset: i64) -> String {
    full_unix_at_clock(unix, offset, twelve_hour())
}

/// "26 Dec 2026, 14:05" in local time.
pub fn full_unix(unix: i64) -> String {
    full_unix_at(unix, local_offset_at(unix))
}

fn precise_at_clock(unix: i64, offset: i64, twelve: bool) -> String {
    let local = unix + offset;
    let (y, m, d) = date(local);
    let day_secs = local.rem_euclid(86_400);
    let (h, min, sec) = (day_secs / 3600, (day_secs % 3600) / 60, day_secs % 60);
    let minutes = offset.unsigned_abs() / 60;
    let sign = if offset < 0 { '-' } else { '+' };
    let month = MONTHS[(m - 1).min(11)];
    let time = if !twelve {
        format!("{h:02}:{min:02}:{sec:02}")
    } else {
        let (h12, suffix) = match h {
            0 => (12, "AM"),
            1..=11 => (h, "AM"),
            12 => (12, "PM"),
            _ => (h - 12, "PM"),
        };
        format!("{h12}:{min:02}:{sec:02} {suffix}")
    };
    format!("{d} {month} {y}, {time} UTC{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

fn precise_at(unix: i64, offset: i64) -> String {
    precise_at_clock(unix, offset, twelve_hour())
}

pub fn timestamp(text: &str, now: i64) -> gpui_kit::Div {
    use gpui_kit::{prelude::*, *};
    let Some(then) = parse(text) else { return div() };
    div().child(
        div()
            .id("timestamp")
            .tooltip(move |window, cx| crate::Tooltip::new(precise_at(then, local_offset_at(then))).build(window, cx))
            .child(ago_unix(then, now)),
    )
}

pub fn full(text: &str) -> String {
    parse(text).map_or(String::new(), full_unix)
}

/// The opposite form of `ago_unix`, for tooltips: full date when relative is shown, relative when full is shown.
pub fn other_unix(then: i64, now: i64) -> String {
    if full_dates() { relative_unix(then, now) } else { full_unix(then) }
}

pub fn other(text: &str, now: i64) -> String {
    parse(text).map_or(String::new(), |then| other_unix(then, now))
}

/// "3h ago", "2d ago", "1w ago", then "on Dec 3", as in GitHub's lists of issues.
/// When full dates are enabled, returns "26 Dec 2026, 14:05" in local time instead.
pub fn short_ago(text: &str, now: i64) -> String {
    let Some(then) = parse(text) else { return String::new() };
    if full_dates() {
        return full_unix(then);
    }
    match (now - then).max(0) {
        0..60 => "now".into(),
        gone @ 60..3600 => format!("{}m ago", gone / 60),
        gone @ 3600..86_400 => format!("{}h ago", gone / 3600),
        gone @ 86_400..604_800 => format!("{}d ago", gone / 86_400),
        gone @ 604_800..2_592_000 => format!("{}w ago", gone / 604_800),
        _ => relative_unix(then, now),
    }
}

/// "2m 5s", as GitHub writes how long something took.
pub fn took(seconds: i64) -> String {
    match seconds.max(0) {
        s @ 0..60 => format!("{s}s"),
        s @ 60..3600 => format!("{}m {}s", s / 60, s % 60),
        s @ 3600..86_400 => format!("{}h {}m {}s", s / 3600, s % 3600 / 60, s % 60),
        s => format!("{}d {}h {}m", s / 86_400, s % 86_400 / 3600, s % 3600 / 60),
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Seconds to add to UTC here, at the given timestamp.
#[cfg(unix)]
pub fn local_offset_at(unix: i64) -> i64 {
    #[allow(irrefutable_let_patterns)]
    let Ok(t) = libc::time_t::try_from(unix) else { return 0 };
    // SAFETY: localtime_r only writes to the struct it is given.
    unsafe {
        let mut parts: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&raw const t, &raw mut parts).is_null() {
            return 0;
        }
        parts.tm_gmtoff as i64
    }
}

#[cfg(windows)]
pub fn local_offset_at(unix: i64) -> i64 {
    let Ok(at) = jiff::Timestamp::from_second(unix) else { return 0 };
    i64::from(jiff::tz::TimeZone::system().to_offset(at).seconds())
}

/// Seconds to add to UTC here, now.
pub fn local_offset() -> i64 {
    local_offset_at(now())
}

/// Nine in the morning tomorrow, or next Monday. `offset` is the time zone.
pub fn next_morning(now: i64, offset: i64, monday: bool) -> i64 {
    let today = (now + offset).div_euclid(86_400);
    // Day 0 was a Thursday.
    let days = if monday { 7 - (today + 3).rem_euclid(7) } else { 1 };
    (today + days) * 86_400 + 9 * 3600 - offset
}

/// A time ahead, such as "tomorrow 09:00".
pub fn until(at: i64, now: i64, offset: i64) -> String {
    const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
    let day = |t: i64| (t + offset).div_euclid(86_400);
    let minutes = (at + offset).rem_euclid(86_400) / 60;
    let name = match day(at) - day(now) {
        ..=0 => "today".into(),
        1 => "tomorrow".into(),
        2..=6 => DAYS[(day(at) + 3).rem_euclid(7) as usize].into(),
        n => format!("in {n} days,"),
    };
    format!("{name} {}", clock_hm(minutes, twelve_hour()))
}

/// The heading a row belongs under when a list is grouped by date. `offset` is the time zone.
pub fn day_group(text: &str, now: i64, offset: i64) -> &'static str {
    let Some(then) = parse(text) else { return "Older" };
    match (now + offset).div_euclid(86_400) - (then + offset).div_euclid(86_400) {
        ..=0 => "Today",
        1 => "Yesterday",
        2..=6 => "This week",
        7..=30 => "This month",
        _ => "Older",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_includes_seconds_and_fractional_zone_offsets() {
        assert_eq!(precise_at(1, -12600), "31 Dec 1969, 20:30:01 UTC-03:30");
        assert_eq!(precise_at(59, 20700), "1 Jan 1970, 05:45:59 UTC+05:45");
    }

    #[test]
    fn mornings_are_local() {
        // A Wednesday, 23:30 UTC, which is Thursday 01:30 two hours east.
        let (now, east) = (parse("2026-12-23T23:30:00Z").unwrap(), 2 * 3600);
        assert_eq!(next_morning(now, 0, false), parse("2026-12-24T09:00:00Z").unwrap());
        assert_eq!(next_morning(now, east, false), parse("2026-12-25T07:00:00Z").unwrap());
        assert_eq!(next_morning(now, 0, true), parse("2026-12-28T09:00:00Z").unwrap());
        assert_eq!(until(next_morning(now, east, false), now, east), "tomorrow 09:00");
        assert_eq!(until(next_morning(now, 0, true), now, 0), "Monday 09:00");
        let monday = parse("2026-12-28T08:00:00Z").unwrap();
        assert_eq!(until(next_morning(monday, 0, true), monday, 0), "in 7 days, 09:00");
        assert_eq!(until(monday + 60, monday, 0), "today 08:01");
    }

    #[test]
    fn reads_and_writes_dates() {
        assert_eq!(parse("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse("2024-02-29T12:30:15Z"), Some(1_709_209_815));
        assert_eq!(parse("2026"), None);
        for day in (-800_000..800_000).step_by(911) {
            let (y, m, d) = date(day * 86_400);
            if (1000..=9999).contains(&y) {
                assert_eq!(parse(&format!("{y}-{m:02}-{d:02}T00:00:00Z")), Some(day * 86_400));
            }
        }
    }

    #[test]
    fn names_days_and_months() {
        assert_eq!(month_of(parse("2026-12-31T23:59:59Z").unwrap()), (2026, 12));
        assert_eq!((month_name(2026, 12).as_str(), short_month("2026-02-01")), ("December 2026", "Feb"));
        for (day, says) in [("01", "1st"), ("02", "2nd"), ("03", "3rd"), ("11", "11th"), ("12", "12th"), ("23", "23rd")]
        {
            assert_eq!(long_day(&format!("2026-05-{day}")), format!("May {says}"));
        }
    }

    #[test]
    fn speaks_like_github() {
        let now = parse("2026-12-23T12:00:00Z").unwrap();
        for (when, says) in [
            ("2026-12-23T12:00:30Z", "now"),
            ("2026-12-23T11:59:00Z", "1 minute ago"),
            ("2026-12-23T09:00:00Z", "3 hours ago"),
            ("2026-12-22T10:00:00Z", "yesterday"),
            ("2026-12-10T10:00:00Z", "13 days ago"),
            ("2026-03-05T10:00:00Z", "on Mar 5"),
            ("2024-03-05T10:00:00Z", "on Mar 5, 2024"),
            ("nonsense", ""),
        ] {
            assert_eq!(ago(when, now), says);
        }
        let short = |when| short_ago(when, now);
        assert_eq!([short("2026-12-23T11:55:00Z"), short("2026-12-23T03:00:00Z")], ["5m ago", "9h ago"]);
        assert_eq!([short("2026-12-21T12:00:00Z"), short("2026-12-15T12:00:00Z")], ["2d ago", "1w ago"]);
        assert_eq!(short("2026-04-08T15:10:37Z"), "on Apr 8");
        assert_eq!(day_group("2026-12-22T23:59:00Z", now, 0), "Yesterday");
        assert_eq!(day_group("2026-12-22T23:59:00Z", now, 7200), "Today", "past midnight two hours east");
    }

    #[test]
    fn formats_full_dates_in_local_time() {
        let ts = parse("2026-12-26T12:05:00Z").unwrap();
        assert_eq!(full_unix_at(ts, 0), "26 Dec 2026, 12:05");
        assert_eq!(full_unix_at(ts, 2 * 3600), "26 Dec 2026, 14:05");
        assert_eq!(full_unix_at(ts, -5 * 3600), "26 Dec 2026, 07:05");
        // Crossing midnight backwards.
        let early = parse("2026-01-01T01:30:00Z").unwrap();
        assert_eq!(full_unix_at(early, -2 * 3600), "31 Dec 2025, 23:30");
    }

    #[test]
    fn formats_twelve_hour_clocks_for_midnight_noon_and_afternoon() {
        let midnight = parse("2026-12-26T00:05:00Z").unwrap();
        let noon = parse("2026-12-26T12:05:00Z").unwrap();
        let evening = parse("2026-12-26T21:45:09Z").unwrap();
        assert_eq!(full_unix_at_clock(midnight, 0, true), "26 Dec 2026, 12:05 AM");
        assert_eq!(full_unix_at_clock(noon, 0, true), "26 Dec 2026, 12:05 PM");
        assert_eq!(full_unix_at_clock(evening, 0, true), "26 Dec 2026, 9:45 PM");
        assert_eq!(precise_at_clock(evening, -12600, true), "26 Dec 2026, 6:15:09 PM UTC-03:30");
    }
}
