//! What a new message sounds like: Denial's `sound.messageTone`, handed to
//! deniald, which plays the sound of every notification.

use std::path::Path;

use serde_json::Value;

/// The message tone of a phone, from the denial-sounds package.
const DEFAULT: &str = "/usr/share/sounds/denial/notifications/Message.wav";

/// The file a new message plays, none for silence. `""` is the default tone
/// and so is a file that is gone; `"none"` is silence, and so is a default
/// that is not installed: a message never takes the sound of the other
/// notifications.
pub fn of(settings: &Value) -> Option<String> {
    choose(&settings["sound"]["messageTone"], DEFAULT)
}

fn choose(tone: &Value, default: &str) -> Option<String> {
    let there = |path: &&str| path.starts_with('/') && Path::new(path).is_file();
    match tone.as_str() {
        Some("none") => None,
        tone => tone
            .filter(there)
            .or_else(|| Some(default).filter(there))
            .map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn follows_the_setting_as_far_as_it_can_play() {
        let default = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        let own = concat!(env!("CARGO_MANIFEST_DIR"), "/README.md");
        let choose = |tone: Value| choose(&tone, default);
        assert_eq!(choose(json!(own)).as_deref(), Some(own));
        for tone in [
            json!(""),
            Value::Null,
            json!(5),
            json!("/gone.ogg"),
            json!("a.ogg"),
        ] {
            assert_eq!(choose(tone).as_deref(), Some(default));
        }
        // A folder is no tone.
        assert_eq!(choose(json!("/")).as_deref(), Some(default));
        assert_eq!(choose(json!("none")), None);
        assert_eq!(super::choose(&json!(""), "/gone.wav"), None);
        assert_eq!(of(&json!({"sound": {"messageTone": "none"}})), None);
        assert_eq!(
            of(&json!({"sound": {"messageTone": own}})).as_deref(),
            Some(own)
        );
    }
}
