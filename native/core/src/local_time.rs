//! Times as 1.0.0 showed them (`src/components/time.ts`), in this computer's
//! time zone. Inputs are seconds since the Unix epoch, as the inbox gives
//! them. Wording follows the 1.0.0 app in English ("Yesterday", "Oct 12",
//! "3:05 PM").
use jiff::{Timestamp, Zoned, civil::Date, tz::TimeZone};

/// The computer's time zone; UTC if it cannot be found.
pub fn system_zone() -> TimeZone {
    TimeZone::try_system().unwrap_or(TimeZone::UTC)
}

fn now() -> Timestamp {
    Timestamp::now()
}

fn zoned(at: i64, tz: &TimeZone) -> Option<Zoned> {
    Some(Timestamp::from_second(at).ok()?.to_zoned(tz.clone()))
}

fn days_between(earlier: Date, later: Date) -> i64 {
    earlier
        .until(later)
        .map_or(0, |span| i64::from(span.get_days()))
}

fn clock(z: &Zoned) -> String {
    z.strftime("%-I:%M %p").to_string()
}

fn month_day(z: &Zoned) -> String {
    z.strftime("%b %-d").to_string()
}

fn full_day(z: &Zoned) -> String {
    z.strftime("%A, %B %-d").to_string()
}

/// Whole days from `at`'s date to today's, both local.
fn days_ago(at: &Zoned, now: &Zoned) -> i64 {
    days_between(at.date(), now.date())
}

/// Compact age for a list row: now, 5m, 1h, Yesterday, Tue, Oct 12.
pub fn short_time(at: i64) -> String {
    short_time_at(at, now(), &system_zone())
}

/// "Today", "Yesterday" or "Tuesday, October 12", for day dividers.
pub fn day_label(at: i64) -> String {
    day_label_at(at, now(), &system_zone())
}

/// As [`day_label`], with the year when it isn't this one: for lists that
/// may go back years.
pub fn day_label_year(at: i64) -> String {
    day_label_year_at(at, now(), &system_zone())
}

/// For times in order, whether each is on another local day than the one
/// before it; the first always is. Finds the time zone once for them all.
pub fn new_days(times: impl IntoIterator<Item = i64>) -> Vec<bool> {
    let tz = system_zone();
    let mut last = None;
    (times.into_iter())
        .map(|at| {
            let day = zoned(at, &tz).map(|z| z.date());
            last.replace(day) != Some(day)
        })
        .collect()
}

/// The time of day, such as "3:05 PM".
pub fn clock_time(at: i64) -> String {
    zoned(at, &system_zone()).map_or_else(String::new, |z| clock(&z))
}

/// A full date and time, such as "Oct 12, 2026, 3:05 PM".
pub fn date_time(at: i64) -> String {
    zoned(at, &system_zone()).map_or_else(String::new, |z| {
        z.strftime("%b %-d, %Y, ").to_string() + &clock(&z)
    })
}

/// A full date, such as "Oct 12, 2026".
pub fn date(at: i64) -> String {
    zoned(at, &system_zone()).map_or_else(String::new, |z| z.strftime("%b %-d, %Y").to_string())
}

/// "Today at 3:05 PM", "Yesterday at 3:05 PM" or "Oct 12, 3:05 PM".
pub fn message_time(at: i64) -> String {
    message_time_at(at, now(), &system_zone())
}

/// "Just now", "5 minutes ago", "2 hours ago", "Yesterday" or "Oct 12".
pub fn relative_time(at: i64) -> String {
    relative_time_at(at, now(), &system_zone())
}

/// Whether two times fall on the same local day.
pub fn same_day(a: i64, b: i64) -> bool {
    let tz = system_zone();
    match (zoned(a, &tz), zoned(b, &tz)) {
        (Some(a), Some(b)) => a.date() == b.date(),
        _ => false,
    }
}

