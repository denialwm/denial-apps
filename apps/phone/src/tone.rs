//! What a new message sounds like: Denial's `sound.messageTone`, handed to
//! deniald, which plays the sound of every notification.

use std::path::Path;

use serde_json::Value;

/// The message tone until another is picked, one of Denial's own.
const DEFAULT: &str = "denial:Message";

/// What a new message plays.
#[derive(Debug, PartialEq, Eq)]
pub enum Tone {
    Silent,
    /// A sound file's absolute path.
    File(String),
    /// One of Denial's own: `denial:` and its name.
    Denial(String),
}

/// The tone `settings` have. `""` is the default one and so is a file that
/// is gone.
pub fn of(settings: &Value) -> Tone {
    match settings["sound"]["messageTone"].as_str() {
        Some("none") => Tone::Silent,
        Some(path) if path.starts_with('/') && Path::new(path).is_file() => Tone::File(path.into()),
        Some(name) if name.starts_with("denial:") => Tone::Denial(name.into()),
        _ => Tone::Denial(DEFAULT.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn follows_the_setting_as_far_as_it_can_play() {
        let of = |tone: Value| of(&json!({"sound": {"messageTone": tone}}));
        let own = concat!(env!("CARGO_MANIFEST_DIR"), "/README.md");
        assert_eq!(of(json!(own)), Tone::File(own.into()));
        assert_eq!(of(json!("denial:Ping")), Tone::Denial("denial:Ping".into()));
        assert_eq!(of(json!("none")), Tone::Silent);
        // A folder is no tone.
        for tone in [
            json!(""),
            Value::Null,
            json!(5),
            json!("/gone.ogg"),
            json!("a.ogg"),
            json!("/"),
        ] {
            assert_eq!(of(tone), Tone::Denial(DEFAULT.into()));
        }
    }
}
