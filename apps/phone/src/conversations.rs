//! Conversations as dmail keeps them, how their peers and times read.

use denial_look::words::{fill, tr};
use std::collections::HashMap;
use std::ops::Range;

use ::phone::dmail::{ConversationPartRow, ConversationRow, MessageRow};
use denial_look::Tween;

use crate::data::{Written, now};
use crate::detect::{self, Span};

pub struct Message {
    pub id: u64,
    pub text: String,
    pub outgoing: bool,
    /// Unix time.
    pub time: i64,
    pub written: Written,
    /// received; or sending, sent, failed, delivered, undelivered or expired.
    pub state: String,
    /// The slot of the SIM it went over, 0 where unknown.
    pub slot: u8,
    /// What in the text can be tapped.
    pub spans: Vec<Span>,
    /// Set for messages added while the app runs, so they animate in.
    pub appear: Option<Tween>,
}

/// How far a message's state has come: a later state never gives way to an
/// earlier one.
fn rank(state: &str) -> u8 {
    match state {
        "sending" => 0,
        "sent" => 1,
        _ => 2,
    }
}

impl Message {
    pub fn from_row((id, outgoing, text, time, state): MessageRow) -> Self {
        Self {
            id,
            spans: detect::spans(&text),
            text,
            outgoing,
            time,
            written: Written::new(time),
            state,
            slot: 0,
            appear: None,
        }
    }

    /// The message on the SIM `slots` has for it.
    pub fn on(mut self, slots: &HashMap<u64, u8>) -> Self {
        self.slot = slots.get(&self.id).copied().unwrap_or(0);
        self
    }

    /// Takes dmail's state for the message. States only move on, sending to
    /// sent to delivered, so a reread that raced MessageChanged never takes
    /// one back.
    pub fn settle(&mut self, state: String) {
        if rank(&state) >= rank(&self.state) {
            self.state = state;
        }
    }

    pub fn failed(&self) -> bool {
        self.outgoing && self.state == "failed"
    }

    /// Sent, but the network reported it did not arrive.
    pub fn undelivered(&self) -> bool {
        self.outgoing && matches!(self.state.as_str(), "undelivered" | "expired")
    }

    /// The label under the last bubble of a run: what happened to a message
    /// going out, else its time. Errors are marked so they read as errors.
    pub fn label(&self) -> (String, bool) {
        let time = &self.written.clock;
        match self.state.as_str() {
            "sending" if self.outgoing => (tr("Sending…").into(), false),
            "failed" if self.outgoing => (tr("Not sent. Tap to try again").into(), true),
            "delivered" if self.outgoing => (fill("{time} · Delivered", &[("time", time)]), false),
            _ if self.undelivered() => (tr("Not delivered").into(), true),
            _ => (time.to_string(), false),
        }
    }

    /// The full time and state, shown while the message is held.
    pub fn details(&self) -> String {
        let state = match self.state.as_str() {
            _ if !self.outgoing => tr("Received"),
            "sending" => tr("Sending"),
            "failed" => tr("Not sent"),
            "delivered" => tr("Delivered"),
            "undelivered" => tr("Not delivered"),
            "expired" => tr("Expired"),
            _ => tr("Sent"),
        };
        format!("{} · {state}", self.written.full)
    }
}

/// A picture or other file that came with a message (MMS).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    /// Its place among its message's attachments, as dmail counts them.
    pub index: u32,
    /// Its content type, such as image/jpeg.
    pub kind: String,
    pub name: String,
    pub size: u64,
}

impl Attachment {
    pub fn picture(&self) -> bool {
        self.kind.starts_with("image/")
    }
}

/// dmail's attachment rows, by message.
pub fn attachments(rows: Vec<ConversationPartRow>) -> HashMap<u64, Vec<Attachment>> {
    let mut by_message: HashMap<u64, Vec<Attachment>> = HashMap::new();
    for (id, index, kind, name, size) in rows {
        by_message.entry(id).or_default().push(Attachment {
            index,
            kind,
            name,
            size,
        });
    }
    by_message
}

