//! What was searched for, newest first. It is off until it is turned on in
//! the settings: its file is there only while it is on.

use std::io;

use gpui::SharedString;
use serde_json::Value;

use crate::tabs::{data_directory, write};

const FILE: &str = "searches.json";
/// How many are kept.
const KEPT: usize = 200;

/// The searches, or none while they are not kept.
pub struct Searches(Option<Vec<SharedString>>);

impl Searches {
    pub fn load() -> Self {
        match data_directory().and_then(|data| std::fs::read_to_string(data.join(FILE))) {
            Ok(text) => Self(Some(parse(&text))),
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    eprintln!("vector5: the last searches: {error}");
                }
                Self(None)
            }
        }
    }

    pub fn on(&self) -> bool {
        self.0.is_some()
    }

    /// Turning it off deletes what was kept.
    pub fn turn(&mut self, on: bool) {
        self.0 = on.then(Vec::new);
    }

    pub fn add(&mut self, search: String) -> bool {
        if let Some(searches) = &mut self.0 {
            put(searches, search.into());
            true
        } else {
            false
        }
    }

    pub fn remove(&mut self, search: &str) -> bool {
        if let Some(searches) = &mut self.0 {
            let before = searches.len();
            searches.retain(|one| one != search);
            searches.len() != before
        } else {
            false
        }
    }

    pub fn clear(&mut self) -> bool {
        if self.on() {
            self.turn(true);
            true
        } else {
            false
        }
    }

    /// The newest `count` with `typed` in them.
    pub fn with(&self, typed: &str, count: usize) -> Vec<SharedString> {
        let Some(searches) = &self.0 else {
            return Vec::new();
        };
        if typed.is_empty() {
            return searches.iter().take(count).cloned().collect();
        }
        let typed = typed.to_lowercase();
        searches
            .iter()
            .filter(|search| search.to_lowercase().contains(&typed))
            .take(count)
            .cloned()
            .collect()
    }

    /// Serialized snapshot to write on a background thread (`None` removes the file).
    pub fn snapshot(&self) -> Option<String> {
        self.0.as_ref().map(|searches| {
            let searches: Vec<_> = searches.iter().map(|search| search.as_ref()).collect();
            Value::from(searches).to_string()
        })
    }
}

/// Writes or removes `searches.json` on disk.
pub fn write_snapshot(saved: Option<String>) {
    let result = match saved {
        Some(text) => write(FILE, &text),
        None => data_directory()
            .and_then(|data| std::fs::remove_file(data.join(FILE)))
            .or_else(|error| match error.kind() {
                io::ErrorKind::NotFound => Ok(()),
                _ => Err(error),
            }),
    };
    if let Err(error) = result {
        eprintln!("vector5: keeping the searches: {error}");
    }
}

/// Puts a search first, and only there.
fn put(searches: &mut Vec<SharedString>, search: SharedString) {
    searches.retain(|one| one.to_lowercase() != search.to_lowercase());
    searches.insert(0, search);
    searches.truncate(KEPT);
}

fn parse(text: &str) -> Vec<SharedString> {
    let searches: Vec<String> = serde_json::from_str(text).unwrap_or_default();
    searches.into_iter().map(SharedString::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_made_again_comes_first() {
        let mut searches = parse(r#"["cats","red pandas","dogs"]"#);
        put(&mut searches, "Dogs".into());
        assert_eq!(searches, ["Dogs", "cats", "red pandas"]);
        let searches = Searches(Some(searches));
        assert_eq!(searches.with("PANDA", 5), ["red pandas"]);
        assert_eq!(searches.with("", 2), ["Dogs", "cats"]);
        assert!(Searches(None).with("", 5).is_empty());
    }

    #[test]
    fn no_more_are_kept_than_should_be() {
        let mut searches = Vec::new();
        for at in 0..KEPT + 5 {
            put(&mut searches, at.to_string().into());
        }
        assert_eq!(searches.len(), KEPT);
        assert_eq!(searches[0], (KEPT + 4).to_string());
    }
}
