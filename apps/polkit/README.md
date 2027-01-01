# Polkit agent

Denial's Polkit authentication agent and its dialogs, one GPUI program, on
the desktop and the phones. Denial builds it with Settings and installs it
with the `denial` package as `/usr/lib/denial-apps/polkit`, with the command
`denial-polkit-agent` linked to it; see Denial's `settings/README.md`.

| Started as | What it is |
|---|---|
| `denial-polkit-agent` | The agent: registers with polkitd for the login session and opens the dialog only while a request is in progress |
| `denial-polkit-agent --prompt` | The authentication dialog: the password or PIN prompt. The agent starts it |
| `denial-polkit-agent --access` | denial-portal's Access request: whether an app may have the camera, the microphone, the location or all keyboard shortcuts. The portal starts it |
| `denial-polkit-agent --app-chooser` | denial-portal's app chooser: which app opens a link or file, once or always. The portal starts it |
| `denial-polkit-agent --file-chooser` | denial-portal's file chooser: the files or the folder an app opens, the file it saves, or the folder it saves several files into. The portal starts it |
| `denial-polkit-agent --screen-share` | The screen-share picker: which screen or window an app records, or which ones when it takes several, and whether it may record them again without asking. denial-portal starts it |

The agent starts the dialog as `/proc/self/exe`: when a package update
replaces the file, the dialog still is the agent's own program, and the two
always speak the same protocol.

## The dialogs

Each dialog is named `dev.denial.Polkit`, `dev.denial.Access`,
`dev.denial.AppChooser`, `dev.denial.FileChooser` or
`dev.denial.ScreenShare` and takes the keyboard only once clicked or tapped: typing meant for another window
never lands in it. Escape, Back and Enter work once it has the keyboard. Its
window opens once the request is in (at most 0.9 s after it starts), so it
never shows empty, and takes the card's height.

- **Desktop.** A 520 lp wide app window (the file chooser's is 840), as
  Settings is: the window backing
  at the user's window opacity, which Denial frosts, the reply field and the
  buttons glass groups on it. Denial knows the dialogs by their program
  (`own_dialogs` in its compositor) and opens their windows pinned above
  every window, centered and without the keyboard. They move as every
  window does.
- **Phone** (`DENIAL_SHELL_PROFILE=mobile`). A layer-shell overlay the
  screen's whole width, a sheet as Settings' dialogs are. The shell sets it
  on the screen's bottom edge, or on the keyboard while it is up, dims the
  rest and draws the phone's window glass under all of it, its top corners
  rounded with its panel radius, which the card takes too. What the card
  shows stays clear of the gesture zone; its buttons share the row.

The look comes from Denial's settings and the wallpaper accent through
`denial-look`, read once when the dialog opens. Escape and the Back gesture
cancel, as Cancel does.

The authentication card shows the account that will authorize (Denial's
own profile name and picture when it is the user themselves, else the GECOS
name and the AccountsService or `~/.face` picture, else a monogram), what is
asked, the command `pkexec` will run when Polkit's caller says, and the reply
field. A password field shows dots and never copies its text out; Caps Lock
shows beside it. Several accounts that may authorize are offered as a list
first. Polkit's and PAM's messages show under the field, a time limit or a
lockout as a badge beside the buttons. Confirm says "Preparing…" or
"Verifying…" while it waits.

The Access card shows the app's icon and name from its desktop entry, the
caller's title, subtitle, body and choices (a switch for a yes-or-no
choice, buttons for the others), and the answers. When the caller offers to
remember the answer, the answers are Always allow, Allow once (the colored
one), Never allow and Decline once. Enter never grants.

The file chooser card shows the caller's title and the app's name, Home and
the user folders (`user-dirs.dirs`) as places, the mounted drives with the
room on them, the folder it is in with a button to its parent, and the
folder's list, folders first. On the desktop the places and drives are a
sidebar, on a phone a row of chips; a drive that comes or goes shows at once.
The list is virtual and read off the main thread; hidden files show with
Ctrl+H, the parent with Backspace or Alt+Up. A folder opens with a click; a
file is picked with one and taken with two.

A click on the folder's path, or Ctrl+L, makes it a field: Enter goes to the
path in it (absolute, from `~`, a `file://` address, or from the folder
shown), into a folder, or to a file's folder with the file picked. Ctrl+V
outside a text field goes to the path on the clipboard, or to the files
copied there. A path where nothing is stays in the field, marked Not found,
and Escape leaves the field. When saving, a path in the name field goes there
too, and may end in a new name.

