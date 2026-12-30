# Phone

Calls, messages and contacts for Denial phones, in one app written with GPUI.
It was two, Calls and Messages, and keeps Calls' application id,
`org.denialwm.Calls`, which Denial and calls-manager know it by.

Everything about a person is on one page: their numbers, their conversations
and the calls with them. A conversation shows the calls with its number among
its messages and has a Call button, and its top leads to the person. Recents
and Messages stay separate lists.

`src/calls.rs` is the window: the tabs, the screens over them and the call.
`src/messages.rs` is the conversations, a part the window holds and draws.
What both are drawn with is in `src/pieces.rs`, and how screens come and go in
`src/stage.rs`.

## Calls

Calls go
through Phonewave's dmail, `org.dmail.Voice1` on the system bus: Call dials,
Answer, Decline and End act on the modem's call, and the in-call keypad
sends its digits as DTMF tones. The call on screen follows dmail's `Calls`:
it connects when the other side answers, and ends when they hang up. A call
coming in while Phone runs comes on screen and raises its window, as does a
call going on when Phone starts. A caller who withheld their number shows as
Unknown caller. Mute turns the microphone off and Speaker moves the call to
the loudspeaker, through Phonewave's callaudio, `org.callaudio.CallAudio1` on
the session bus; each call starts unmuted, on the earpiece. Hold puts a call
that has connected on hold through dmail, and takes it off again; the call
shows On hold once dmail lists it held.

With two SIMs in use (`org.dmail.Sims1`, `src/sims.rs`) the keypad shows the
SIM the next call goes out on over Call, and a tap takes the other one. The
call, Recents and the messages name their SIM, and the composer shows the one
the next message goes out on, which a tap changes for that conversation. With
one SIM none of this shows.

Times are on the 24-hour or the 12-hour clock, as Settings' 24-hour clock
says (Denial's `localization.twentyFourHourClock`) and the shell's clocks
are. They are written as they come in (`Written` in `src/data.rs`), and again
when the setting, the language or the day changes.

It is drawn to Denial's mobile materials, Islands
(denial/docs/MOBILE_APP_MATERIALS.md): one screen stack, the keyboard inset, and
one Back action for Denial's Back gesture (`back`) and Escape. Content
scrolls under the bars, the gesture zone and the keyboard, never faded; no
bar moves for the keyboard, which only rises over them. A tab bar anchored
at the bottom, opaque and the window's full width, switches between four
tabs, which slide side by side. Phone opens on the one shown last:

- **Recents**: the call log in day islands (Today, Yesterday, Earlier). A
  row shows who, what happened and when, and calls back from its button.
  Tapping a row opens whom it was with; a long press lifts it with Call,
  Message, Add contact (for unknown numbers), Copy and Delete, which asks
  first.
- **Messages**: the conversations; see below.
- **Contacts**: a favourites island, then one island per initial letter with
  the letter inside it, and an accent `+` button beside the search bar to
  create a new contact. A long press lifts a contact with Call, Message,
  Favourite, and Edit and Delete for saved contacts.
- **Keypad**: a centered 3x4 grid of circular glass keys with immediate
  touch-down visual feedback (luminous bloom, subtle press depression, and
  soft release halo) and haptic feedback through `hapticd`, aligned above a
  3-column action row: Message or Add to contacts on the left, the circular
  green Call button in the center, and Backspace on the right (a long press
  clears the number; a long press on 0 types +). Above the keys sits a
  fixed-height number display stage with the matched contact or an Add to
  contacts pill underneath, and up to three T9 suggestions above it: contacts
  whose number holds the digits or whose name they spell on the keys' letters
  (4-4-8 finds Giulia), and recent numbers no one has. A tap puts a
  suggestion's number on the keypad; its button calls it. Call on an empty
  keypad brings back the number called last. A hardware keyboard types on it
  too.

Recents and Contacts have a search bar at the top, with the round menu
button beside it (and a round accent `+` button on Contacts); the keypad has
only the button. Both leave as the list scrolls on and come back as soon as
it scrolls back. The search bar finds contacts by name or number; a typed
number no one has is an accent island that calls it, with a button to save
it as a contact.

A contact's detail has the avatar over the name island (with company when
set), Call, Message and Share in one glass group (Share copies the contact's
details), the numbers with their own Message and Call (a long press copies
one), any email addresses (with Copy), birthday and notes when present, the
conversations with them, the recent calls, and Delete contact at the bottom for saved contacts. The top
group holds Favourite and Edit (for saved contacts). Editing a contact
updates its vCard in place, allowing changes to photo, name, company,
multiple labelled phone numbers and email addresses, birthday and notes. A
number no one has gets the same detail screen with Copy in place of Share,
plus New contact and Add to existing contact.

The call screen has whom the call is with at the top, then Mute, Keypad,
Speaker, Hold, Message and Details in one glass group over End. While a call
rings here, Decline and Answer take their place. The in-call keypad sends
what it types as tones, shown under the name. Back leaves the call running:
other screens show it as a bar, over the tab bar on the tabs, with End, and a
tap on the bar goes back to it. One call at a time.

Contacts are read from and written to the contacts folder,
`~/.local/share/contacts`, through `libraries/denial-contacts`, and follow
its changes. The menu offers New contact, Import contacts and Export
contacts (`.vcf`), as well as showing and hiding the samples to try Phone
with: 18 contacts, a call log and conversations; they are hidden at first, and the choice
is kept in `$XDG_STATE_HOME/denial/calls/samples-shown`. Their numbers are
in the ranges Ofcom keeps for fiction. Favourites are kept on
the phone, in `$XDG_STATE_HOME/denial/calls/favourites`. The call log is
dmail's (`ListCallLog`), which logs every call that ends whether Phone runs
or not; Delete takes a call off it there.

