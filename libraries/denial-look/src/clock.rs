//! How the apps write the time of day: as the shell's clocks do, on the
//! 24-hour or the 12-hour clock, whichever Denial's
//! `localization.twentyFourHourClock` says. `Look::load` takes it with the
//! language, so it follows the settings as they do.

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use crate::words::{Language, language};

static TWELVE_HOUR: AtomicBool = AtomicBool::new(false);

/// Whether times are written on the 24-hour clock, as Denial's settings last
/// said.
pub fn twenty_four_hour() -> bool {
    !TWELVE_HOUR.load(Ordering::Relaxed)
}

/// Settings that do not say mean the 24-hour clock, as in the shell.
pub(crate) fn follow(settings: &Value) {
    let twenty_four = settings["localization"]["twentyFourHourClock"].as_bool();
    TWELVE_HOUR.store(twenty_four == Some(false), Ordering::Relaxed);
}

/// "17:45", or "5:45 PM" on the 12-hour clock.
pub fn time(hour: i32, minute: i32) -> String {
    write(hour, minute, twenty_four_hour(), language())
}

fn write(hour: i32, minute: i32, twenty_four: bool, language: Language) -> String {
    if twenty_four {
        return format!("{hour:02}:{minute:02}");
    }
    let morning = hour < 12;
    let hour = match hour % 12 {
        0 => 12,
        hour => hour,
    };
    match (language, morning) {
        (Language::English, true) => format!("{hour}:{minute:02} AM"),
        (Language::English, false) => format!("{hour}:{minute:02} PM"),
        (Language::Chinese, true) => format!("上午{hour}:{minute:02}"),
        (Language::Chinese, false) => format!("下午{hour}:{minute:02}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn times_read_on_either_clock() {
        let english = |hour, minute| write(hour, minute, false, Language::English);
        assert_eq!(english(0, 5), "12:05 AM");
        assert_eq!(english(9, 30), "9:30 AM");
        assert_eq!(english(12, 0), "12:00 PM");
        assert_eq!(english(17, 59), "5:59 PM");
        assert_eq!(write(17, 59, false, Language::Chinese), "下午5:59");
        assert_eq!(write(0, 5, false, Language::Chinese), "上午12:05");
        for language in [Language::English, Language::Chinese] {
            assert_eq!(write(17, 59, true, language), "17:59");
            assert_eq!(write(0, 5, true, language), "00:05");
        }
    }

    #[test]
    fn follows_denials_setting() {
        let clock = |settings| {
            follow(&settings);
            twenty_four_hour()
        };
        assert!(!clock(
            json!({ "localization": { "twentyFourHourClock": false } })
        ));
        assert!(clock(
            json!({ "localization": { "twentyFourHourClock": true } })
        ));
        // Unset, as in the shell.
        assert!(!clock(
            json!({ "localization": { "twentyFourHourClock": false } })
        ));
        assert!(clock(json!({})));
    }
}
