//! The tabs that were closed, to bring back, for as long as the browser runs:
//! they are never written down. Whoever wants nobody to see what was closed
//! turns it off in the settings: a file says so while it is off.

use std::io;

use crate::tabs::{Tab, data_directory, write};

const OFF: &str = "closed-tabs-off";
/// How many are kept.
const KEPT: usize = 20;

/// The closed tabs with their place in the row, the last one last, or none
/// while they are not kept.
pub struct Closed(Option<Vec<(usize, Tab)>>);

impl Closed {
    pub fn load() -> Self {
        let off = data_directory().is_ok_and(|data| data.join(OFF).exists());
        Self((!off).then(Vec::new))
    }

    pub fn on(&self) -> bool {
        self.0.is_some()
    }

    /// Turning it off forgets those there are.
    pub fn turn(&mut self, on: bool) {
        if on != self.on() {
            self.0 = on.then(Vec::new);
        }
    }

    pub fn push(&mut self, at: usize, tab: Tab) {
        if let Some(tabs) = &mut self.0 {
            tabs.push((at, tab));
            if tabs.len() > KEPT {
                tabs.remove(0);
            }
        }
    }

    pub fn pop(&mut self) -> Option<(usize, Tab)> {
        self.0.as_mut()?.pop()
    }

    pub fn last(&self) -> Option<&Tab> {
        Some(&self.0.as_ref()?.last()?.1)
    }

    pub fn last_mut(&mut self) -> Option<&mut Tab> {
        Some(&mut self.0.as_mut()?.last_mut()?.1)
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Tab> {
        self.0.iter_mut().flatten().map(|(_, tab)| tab)
    }

    /// Takes all of them.
    pub fn take(&mut self) -> Vec<(usize, Tab)> {
        self.0.as_mut().map(std::mem::take).unwrap_or_default()
    }
}

/// Keeps for the next time whether closed tabs are kept.
pub fn write_choice(on: bool) {
    let result = if on {
        data_directory()
            .and_then(|data| std::fs::remove_file(data.join(OFF)))
            .or_else(|error| match error.kind() {
                io::ErrorKind::NotFound => Ok(()),
                _ => Err(error),
            })
    } else {
        write(OFF, "")
    };
    if let Err(error) = result {
        eprintln!("vector5: keeping whether closed tabs are kept: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_one_comes_back_first() {
        let mut closed = Closed(Some(Vec::new()));
        for at in 0..KEPT + 3 {
            closed.push(at, Tab::new(at as i64, "https://a.b/"));
        }
        assert_eq!(closed.pop().map(|(at, _)| at), Some(KEPT + 2));
        assert_eq!(closed.take().len(), KEPT - 1);
        assert!(closed.on() && closed.pop().is_none());
    }

    #[test]
    fn nothing_stays_while_it_is_off() {
        let mut closed = Closed(Some(Vec::new()));
        closed.push(0, Tab::new(1, "https://a.b/"));
        closed.turn(false);
        closed.push(0, Tab::new(2, "https://a.b/"));
        assert!(closed.last().is_none() && closed.take().is_empty());
        closed.turn(true);
        assert!(closed.last().is_none());
    }
}
