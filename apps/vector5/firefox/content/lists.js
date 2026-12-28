/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * What Firefox keeps, as lists Denial's browser shows: the downloads, the
 * bookmarks, the history. It sends the whole list again whenever it changes.
 *
 * In:  {cmd: "list", list, text} (shows a list, with `text` in its rows, and
 *      follows it; null: none is shown), {cmd: "brief", list, most} (the same
 *      for the first rows of a list, under its button; null: no longer),
 *      {cmd: "row", id, action, brief} ("open": a tap on it, "end": a tap on
 *      what is at its end; `brief`: on one of those),
 *      {cmd: "star", tab} (makes its page a bookmark, or none any more),
 *      {cmd: "noticed", id} (a notice's button), {cmd: "alert", id} (nobody
 *      looks at the browser: the notice is for the system to show)
 * Out: {event: "list", list, text, rows: [{id, title, detail, icon, end,
 *      progress, heading, png}]}, {event: "brief", list, rows},
 *      {event: "show", list}, {event: "open", url, how} ("here", "new",
 *      "private"), {event: "copy", text},
 *      {event: "launch", what} (a file or an address for another app),
 *      {event: "starred", tab, on}, {event: "notice", id, text, button}
 */

/* import-globals-from asks.js */
/* import-globals-from tools.js */
/* import-globals-from window.js */

"use strict";

ChromeUtils.defineESModuleGetters(this, {
  DownloadHistory: "resource://gre/modules/DownloadHistory.sys.mjs",
  Downloads: "resource://gre/modules/Downloads.sys.mjs",
  DownloadUtils: "resource://gre/modules/DownloadUtils.sys.mjs",
  PlacesUtils: "resource://gre/modules/PlacesUtils.sys.mjs",
});

/** How many rows of the history or the downloads are shown. */
const MOST = 300;
/** How often a list that changes is sent. */
const LIST_EVERY = 300;

/** An address as a row says it. */
function shortAddress(url) {
  return url.replace(/^https?:\/\/(www\.)?/, "").replace(/\/$/, "");
}

function hostOf(url) {
  return URL.parse(url)?.host || shortAddress(url);
}

/**
 * Lets the person choose what to do: `choices` are [label, icon, what it
 * does, what is said at its end, danger], or "-" for a section divider.
 */
async function offer(browser, question, choices) {
  const answer = await ask(browser, {
    ...question,
    options: choices.map((choice, value) =>
      choice == "-"
        ? { separator: true, value: -1 }
        : {
            label: choice[0],
            icon: choice[1],
            detail: choice[3],
            danger: !!choice[4],
            value,
          }
    ),
  }).answer;
  const chosen = choices[answer?.option];
  if (Array.isArray(chosen)) {
    await chosen[2]?.();
  }
}

const copy = text => control.send({ event: "copy", text });
const launch = what => control.send({ event: "launch", what });
const reveal = path => control.send({ event: "reveal", path });
const openPage = (url, how) => control.send({ event: "open", url, how });

function share(browser, url, title = "") {
  const both = encodeURIComponent(title ? `${title}\n${url}` : url);
  return offer(browser, { title: title || hostOf(url), text: shortAddress(url) }, [
    ["Copy link", "copy", () => copy(url)],
    opensOutside("sms") && [
      "Send as a message",
      "message",
      () => launch(`sms:?body=${both}`),
    ],
    opensOutside("mailto") && [
      "Send by email",
      "send",
      () =>
        launch(
          `mailto:?subject=${encodeURIComponent(title)}&body=${encodeURIComponent(url)}`
        ),
    ],
  ].filter(choice => choice));
}

/** What the rows of an address offer. */
const addressChoices = (url, title) => [
  ["Open in new tab", "plus", () => openPage(url, "new")],
  ["Open in private tab", "private", () => openPage(url, "private")],
  ["Copy link", "copy", () => copy(url)],
  ["Share", "share", () => share(null, url, title)],
];

// The downloads.