The contacts on the SIM show with them, marked with a SIM card, through
dmail's `org.dmail.Contacts1`; they stay on the SIM and follow it. They hold a
name and one number, which Edit changes and Delete removes. A new contact is
kept on the phone or, while there is a SIM with a phone book, on the SIM: Save
to chooses. Copy to phone on a SIM contact, and Copy SIM contacts to phone in
the menu, add them to the contacts folder, leaving out those it has. A number
that both have shows the phone's contact in calls. On a phone with two SIMs
they are those of both SIMs in use, and a new one goes on the main SIM.

Phonewave's
[calls-manager](https://github.com/denialwm/phonewave/tree/main/services/modem/calls-manager)
rings, posts the call as a notification and starts the calls app set in
Denial (`lockScreen.callsApp`, Phone by default) while the phone is locked.
Denial shows that app's window over the lock screen while its call
notification stands. While the session is locked Phone draws the call and
nothing else, whatever it showed before; Message and Details are dimmed, and
Back does nothing. Once unlocked it is where it was.

## Messages

Messages live in Phonewave's
modem service, dmail: the app reads and sends them over `org.dmail.Messages1`
on the system bus (`src/dmail.rs`), follows its signals and the modem state in
`org.dmail.Modem1`. The phone's user must be in the `dmail` group.

Bubbles, conversations and rows are opaque islands, navigation sits in glass
groups, short labels are chips, and the composer is the one thing that rides
on the on-screen keyboard. The screens: the
conversation list (Pinned, Today, Yesterday, then months; an Unread filter),
search through dmail's `Search`, New conversation, the thread, the archive,
settings (delivery reports, the SIM for new conversations, blocked numbers) and the
folder of blocked messages. A long press lifts a message or a conversation and shows its
actions under it; deleting and blocking ask first. With a number no contact
has, Add to contacts is among them, and opens New contact with it.

Drafts, pinned conversations and those
marked unread are kept on the phone, in `$XDG_STATE_HOME/denial/messages/`
(`src/local.rs`); dmail has no pins and cannot mark a conversation unread.
A conversation is read once its thread is on screen and the phone unlocked.

The composer grows to six lines, then scrolls; Enter starts a
new line, as on phones, and Ctrl+Enter sends from a hardware keyboard. Colour
emoji come from Noto Color Emoji, named first among the font's fallbacks.

What is still missing for a daily SMS app, and what needs dmail:
[MESSAGES_PLAN.md](MESSAGES_PLAN.md).

`messages-notifier`, the crate's second binary, posts a notification for each
new SMS, one per conversation, as the default SMS app does on Android; dmail
never notifies. It uses zbus only, no GPUI. Notifications carry the contact's
name when the number has one. Tapping one opens its conversation in the
running Phone, or starts Phone on it, with Denial's activation token;
"Mark as read" marks the conversation read in dmail. A conversation read or
deleted anywhere takes its notification away. Each new message names the
message tone in its notification, which deniald plays: Denial's
`sound.messageTone`, by default Denial's own `Message`, and silence for
`none`. They keep the
messages icon and stack apart from missed calls (`desktop-entry` `org.denialwm.Messages`). `packaging/messages-notifier.service`
starts it with the graphical session.

## Starting it

`phone [NUMBER]` opens the keypad with the number on it, and `phone --message
[PEER]` the conversation with that number or sender, or the conversations.
Started as `messages`, `messages [PEER]` does the latter; the package links
that name and `calls` to `phone`. One Phone runs at a time: it owns
`org.denialwm.Calls` on the session bus (`src/instance.rs`), and a second
start hands what it was asked for and its activation token to it through
`Open` or `OpenMessages` and exits.

## Dependencies

- [dmail](https://github.com/denialwm/phonewave/tree/main/services/modem/dmail)
  on the phone, for calls, messages and the SIM's contacts, and
  [callaudio](https://github.com/denialwm/phonewave/tree/main/services/audio/callaudio)
  for Mute. The phone's user must be in the `dmail` group.
- `libraries/denial-look`: Denial's application look (palettes, floors,
  motion and layout tokens, from `~/.config/denial/settings.json`).
- `libraries/denial-look-gpui`: islands, glass groups, chips, the text field
  and the icons, as GPUI elements.
- `libraries/denial-contacts`: the contacts folder, and the number matching
  dmail uses.
- `noto-fonts-emoji` on the phone, for colour emoji.
- [denialwm/gpui](https://github.com/denialwm/gpui), branch
  `main`: standalone `zed-industries/gpui` plus
  Denial's fixes: touch flings and cancel, activating a window with another
  program's token, colour emoji through a font's fallbacks (an emoji font may
  be a fallback though it has no Latin letters; a character followed by VS16
  takes a fallback that has it), the keyboard inset of Denial's insets
  protocol version 2, and the backdrop blur under glass groups, the composer
  and Send (`Styled::backdrop_blur`, drawn by the wgpu renderer). Phone
  builds against the local sibling checkout, `../gpui`.

Denial sends touch only as `wl_touch`, so upstream GPUI cannot be used on
devices.

## Build

On the host:

```sh
cargo run --release
```

For the phones, Phonewave's `denial-apps` recipe packages every app, built
against the Arch Linux ARM sysroot; from the workspace root,
`phonewave/tools/phone-install HOST denial-apps` installs them on one. The
package puts the binary in `/usr/lib/denial-apps/`.

Both write to `target/` at the denial-apps root.