pub struct Conversation {
    /// The number or sender name dmail files the conversation under.
    pub peer: String,
    pub last_text: String,
    pub last_time: i64,
    /// `last_time`, as the lists show it.
    pub last_written: Written,
    pub last_outgoing: bool,
    /// Unread messages, as dmail counts them.
    pub unread: u32,
    pub archived: bool,
    /// Fades the count that was unread after the conversation is opened.
    pub read_fade: Option<(Tween, u32)>,
    /// Oldest first; read from dmail a page at a time, newest page first.
    pub messages: Vec<Message>,
    /// `messages` reaches back to the first message.
    pub complete: bool,
    /// An older page is being read.
    pub loading: bool,
    /// dmail has no message with this peer: a conversation being written, or
    /// one left with only a draft.
    pub local: bool,
    /// One of the made-up conversations of `samples`, which dmail never sees.
    pub sample: bool,
    /// The attachments of its messages, by message id.
    pub attachments: HashMap<u64, Vec<Attachment>>,
    /// The slot dmail sends to this peer on, 0 until dmail says.
    pub send_slot: u8,
    /// The slot chosen for the next message, until it is sent.
    pub picked_slot: Option<u8>,
}

impl Conversation {
    pub fn from_row(
        (peer, last_text, last_time, last_outgoing, unread): ConversationRow,
        archived: bool,
    ) -> Self {
        Self {
            peer,
            last_text,
            last_time,
            last_written: Written::new(last_time),
            last_outgoing,
            unread,
            archived,
            read_fade: None,
            messages: Vec::new(),
            complete: false,
            loading: false,
            local: false,
            sample: false,
            attachments: HashMap::new(),
            send_slot: 0,
            picked_slot: None,
        }
    }

    pub fn new(peer: String) -> Self {
        Self {
            local: true,
            ..Self::from_row((peer, String::new(), now(), true, 0), false)
        }
    }
}

/// Whether dmail can send to `peer`: a number as dmail takes it. Sender
/// names such as a carrier's take no replies.
pub fn replyable(peer: &str) -> bool {
    denial_contacts::dialable(peer).is_some_and(|number| number == peer)
}

/// Where each word of `query` starts a word of `text`, case ignored, as
/// dmail's search matches: the parts to mark in a hit.
pub fn matches(text: &str, query: &str) -> Vec<Range<usize>> {
    let words: Vec<Vec<char>> = query
        .split_whitespace()
        .map(|word| word.chars().flat_map(char::to_lowercase).collect())
        .collect();
    let mut found = Vec::new();
    let mut previous = None;
    for (start, c) in text.char_indices() {
        let starts_word = c.is_alphanumeric() && !previous.is_some_and(char::is_alphanumeric);
        previous = Some(c);
        if !starts_word {
            continue;
        }
        let rest = &text[start..];
        let longest = words
            .iter()
            .filter_map(|word| prefix_length(rest, word))
            .max();
        if let Some(length) = longest {
            found.push(start..start + length);
        }
    }
    found
}

/// The bytes of `text` that `word`, lower case, starts it with, if it does.
fn prefix_length(text: &str, word: &[char]) -> Option<usize> {
    let mut wanted = word.iter();
    let mut length = 0;
    for c in text.chars() {
        let mut lower = c.to_lowercase();
        let all = lower.all(|l| wanted.next() == Some(&l));
        if !all {
            return None;
        }
        length += c.len_utf8();
        if wanted.as_slice().is_empty() {
            return Some(length);
        }
    }
    None
}

/// A file's size as people read it: 840 B, 20 KB, 1.2 MB.
pub fn size(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{} KB", bytes / 1_000),
        _ => format!("{:.1} MB", bytes as f64 / 1_000_000.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_words_the_query_starts() {
        let text = "I'm bringing the Tiramisù, tirami-sù";
        let marked: Vec<&str> = matches(text, "tirami BRING")
            .into_iter()
            .map(|range| &text[range])
            .collect();
        assert_eq!(marked, ["bring", "Tirami", "tirami"]);
        assert!(matches("untiramisù", "tirami").is_empty());
        assert!(matches("anything", "").is_empty());
    }

    #[test]
    fn states_only_move_on() {
        let mut message = Message::from_row((1, true, "hi".into(), 0, "sending".into()));
        message.settle("delivered".into());
        message.settle("sent".into());
        assert_eq!(message.state, "delivered");
        message.settle("undelivered".into());
        assert!(message.undelivered());
        assert_eq!(message.label(), ("Not delivered".into(), true));
    }
}
