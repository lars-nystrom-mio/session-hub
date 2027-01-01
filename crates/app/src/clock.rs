//! When something was said or done, in the PC's own time zone. Times are seconds since 1970, and 0 is unknown.
use chrono::{DateTime, Datelike, Local, NaiveDate};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn local(at: u64) -> Option<DateTime<Local>> {
    let at = i64::try_from(at).ok().filter(|t| *t > 0)?;
    Some(DateTime::from_timestamp(at, 0)?.with_timezone(&Local))
}

pub fn now() -> u64 {
    let since_1970 = SystemTime::now().duration_since(UNIX_EPOCH);
    since_1970.map_or(0, |d| d.as_secs())
}

/// How long until the next day begins.
pub fn to_midnight() -> Duration {
    let now = Local::now().naive_local();
    let next = now.date().succ_opt().and_then(|d| d.and_hms_opt(0, 0, 1));
    let left = next.and_then(|n| (n - now).to_std().ok());
    left.unwrap_or(Duration::from_secs(3600))
}

/// `14:05`
pub fn time(at: u64) -> String {
    local(at).map_or_else(String::new, |t| t.format("%H:%M").to_string())
}

/// `30 Dec 14:05`
pub fn day_and_time(at: u64) -> String {
    local(at).map_or_else(String::new, |t| t.format("%-d %b %H:%M").to_string())
}

/// `Wednesday 30 December 2026, 14:05:32`
pub fn exact(at: u64) -> String {
    local(at).map_or_else(String::new, |t| {
        t.format("%A %-d %B %Y, %H:%M:%S").to_string()
    })
}

/// The day that begins between two moments, or nothing if it is the same. Where the one before isn't known, today
/// goes without saying.
pub fn new_day(before: u64, at: u64, now: u64) -> String {
    let day = |t| local(t).map(|t| t.date_naive());
    let Some(this) = day(at) else {
        return String::new();
    };
    match day(before).or(day(now)) {
        Some(other) if other == this => String::new(),
        _ => in_words(this, day(now)),
    }
}

fn in_words(day: NaiveDate, today: Option<NaiveDate>) -> String {
    let this_year = today.is_some_and(|t| t.year() == day.year());
    let form = if this_year {
        "%A %-d %B"
    } else {
        "%A %-d %B %Y"
    };
    day.format(form).to_string()
}

/// How long something has waited since a moment in microseconds, and whether that is long.
pub fn waited(since: u64, now: u64) -> (String, bool) {
    let since = since / 1_000_000;
    // What a session began to wait for before this app was written has no time.
    let known = local(since).is_some_and(|t| t.year() > 2000);
    let time = took(since, now).filter(|_| known && now >= since + 60);
    let text = time.map_or_else(String::new, |t| format!("Waited {t}"));
    (text, known && now >= since + 3600)
}

/// `30 December`, with the year when it is another.
pub fn day(at: u64, now: u64) -> String {
    local(at).map_or_else(String::new, |t| {
        let same = local(now).is_some_and(|n| n.year() == t.year());
        let form = if same { "%-d %B" } else { "%-d %B %Y" };
        t.format(form).to_string()
    })
}

/// `28 December to 31 December`, or `31 December, 09:05 to 17:20` within a day. `from` is 0 when nobody knows.
pub fn span(from: u64, to: u64, now: u64) -> String {
    let (first, last) = (day(from, now), day(to, now));
    match first.as_str() {
        "" => format!("Until {last}"),
        _ if first == last => format!("{first}, {} to {}", time(from), time(to)),
        _ => format!("{first} to {last}"),
    }
}

/// How long something took: `25 s`, `4 min` or `1 h 20 min`. Nothing for what was over in a moment.
pub fn took(from: u64, to: u64) -> Option<String> {
    let s = to.checked_sub(from).filter(|_| from > 0)?;
    let minutes = (s + 30) / 60;
    Some(match s {
        0..10 => return None,
        10..60 => format!("{s} s"),
        _ if minutes < 60 => format!("{minutes} min"),
        _ if minutes % 60 == 0 => format!("{} h", minutes / 60),
        _ => format!("{} h {} min", minutes / 60, minutes % 60),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// Whatever the time zone of the machine is.
    fn at(day: u32, hour: u32, minute: u32) -> u64 {
        let t = Local.with_ymd_and_hms(2026, 12, day, hour, minute, 7);
        t.unwrap().timestamp() as u64
    }

    #[test]
    fn a_moment() {
        assert_eq!(time(at(30, 9, 5)), "09:05");
        assert_eq!(exact(at(30, 9, 5)), "Wednesday 30 December 2026, 09:05:07");
        assert_eq!([time(0), exact(0)], ["", ""]);
    }

    #[test]
    fn a_new_day() {
        let (now, year) = (at(30, 12, 0), 365 * 24 * 3600);
        assert_eq!(
            new_day(at(29, 23, 59), at(30, 0, 1), now),
            "Wednesday 30 December"
        );
        assert_eq!(new_day(at(30, 0, 1), at(30, 23, 0), now), "");
        // The first one in the conversation.
        assert_eq!(new_day(0, at(30, 9, 0), now), "");
        assert_eq!(new_day(0, at(29, 9, 0), now), "Tuesday 29 December");
        assert_eq!(
            new_day(0, at(29, 9, 0), now + year),
            "Tuesday 29 December 2026"
        );
        assert_eq!(new_day(at(29, 9, 0), 0, now), "");
    }

    #[test]
    fn has_waited() {
        let now = at(30, 12, 0);
        let after = |s: u64| waited((now - s) * 1_000_000, now);
        assert_eq!(after(59), (String::new(), false));
        assert_eq!(after(300), ("Waited 5 min".into(), false));
        assert_eq!(after(7200), ("Waited 2 h".into(), true));
        assert_eq!(waited(0, now), (String::new(), false));
        assert_eq!(waited(3, now), (String::new(), false));
    }

    #[test]
    fn from_one_day_to_another() {
        let (early, late, next) = (at(30, 9, 5), at(30, 17, 20), at(31, 8, 0));
        assert_eq!(span(early, late, next), "30 December, 09:05 to 17:20");
        assert_eq!(span(early, next, next), "30 December to 31 December");
        assert_eq!(span(0, next, next), "Until 31 December");
        assert_eq!(day(early, next + 366 * 24 * 3600), "30 December 2026");
    }

    #[test]
    fn how_long() {
        let after = |s: u64| took(1000, 1000 + s);
        assert_eq!(after(9), None);
        assert_eq!(after(59).unwrap(), "59 s");
        assert_eq!(after(89).unwrap(), "1 min");
        assert_eq!(after(3590).unwrap(), "1 h");
        assert_eq!(after(4800).unwrap(), "1 h 20 min");
        assert_eq!([took(0, 1000), took(1000, 900)], [None, None]);
    }
}
