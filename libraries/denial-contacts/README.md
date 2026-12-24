# denial-contacts

The phone's contacts, stored as a folder of vCard files:
`$XDG_DATA_HOME/contacts`, else `~/.local/share/contacts`. Messages reads
them to name its conversations, Calls reads and writes them, and vdirsyncer
can sync the folder with a CardDAV server.

- `Contacts::load` reads every `.vcf` file in the folder, vCard 3.0 and 4.0:
  FN (else N), each TEL with its type, EMAIL with its type, ORG, BDAY, NOTE,
  and PHOTO inline in base64 or from a `file:` URI. Several cards per file are
  fine. Subfolders one level down are read too, as vdirsyncer keeps one
  collection per subfolder; a contact in two collections, by UID, is taken
  once.
- `Contacts::save` creates a new `<uid>.vcf` file or updates an existing card
  in place atomically, preserving its vCard version, any other cards in the
  same file, untouched `N` / `PHOTO`, and unmanaged properties (`ADR`, `URL`,
  `X-*`, etc.). `Contacts::delete` removes one card from its file (deleting
  the file only when it was the last card in it).
- `Contacts::import_file` imports cards from a `.vcf` file into the folder,
  skipping duplicate UIDs; `Contacts::export_file` writes all cards in the
  folder to one `.vcf` file.
- `Contacts::find` gives the contact a number reaches. `same_number` is the
  rule, the one dmail files conversations by: the last 9 digits match, or the
  whole numbers when either has fewer than 7. `dialable` turns a written
  number into the form dmail takes.
- `Contacts::extend` adds cards that are in no file, such as an app's
  samples, in name order with the rest.
- `sim::Sim` reads, adds, changes and deletes the contacts on the phone's SIM,
  through dmail (`org.dmail.Contacts1`), and tells when they change. They hold
  a name and one number, and stay on the SIM: `Contacts::extend` adds them to
  the folder's for showing, `sim::copy_to` copies them into the folder. A
  number that both have is the folder's contact.
- `Watch` follows the folder and its collections with inotify, their creation
  and removal too, and wakes once per burst of changes, so a sync rereads the
  folder once.

No external dependency parses or writes vCards: the vCard 3.0 / 4.0 parser
and writer live in `src/vcard.rs`. `async-io` drives the inotify descriptor,
so `Watch` works under GPUI's executors and under `futures_lite::future::block_on`.