Opening files lists only those the app's filter fits (its globs,
case-sensitive, or its MIME types by the shared MIME database's names);
several filters bring a row to pick one. Saving a file adds the name field
and asks once before replacing a file the folder has; choosing a folder or
saving several files lists folders only and takes the folder shown, and a
name the folder already has is saved as `name (1).ext`. The app's choices
show as Access's do. The dialog never writes a file: it answers with paths,
and the app writes.

The screen-share picker card lists the screens, by maker and model with the
connector beside it, then the windows by title. Nothing is picked at first:
a click or the arrow keys pick, Share, Enter or a second click shares it, and
Cancel, Escape or closing the window declines. More than six sources bring a search field.

## Authentication and lifecycle

- Only the unique system-bus owner of the Polkit authority can begin or
  cancel requests; the owner is pinned for each registration.
- Registration uses the current Unix session. A user-manager service is
  outside session cgroups, so it finds the compositor's session through the
  Wayland socket's peer credentials. Another agent already registered for
  the session keeps it: this one logs a warning and exits successfully.
- `PolkitAgentSession` owns the conversation and runs Polkit's privileged
  helper. This program implements no PAM and never reports success itself;
  nothing the dialog sends can grant anything.
- Requests are serialized, with up to eight queued, three failed attempts
  each and five minutes for an open dialog. A dialog's late replies are
  ignored. A cancellation that arrives before its request still stops it.
- Locking or deactivating the session cancels active and queued requests. A
  closed dialog or an expired deadline cancels the request.
- When polkitd goes away the requests are cancelled before registering
  again; registration is retried a few times, then the systemd unit restarts
  the agent.
- Replies travel through a private socket, never argv, the environment,
  files or logs. The buffers this program writes them through are cleared
  after use; the text field's own copies are not guaranteed to be.

## Turning it off

- `deniald --no-polkit-agent` publishes `DENIAL_POLKIT_AGENT=0` to the
  session; the agent then exits at once.
- `DENIAL_POLKIT_AGENT=0` in `/etc/denial/session.conf` makes
  `denial-session` pass that flag; the agent honours the variable directly.
- On NixOS, `programs.denial.polkitAgent.enable = false`.

## Dialog sockets, schema 1

The starter makes a socket in a random folder of mode 0700 under
`$XDG_RUNTIME_DIR`, the socket mode 0600, and starts the dialog with the
socket's path and a random token in the environment. Every message is UTF-8
JSON on one line, at most 16 KiB. The dialog connects and says the token
within 30 seconds. When the starter closes the socket the dialog exits.

Authentication (`DENIAL_POLKIT_SOCKET`, `DENIAL_POLKIT_TOKEN`); the cookie
never reaches the dialog:

| Direction | Type | Fields |
| --- | --- | --- |
| dialog → agent | `hello` | `token` |
| agent → dialog | `request` | `schema`, `action`, `message`, `icon`, `command`, `runAs`, `identities: [{uid, name}]` |
| dialog → agent | `select` | `uid` from the identities; once, before authentication |
| agent → dialog | `prompt` | `prompt` (increasing id), `text`, `echo` |
| dialog → agent | `response` | the matching `prompt`, `text` |
| agent → dialog | `info` / `error` | `text` |
| agent → dialog | `failed` | `text`: the attempts are used up; the agent closes the dialog shortly |
| dialog → agent | `cancel` | none |

Access (`DENIAL_ACCESS_SOCKET`, `DENIAL_ACCESS_TOKEN`), served by
denial-portal's `compositor/denial-portal/src/access.rs`:

| Direction | Type | Fields |
| --- | --- | --- |
| dialog → portal | `hello` | `token` |
| portal → dialog | `request` | `schema`, `appId`, `title`, `subtitle`, `body`, `grantLabel`, `denyLabel`, `choices: [{id, label, options: [{id, label}], initial}]` |
| dialog → portal | `answer` | `grant`, `choices: {id: value}` |
| dialog → portal | `cancel` | none |

A choice without options is a boolean, `"true"` or `"false"`.

The screen-share picker has no socket. As xdg-desktop-portal-wlr's `dmenu`
chooser it reads one source per line from stdin until it closes,
`Monitor: NAME DESCRIPTION` or `Window: TITLE (IDENTIFIER)`, and writes the
picked line to stdout as it came. Ending without a line declines. The portal
waits for it, and its settings are in Denial's
`packaging/arch/xdg-desktop-portal-wlr-Denial`.

The process boundary isolates faults; it is no sandbox against other
programs of the same user.

## Building

It is a member of Settings' Cargo workspace (`apps/settings/Cargo.toml`),
with its lock and profile: Denial builds both in one Cargo run. From
`apps/settings`, `cargo build --release -p polkit`. It links Polkit's
`polkit-agent-1` and `polkit-gobject-1` and GLib's `gobject-2.0`.