fn minutes_since(at: i64, now: Timestamp) -> i64 {
    (now.as_second() - at).div_euclid(60)
}

pub(crate) fn short_time_at(at: i64, now: Timestamp, tz: &TimeZone) -> String {
    let Some(date) = zoned(at, tz) else {
        return String::new();
    };
    let minutes = minutes_since(at, now);
    if minutes < 1 {
        return "now".into();
    }
    if minutes < 60 {
        return format!("{minutes}m");
    }
    let days = days_ago(&date, &now.to_zoned(tz.clone()));
    match days {
        0 => format!("{}h", minutes / 60),
        1 => "Yesterday".into(),
        2..=6 => date.strftime("%a").to_string(),
        _ => month_day(&date),
    }
}

pub(crate) fn day_label_at(at: i64, now: Timestamp, tz: &TimeZone) -> String {
    let Some(date) = zoned(at, tz) else {
        return String::new();
    };
    match days_ago(&date, &now.to_zoned(tz.clone())) {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => full_day(&date),
    }
}

pub(crate) fn day_label_year_at(at: i64, now: Timestamp, tz: &TimeZone) -> String {
    let label = day_label_at(at, now, tz);
    match zoned(at, tz) {
        Some(date) if days_ago(&date, &now.to_zoned(tz.clone())) > 1 => {
            let year = date.year();
            if year == now.to_zoned(tz.clone()).year() {
                label
            } else {
                format!("{label}, {year}")
            }
        }
        _ => label,
    }
}

pub(crate) fn message_time_at(at: i64, now: Timestamp, tz: &TimeZone) -> String {
    let Some(date) = zoned(at, tz) else {
        return String::new();
    };
    let time = clock(&date);
    match days_ago(&date, &now.to_zoned(tz.clone())) {
        0 => format!("Today at {time}"),
        1 => format!("Yesterday at {time}"),
        _ => format!("{}, {time}", month_day(&date)),
    }
}

