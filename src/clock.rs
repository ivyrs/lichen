//! Clock formatting for the top strip. GPUI-free; the view lives in `ui`.

use jiff::Zoned;
use jiff::fmt::strtime;

/// Checks that `format` is a `strftime` format `jiff` can use, by
/// formatting a fixed time with it.
pub fn check(format: &str) -> Result<(), String> {
    let sample: Zoned = "2026-12-14T18:22:05+00:00[UTC]"
        .parse()
        .map_err(|error: jiff::Error| error.to_string())?;
    strtime::format(format, &sample)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// `time` in `format`. Formats are checked when the config loads, so the
/// fallback only covers what a check cannot catch.
pub fn format(time: &Zoned, format: &str) -> String {
    strtime::format(format, time).unwrap_or_else(|_| time.strftime("%H:%M").to_string())
}

/// The machine's hostname, from the kernel.
pub fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_owned())
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "localhost".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_bark_style_time_and_date() -> Result<(), jiff::Error> {
        let time: Zoned = "2026-12-03T09:05:00[UTC]".parse()?;
        assert_eq!(format(&time, "%H:%M"), "09:05");
        assert_eq!(format(&time, "%a %-d %b"), "Thu 3 Dec");
        Ok(())
    }

    #[test]
    fn checks_formats() {
        assert!(check("%H:%M").is_ok());
        assert!(check("%A %-d %B %Y").is_ok());
        assert!(check("%!").is_err());
    }

    #[test]
    fn hostname_is_never_empty() {
        assert!(!hostname().is_empty());
    }
}
