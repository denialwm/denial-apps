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
                    eprintln!("browser: the last searches: {error}");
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
        self.save();
    }

    pub fn add(&mut self, search: String) {
        if let Some(searches) = &mut self.0 {
            put(searches, search.into());
            self.save();
        }
    }

    pub fn remove(&mut self, search: &str) {
        if let Some(searches) = &mut self.0 {
            searches.retain(|one| one != search);
            self.save();
        }
    }

    pub fn clear(&mut self) {
        if self.on() {
            self.turn(true);
        }
    }

    /// The newest `count` with `typed` in them.
    pub fn with(&self, typed: &str, count: usize) -> Vec<SharedString> {
        let typed = typed.to_lowercase();
        self.0
            .iter()
            .flatten()
            .filter(|search| search.to_lowercase().contains(&typed))
            .take(count)
            .cloned()
            .collect()
    }

    fn save(&self) {
        let saved = match &self.0 {
            Some(searches) => {
                let searches: Vec<_> = searches.iter().map(|search| search.as_ref()).collect();
                write(FILE, &Value::from(searches).to_string())
            }
            None => data_directory()
                .and_then(|data| std::fs::remove_file(data.join(FILE)))
                .or_else(|error| match error.kind() {
                    io::ErrorKind::NotFound => Ok(()),
                    _ => Err(error),
                }),
        };
        if let Err(error) = saved {
            eprintln!("browser: keeping the searches: {error}");
        }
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