pub(crate) fn relative_time_at(at: i64, now: Timestamp, tz: &TimeZone) -> String {
    let Some(date) = zoned(at, tz) else {
        return String::new();
    };
    let minutes = minutes_since(at, now);
    if minutes < 1 {
        return "Just now".into();
    }
    if minutes < 60 {
        let s = if minutes == 1 { "" } else { "s" };
        return format!("{minutes} minute{s} ago");
    }
    let hours = minutes / 60;
    if hours < 24 {
        let s = if hours == 1 { "" } else { "s" };
        return format!("{hours} hour{s} ago");
    }
    if day_label_at(at, now, tz) == "Yesterday" {
        "Yesterday".into()
    } else {
        month_day(&date)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, tz: &TimeZone) -> i64 {
        text.parse::<jiff::civil::DateTime>()
            .unwrap()
            .to_zoned(tz.clone())
            .unwrap()
            .timestamp()
            .as_second()
    }

    fn zones() -> Vec<TimeZone> {
        let mut zones = vec![TimeZone::UTC, TimeZone::fixed(jiff::tz::offset(10))];
        // A zone with daylight saving, where the database is present.
        if let Ok(sydney) = TimeZone::get("Australia/Sydney") {
            zones.push(sydney);
        }
        zones
    }

    #[test]
    fn days_of_a_long_list_carry_their_year() {
        let tz = TimeZone::UTC;
        let now: Timestamp = "2027-01-01T09:00:00Z".parse().unwrap();
        let at = |t: &str| t.parse::<Timestamp>().unwrap().as_second();
        let label = |t: &str| day_label_year_at(at(t), now, &tz);
        assert_eq!(label("2027-01-01T01:00:00Z"), "Today");
        assert_eq!(label("2026-12-31T23:00:00Z"), "Yesterday");
        assert_eq!(label("2026-12-24T23:00:00Z"), "Thursday, December 24, 2026");
        let days = new_days(
            [
                "2026-06-01T12:00:00Z",
                "2026-06-01T12:01:00Z",
                "2026-06-09T12:00:00Z",
            ]
            .map(at),
        );
        assert_eq!(days, [true, false, true]);
    }

    #[test]
    fn short_times_like_1_0_0() {
        for tz in zones() {
            let now = Timestamp::from_second(at("2026-12-16T15:30:00", &tz)).unwrap();
            let t = |s: &str| short_time_at(at(s, &tz), now, &tz);
            assert_eq!(t("2026-12-16T15:29:30"), "now");
            assert_eq!(t("2026-12-16T15:25:00"), "5m");
            assert_eq!(t("2026-12-16T13:00:00"), "2h");
            assert_eq!(t("2026-12-16T00:10:00"), "15h");
            assert_eq!(t("2026-12-15T23:59:00"), "Yesterday");
            assert_eq!(t("2026-12-15T01:00:00"), "Yesterday");
            assert_eq!(t("2026-12-14T12:00:00"), "Mon");
            assert_eq!(t("2026-12-10T12:00:00"), "Thu");
            assert_eq!(t("2026-12-09T12:00:00"), "Dec 9");
            assert_eq!(t("2025-10-12T12:00:00"), "Oct 12");
            // A clock slightly ahead of the website.
            assert_eq!(t("2026-12-16T15:31:00"), "now");
        }
    }

    #[test]
    fn day_labels_and_message_times() {
        for tz in zones() {
            let now = Timestamp::from_second(at("2026-12-16T09:00:00", &tz)).unwrap();
            let d = |s: &str| day_label_at(at(s, &tz), now, &tz);
            let m = |s: &str| message_time_at(at(s, &tz), now, &tz);
            assert_eq!(d("2026-12-16T00:00:00"), "Today");
            assert_eq!(d("2026-12-15T23:59:59"), "Yesterday");
            assert_eq!(d("2026-10-12T08:00:00"), "Monday, October 12");
            assert_eq!(m("2026-12-16T15:05:00"), "Today at 3:05 PM");
            assert_eq!(m("2026-12-15T00:07:00"), "Yesterday at 12:07 AM");
            assert_eq!(m("2026-10-02T12:30:00"), "Oct 2, 12:30 PM");
        }
    }

    #[test]
    fn relative_times() {
        for tz in zones() {
            let now = Timestamp::from_second(at("2026-12-16T12:00:00", &tz)).unwrap();
            let r = |s: &str| relative_time_at(at(s, &tz), now, &tz);
            assert_eq!(r("2026-12-16T11:59:30"), "Just now");
            assert_eq!(r("2026-12-16T11:59:00"), "1 minute ago");
            assert_eq!(r("2026-12-16T11:15:00"), "45 minutes ago");
            assert_eq!(r("2026-12-16T11:00:00"), "1 hour ago");
            assert_eq!(r("2026-12-15T13:00:00"), "23 hours ago");
            assert_eq!(r("2026-12-15T11:00:00"), "Yesterday");
            assert_eq!(r("2026-12-01T11:00:00"), "Dec 1");
        }
    }

    #[test]
    fn days_follow_the_local_calendar() {
        // 23:30 UTC is already the next day ten hours east.
        let east = TimeZone::fixed(jiff::tz::offset(10));
        let now = Timestamp::from_second(at("2026-12-16T12:00:00", &east)).unwrap();
        let late = at("2026-12-15T23:30:00", &TimeZone::UTC);
        assert_eq!(day_label_at(late, now, &east), "Today");
        assert_eq!(day_label_at(late, now, &TimeZone::UTC), "Yesterday");
        // Out-of-range times show nothing rather than panic.
        assert_eq!(short_time_at(i64::MAX, now, &east), "");
        assert_eq!(message_time_at(i64::MIN, now, &east), "");
    }

    #[test]
    fn the_system_zone_is_found() {
        let _ = system_zone();
        assert!(same_day(0, 0));
        assert!(!clock_time(0).is_empty());
    }
}
