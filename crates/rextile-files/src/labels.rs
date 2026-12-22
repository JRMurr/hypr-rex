//! How sizes, times and paths are written.

use std::time::SystemTime;

use jiff::{Timestamp, Zoned, tz::TimeZone};

const UNIT: f64 = 1024.;
const UNITS: [&str; 6] = ["", "k", "M", "G", "T", "P"];
/// Below this a size has a decimal.
const DECIMAL_BELOW: f64 = 9.95;
/// Rounded, this and more reads better in the next unit.
const NEXT_UNIT_FROM: f64 = 999.5;

/// A size in at most four characters.
pub fn size(bytes: u64) -> String {
    let mut amount = bytes as f64;
    let mut units = UNITS.iter();
    let mut unit = units.next().unwrap_or(&"");
    while amount >= NEXT_UNIT_FROM {
        let Some(next) = units.next() else { break };
        amount /= UNIT;
        unit = next;
    }

    if unit.is_empty() || amount >= DECIMAL_BELOW {
        return format!("{amount:.0}{unit}");
    }
    format!("{amount:.1}{unit}")
}

/// A time as `ls` writes it: with the year instead of the hour, unless it is this year.
pub fn date(time: SystemTime, now: &Zoned) -> String {
    let Ok(time) = Timestamp::try_from(time) else {
        return String::new();
    };
    let time = time.to_zoned(now.time_zone().clone());
    let format = if time.year() == now.year() {
        "%b %e %H:%M"
    } else {
        "%b %e  %Y"
    };
    time.strftime(format).to_string()
}

pub fn now() -> Zoned {
    Timestamp::now().to_zoned(TimeZone::system())
}

/// `path` with `~` for the home directory.
pub fn short(path: &str, home: Option<&str>) -> String {
    let home = home.map(|home| home.trim_end_matches('/'));
    match home.and_then(|home| path.strip_prefix(home)) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => path.into(),
    }
}

#[cfg(test)]
mod tests {
    use hegel::generators::integers;
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;

    #[hegel::test]
    fn a_size_is_short_and_close(tc: hegel::TestCase) {
        let bytes = tc.draw(integers::<u64>()) >> tc.draw(integers::<u32>().max_value(63));
        let written = size(bytes);
        if bytes < 999 << 50 {
            assert!(written.len() <= 4, "{written}");
        }

        let unit = UNITS
            .iter()
            .rposition(|unit| written.ends_with(unit))
            .unwrap();
        let amount: f64 = written.trim_end_matches(UNITS[unit]).parse().unwrap();
        let read = amount * UNIT.powi(unit as i32);
        assert!(
            (read - bytes as f64).abs() <= bytes as f64 * 0.06,
            "{written}"
        );
    }

    #[test]
    fn sizes_read_as_in_rex() {
        assert_eq!(
            [435, 1078, 10_300, 188_000].map(size),
            ["435", "1.1k", "10k", "184k"]
        );
    }

    #[test]
    fn another_year_replaces_the_hour() {
        let now = "2026-12-22T14:00:00Z".parse::<Timestamp>().unwrap();
        // By name it would need the system's time zones, which a sandbox lacks.
        let now = now.to_zoned(TimeZone::UTC);
        let at = |time: &str| {
            let time: Timestamp = time.parse().unwrap();
            date(
                UNIX_EPOCH + Duration::from_secs(time.as_second() as u64),
                &now,
            )
        };
        assert_eq!(at("2026-12-02T09:05:00Z"), "Dec  2 09:05");
        assert_eq!(at("2025-12-31T23:59:00Z"), "Dec 31  2025");
    }

    #[test]
    fn only_home_itself_is_shortened() {
        let short = |path| short(path, Some("/home/ann"));
        assert_eq!(short("/home/ann"), "~");
        assert_eq!(short("/home/ann/notes"), "~/notes");
        assert_eq!(short("/home/anna"), "/home/anna");
    }
}
