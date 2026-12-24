# Calls

Phone and contacts app for Denial phones, written with GPUI. Calls go
through Phonewave's dmail, `org.dmail.Voice1` on the system bus: Call dials,
Answer, Decline and End act on the modem's call, and the in-call keypad
sends its digits as DTMF tones. The call on screen follows dmail's `Calls`:
it connects when the other side answers, and ends when they hang up. A call
coming in while Calls runs comes on screen and raises its window, as does a
call going on when Calls starts. A caller who withheld their number shows as
Unknown caller. Mute turns the microphone off and Speaker moves the call to
the loudspeaker, through Phonewave's callaudio, `org.callaudio.CallAudio1` on
the session bus; each call starts unmuted, on the earpiece. Hold puts a call
that has connected on hold through dmail, and takes it off again; the call
shows On hold once dmail lists it held.

It is drawn to Denial's mobile materials, Islands
(denial/docs/MOBILE_APP_MATERIALS.md), as Messages is, and shares its
structure: one screen stack with the same motion, the keyboard inset, and
one Back action for Denial's Back gesture (`back`) and Escape. Content
scrolls under the bars, the gesture zone and the keyboard, never faded; no
bar moves for the keyboard, which only rises over them. A tab bar anchored
at the bottom, opaque and the window's full width, switches between three
tabs, which slide side by side:

- **Recents**: the call log in day islands (Today, Yesterday, Earlier). A
  row shows who, what happened and when, and calls back from its button.
  Tapping a row opens whom it was with; a long press lifts it with Call,
  Message, Add contact (for unknown numbers), Copy and Delete, which asks
  first.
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
recent calls, and Delete contact at the bottom for saved contacts. The top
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
contacts (`.vcf`), as well as showing and hiding 18 sample contacts and a
sample call log to try Calls with; they are hidden at first, and the choice
is kept in `$XDG_STATE_HOME/denial/calls/samples-shown`. Their numbers are
in the ranges Ofcom keeps for fiction, and the first four are the people of
Messages' sample conversations, on the same numbers. Favourites are kept on
the phone, in `$XDG_STATE_HOME/denial/calls/favourites`. The call log is
dmail's (`ListCallLog`), which logs every call that ends whether Calls runs
or not; Delete takes a call off it there.

The contacts on the SIM show with them, marked with a SIM card, through
dmail's `org.dmail.Contacts1`; they stay on the SIM and follow it. They hold a
name and one number, which Edit changes and Delete removes. A new contact is
kept on the phone or, while there is a SIM with a phone book, on the SIM: Save
to chooses. Copy to phone on a SIM contact, and Copy SIM contacts to phone in
the menu, add them to the contacts folder, leaving out those it has. A number
that both have shows the phone's contact in calls. On a phone with two SIMs
they are those of the SIM in use.

Message opens Messages on the number: `messages <number>`, from beside the
Calls binary, else from the PATH. A running Messages takes it.

`calls <number>` opens the keypad with the number on it. One Calls runs at a
time: it owns `org.denialwm.Calls` on the session bus, and a second `calls
<number>` hands the number and its activation token to it through `Open` and
exits.

Phonewave's
[calls-manager](https://github.com/denialwm/phonewave/tree/main/services/modem/calls-manager)
rings, posts the call as a notification and starts the calls app set in
Denial (`lockScreen.callsApp`, Calls by default) while the phone is locked.
Denial shows that app's window over the lock screen while its call
notification stands; Calls then dims Message and Details, and Back does
nothing.

## Dependencies

- [dmail](https://github.com/denialwm/phonewave/tree/main/services/modem/dmail)
  on the phone, for `org.dmail.Voice1` and `org.dmail.Contacts1`, and
  [callaudio](https://github.com/denialwm/phonewave/tree/main/services/audio/callaudio)
  for Mute.
- `libraries/denial-look`, `libraries/denial-look-gpui` and
  `libraries/denial-contacts`, as in Messages.
- The local `../gpui` checkout, as in Messages (see its README).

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