const downloads = {
  list: null,
  numbers: new Map(),
  /** Those that end while the browser is open are told of. */
  watched: new WeakSet(),

  async start() {
    if (this.list) {
      return;
    }
    this.list = await DownloadHistory.getList({
      type: Downloads.ALL,
      maxHistoryResults: MOST,
    });
    let ready = false;
    const view = {
      onDownloadAdded: download => {
        // A failed one of the last time is stopped already.
        // One of our windows tells of it.
        if (
          ready &&
          !download.stopped &&
          DenialHooks.current() == window
        ) {
          this.watched.add(download);
          notice(`Downloading ${this.nameOf(download)}`, "Show", () =>
            control.send({ event: "show", list: "downloads" })
          );
        }
        listChanged("downloads");
      },
      onDownloadChanged: download => {
        if (this.watched.has(download) && download.stopped) {
          this.watched.delete(download);
          this.ended(download);
        }
        listChanged("downloads");
      },
      onDownloadRemoved: () => listChanged("downloads"),
    };
    await this.list.addView(view);
    window.addEventListener("unload", () => this.list.removeView(view));
    ready = true;
  },

  ended(download) {
    DownloadHistory.updateMetaData(download).catch(console.error);
    const name = this.nameOf(download);
    if (download.succeeded) {
      notice(`${name} is downloaded`, "Open", () => this.open(download));
    } else if (!download.canceled) {
      this.watched.add(download);
      notice(`${name} did not download`, "Try again", () => download.start());
    }
  },

  open(download) {
    launch(download.target.path);
  },

  nameOf(download) {
    return download.target.path
      ? PathUtils.filename(download.target.path)
      : shortAddress(download.source.url);
  },

  rowOf(download) {
    const { source, target, currentBytes, totalBytes, hasProgress } = download;
    const size = bytes => DownloadUtils.convertByteUnits(bytes).join(" ");
    const from = hostOf(source.originalUrl ?? source.url);
    const row = { title: this.nameOf(download), icon: "file", end: "more" };
    if (!download.stopped) {
      row.detail = DownloadUtils.getTransferTotal(
        currentBytes,
        hasProgress ? totalBytes : -1
      );
      row.progress = hasProgress ? download.progress / 100 : 0;
      row.end = "close";
    } else if (download.succeeded) {
      row.detail = target.exists
        ? [size(target.size), from].join(" · ")
        : "Deleted";
    } else {
      row.detail = download.canceled ? "Canceled" : "Failed";
    }
    return row;
  },

  async rows(text, refresh = false) {
    await this.start();
    const all = await this.list.getAll();
    if (refresh) {
      // Whether the file of an earlier one is still there.
      await Promise.all(
        all.map(one => one.stopped && one.succeeded && one.refresh().catch(() => {}))
      );
    }
    return all
      .toReversed()
      .map(download => ({ ...this.rowOf(download), download }))
      .filter(row => !text || row.title.toLowerCase().includes(text));
  },

  async tap({ download }, action) {
    if (!download.stopped) {
      if (action == "end") {
        await download.cancel();
        await download.removePartialData();
      }
      return;
    }
    if (action == "open" && download.succeeded && download.target.exists) {
      this.open(download);
      return;
    }
    const remove = async () => {
      await this.list.remove(download);
      await download.finalize?.(true);
    };
    const there = download.succeeded && download.target.exists;
    const header = settings.has("phone") ? { title: this.nameOf(download) } : {};
    await offer(null, header, [
      ...(there
        ? [
            ["Open", "file", () => this.open(download)],
            [
              "Show in File Manager",
              "folder",
              () => reveal(download.target.path),
            ],
          ]
        : [
            [
              "Download again",
              "retry",
              () => {
                this.watched.add(download);
                return (
                  download.start?.() ??
                  Downloads.createDownload({
                    source: { url: download.source.url },
                    target: download.target.path,
                  }).then(async again => {
                    await remove();
                    await (await Downloads.getList(Downloads.PUBLIC)).add(again);
                    await again.start();
                  })
                );
              },
            ],
          ]),
      "-",
      ["Copy link", "copy", () => copy(download.source.url)],
      ["Remove from the list", "close", remove],
      ...(there
        ? [
            "-",
            [
              "Delete the file",
              "delete",
              async () => {
                await IOUtils.remove(download.target.path);
                await remove();
              },
              undefined,
              true,
            ],
          ]
        : []),
    ]);
  },
};

// The bookmarks: those in the folder Firefox for Android has its own in. What
// Firefox puts in the others at its first start is not the person's.

