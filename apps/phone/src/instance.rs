//! Phone's own name on the session bus, `org.denialwm.Calls`: the name Calls
//! had before Messages came into it, which Denial and calls-manager know it
//! by. The running Phone owns it; a second start, or the notifier, asks it to
//! show a number or a conversation instead of opening another window.

use std::path::Path;

use async_channel::Sender;
use zbus::proxy;

pub const NAME: &str = "org.denialwm.Calls";
pub const PATH: &str = "/org/denialwm/Calls";

/// What Phone is asked to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// The window as it is.
    Nothing,
    /// This number on the keypad.
    Keypad(String),
    /// The conversations.
    Messages,
    /// The conversation with this peer.
    Conversation(String),
    /// The contacts in this vCard file.
    Cards(String),
}

impl Asked {
    /// What a start with these arguments, its own name first, asks for:
    /// `phone [NUMBER]`, `phone FILE.vcf` or `phone --message [PEER]`. As
    /// `messages`, the name of the app Phone took in, it is `messages [PEER]`.
    pub fn from_args(mut args: impl Iterator<Item = String>) -> Self {
        let program = args.next().unwrap_or_default();
        let name = program.rsplit('/').next();
        let mut first = args.next().filter(|arg| !arg.is_empty());
        let mut messages = name == Some("messages");
        if first.as_deref() == Some("--message") {
            messages = true;
            first = args.next().filter(|arg| !arg.is_empty());
        }
        match (messages, first) {
            (false, None) => Asked::Nothing,
            (false, Some(file)) if is_cards(&file) => Asked::Cards(absolute(file)),
            (false, Some(number)) => Asked::Keypad(number),
            (true, None) => Asked::Messages,
            (true, Some(peer)) => Asked::Conversation(peer),
        }
    }
}

/// Whether this is a vCard file's name, which no number looks like.
fn is_cards(argument: &str) -> bool {
    let extension = Path::new(argument).extension();
    extension.is_some_and(|extension| {
        extension.eq_ignore_ascii_case("vcf") || extension.eq_ignore_ascii_case("vcard")
    })
}

/// `file` for a Phone that runs in another folder.
fn absolute(file: String) -> String {
    std::path::absolute(&file)
        .ok()
        .and_then(|path| path.into_os_string().into_string().ok())
        .unwrap_or(file)
}

/// What the running Phone is asked, with the activation token to raise its
/// window with.
pub type Open = (Asked, String);

/// `org.denialwm.Calls1` on Phone's bus name.
pub struct Opener(pub Sender<Open>);

#[zbus::interface(name = "org.denialwm.Calls1")]
impl Opener {
    async fn open(&self, number: String, activation_token: String) {
        let asked = match number.as_str() {
            "" => Asked::Nothing,
            _ => Asked::Keypad(number),
        };
        // Closed only once the app is quitting.
        let _ = self.0.send((asked, activation_token)).await;
    }

    async fn open_messages(&self, peer: String, activation_token: String) {
        let asked = match peer.as_str() {
            "" => Asked::Messages,
            _ => Asked::Conversation(peer),
        };
        let _ = self.0.send((asked, activation_token)).await;
    }

    async fn open_cards(&self, file: String, activation_token: String) {
        let _ = self.0.send((Asked::Cards(file), activation_token)).await;
    }
}

#[proxy(
    interface = "org.denialwm.Calls1",
    default_service = "org.denialwm.Calls",
    default_path = "/org/denialwm/Calls"
)]
pub trait Instance {
    /// Shows `number` on the keypad, or the window as it is when `number` is
    /// empty, and raises the window with `activation_token` (an
    /// xdg-activation token; empty when there is none).
    fn open(&self, number: &str, activation_token: &str) -> zbus::Result<()>;

    /// Shows the conversation with `peer`, or the conversations when `peer`
    /// is empty, and raises the window likewise.
    fn open_messages(&self, peer: &str, activation_token: &str) -> zbus::Result<()>;

    /// Shows the contacts in the vCard `file`, and raises the window likewise.
    fn open_cards(&self, file: &str, activation_token: &str) -> zbus::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(args: &[&str]) -> Asked {
        Asked::from_args(args.iter().map(|&arg| arg.to_owned()))
    }

    /// The names and arguments of the two apps Phone was still work.
    #[test]
    fn starts_ask_what_they_did() {
        let number = || "+447700900123".to_owned();
        assert_eq!(asked(&["/usr/lib/denial-apps/phone"]), Asked::Nothing);
        assert_eq!(asked(&["calls", "+447700900123"]), Asked::Keypad(number()));
        assert_eq!(asked(&["phone", ""]), Asked::Nothing);
        assert_eq!(asked(&["phone", "--message"]), Asked::Messages);
        assert_eq!(asked(&["/usr/lib/denial-apps/messages"]), Asked::Messages);
        let conversation = Asked::Conversation(number());
        assert_eq!(asked(&["messages", "+447700900123"]), conversation);
        assert_eq!(
            asked(&["phone", "--message", "+447700900123"]),
            conversation
        );
        let cards = Asked::Cards("/run/user/1000/droidloom/contact.vcf".to_owned());
        assert_eq!(asked(&["phone", "/run/user/1000/droidloom/contact.vcf"]), cards);
    }
}