const bookmarks = {
  async rows(text) {
    const db = await PlacesUtils.promiseDBConnection();
    const found = text
      ? await db.executeCached(
          `SELECT b.guid, IFNULL(b.title, ""), h.url
           FROM moz_bookmarks b JOIN moz_places h ON b.fk = h.id
           WHERE b.parent = (SELECT id FROM moz_bookmarks WHERE guid = :folder)
             AND (instr(lower(b.title), :text) OR instr(lower(h.url), :text))
           ORDER BY b.dateAdded DESC`,
          { folder: PlacesUtils.bookmarks.mobileGuid, text }
        )
      : await db.executeCached(
          `SELECT b.guid, IFNULL(b.title, ""), h.url
           FROM moz_bookmarks b JOIN moz_places h ON b.fk = h.id
           WHERE b.parent = (SELECT id FROM moz_bookmarks WHERE guid = :folder)
           ORDER BY b.dateAdded DESC`,
          { folder: PlacesUtils.bookmarks.mobileGuid }
        );
    return found.map(row => {
      const [guid, title, url] = [0, 1, 2].map(at => row.getResultByIndex(at));
      return {
        title: title || shortAddress(url),
        detail: shortAddress(url),
        icon: "star",
        end: "more",
        guid,
        url,
      };
    });
  },

  /** All of them, the newest first. */
  async all() {
    const db = await PlacesUtils.promiseDBConnection();
    const found = await db.executeCached(
      `SELECT IFNULL(b.title, ""), h.url, h.visit_count
       FROM moz_bookmarks b JOIN moz_places h ON b.fk = h.id
       WHERE b.parent = (SELECT id FROM moz_bookmarks WHERE guid = :folder)
       ORDER BY b.dateAdded DESC`,
      { folder: PlacesUtils.bookmarks.mobileGuid }
    );
    return found.map(row => {
      const [title, url, visits] = [0, 1, 2].map(at => row.getResultByIndex(at));
      return { title, url, visits };
    });
  },

  async tap({ guid, url, title }, action) {
    if (action == "open") {
      openPage(url, "here");
      return;
    }
    const header = settings.has("phone")
      ? { title, text: shortAddress(url) }
      : {};
    await offer(null, header, [
      ...addressChoices(url, title),
      "-",
      ["Rename", "rename", () => this.rename(guid, title)],
      ["Delete", "delete", () => this.remove(guid), undefined, true],
    ]);
  },

  async rename(guid, title) {
    const answer = await ask(null, {
      title: "Rename",
      fields: [{ label: "Name", value: title }],
      buttons: [null, null],
    }).answer;
    if (answer?.button === 0 && answer.fields[0]) {
      await PlacesUtils.bookmarks.update({ guid, title: answer.fields[0] });
      listChanged("bookmarks");
    }
  },

  async remove(guid) {
    await PlacesUtils.bookmarks.remove(guid);
    listChanged("bookmarks");
    for (const tab of tabs.keys()) {
      await this.say(tab);
    }
  },

  async of(browser) {
    const found = [];
    await PlacesUtils.bookmarks.fetch({ url: browser.currentURI.spec }, one => {
      if (one.parentGuid == PlacesUtils.bookmarks.mobileGuid) {
        found.push(one);
      }
    });
    return found;
  },

  /** Whether a tab's page is a bookmark. */
  async say(tab) {
    const browser = tabs.get(tab);
    if (/^https?$/.test(browser?.currentURI.scheme)) {
      const on = !!(await this.of(browser)).length;
      control.send({ event: "starred", tab, on });
    }
  },

  async toggle(tab) {
    const browser = tabs.get(tab);
    if (!browser) {
      return;
    }
    const there = await this.of(browser);
    for (const { guid } of there) {
      await PlacesUtils.bookmarks.remove(guid);
    }
    if (!there.length) {
      await PlacesUtils.bookmarks.insert({
        parentGuid: PlacesUtils.bookmarks.mobileGuid,
        url: browser.currentURI.spec,
        title: browser.contentTitle,
      });
    }
    await this.say(tab);
    notice(there.length ? "Bookmark deleted" : "Bookmark added");
  },
};

// The history.

let historyDayFormat = null;
let historyTimeFormat = null;

const visited = {
  async rows(text) {
    const db = await PlacesUtils.promiseDBConnection();
    const found = text
      ? await db.executeCached(
          `SELECT url, IFNULL(title, ""), last_visit_date / 1000 FROM moz_places
           WHERE last_visit_date NOT NULL AND hidden = 0
             AND (instr(lower(title), :text) OR instr(lower(url), :text))
           ORDER BY last_visit_date DESC LIMIT :most`,
          { text, most: MOST }
        )
      : await db.executeCached(
          `SELECT url, IFNULL(title, ""), last_visit_date / 1000 FROM moz_places
           WHERE last_visit_date NOT NULL AND hidden = 0
           ORDER BY last_visit_date DESC LIMIT :most`,
          { most: MOST }
        );
    historyDayFormat ??= new Intl.DateTimeFormat(undefined, {
      weekday: "long",
      day: "numeric",
      month: "long",
    });
    historyTimeFormat ??= new Intl.DateTimeFormat(undefined, {
      timeStyle: "short",
    });
    const day = historyDayFormat;
    const time = historyTimeFormat;
    const today = day.format(Date.now());
    const rows = [];
    let last = null;
    for (const row of found) {
      const [url, title, at] = [0, 1, 2].map(ix => row.getResultByIndex(ix));
      const on = day.format(at);
      if (on != last) {
        last = on;
        rows.push({ title: on == today ? "Today" : on, heading: true });
      }
      rows.push({
        title: title || shortAddress(url),
        detail: `${time.format(at)} · ${shortAddress(url)}`,
        icon: "recent",
        end: "close",
        url,
      });
    }
    return rows;
  },

  async tap({ url }, action) {
    if (action == "open") {
      openPage(url, "here");
    } else {
      await PlacesUtils.history.remove(url);
      listChanged("history");
    }
  },
};

const LISTS = { downloads, bookmarks, history: visited };

/**
 * What shows, by where: the list on "screen", and the "brief" one over it. Each has its list's name, what is looked for in it, how many rows it has
 * at most, and those.
 */
const listed = new Map();

async function showList(where, next) {
  const opened = next && listed.get(where)?.list != next.list;
  if (next) {
    listed.set(where, { ...next, rows: new Map() });
  } else {
    listed.delete(where);
  }
  await sendList(where, !!opened);
}

async function sendList(where, refresh = false) {
  const showing = listed.get(where);
  if (!showing) {
    return;
  }
  const { list, text = "", most } = showing;
  const brief = where == "brief";
  const all = await LISTS[list].rows(text.trim().toLowerCase(), refresh, brief);
  if (showing != listed.get(where)) {
    return;
  }
  const rows = all.slice(0, most);
  showing.rows = new Map(rows.map((row, id) => [id, row]));
  control.send({
    event: brief ? "brief" : "list",
    list,
    text,
    rows: rows.map((row, id) => ({
      id,
      title: row.title.slice(0, 200),
      detail: row.detail?.slice(0, 200),
      icon: row.icon,
      end: row.end,
      progress: row.progress,
      heading: row.heading,
      png: row.png,
    })),
  });
}

const listTimers = new Map();

/** What a list shows has changed. */
function listChanged(list) {
  for (const [where, showing] of listed) {
    if (showing.list == list && !listTimers.has(where)) {
      const send = () => {
        listTimers.delete(where);
        sendList(where).catch(console.error);
      };
      listTimers.set(where, window.setTimeout(send, LIST_EVERY));
    }
  }
}

async function rowTapped(where, id, action) {
  const showing = listed.get(where);
  const row = showing?.rows.get(id);
  if (row) {
    await LISTS[showing.list].tap(row, action);
  }
}

// What happened, said for a few seconds.

const notices = new Map();
let noticed = 0;

/** Says something, with a button that does `act` if there is one. */
function notice(text, button, act) {
  const id = ++noticed;
  notices.clear();
  notices.set(id, { text, act });
  control.send({ event: "notice", id, text, button });
}

function noticePressed(id) {
  const act = notices.get(id)?.act;
  notices.delete(id);
  return act?.();
}

function alertNotice(id) {
  const said = notices.get(id);
  if (!said) {
    return;
  }
  const alert = Cc["@mozilla.org/alert-notification;1"].createInstance(
    Ci.nsIAlertNotification
  );
  alert.init(
    `denial-${id}`,
    "",
    Services.strings
      .createBundle("chrome://branding/locale/brand.properties")
      .GetStringFromName("brandShortName"),
    said.text,
    !!said.act
  );
  Cc["@mozilla.org/alerts-service;1"]
    .getService(Ci.nsIAlertsService)
    .showAlert(alert, (subject, topic) => {
      if (topic == "alertclickcallback") {
        said.act?.();
      }
    });
}
