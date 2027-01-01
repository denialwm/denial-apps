/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * The visited websites and the bookmarks that go with what is typed in the
 * address, and the icons of the home's shortcuts.
 *
 * In:  {cmd: "suggest", text}, {cmd: "forget", text} (asks whether to take the
 *      website at the host `text` out of the history), {cmd: "siteIcon", text}
 * Out: {event: "suggested", text, sites: [{url, title, host, png,
 *      bookmark}]},
 *      {event: "siteIcon", url, png, inset}
 */

/* import-globals-from asks.js */
/* import-globals-from gbrowser.js */
/* import-globals-from lists.js */
/* import-globals-from window.js */

"use strict";

/** How many websites are sent, how many bookmarks, and how many of both. */
const SITES = 4;
const MARKED = 3;
const SUGGESTIONS = 5;
/** How many are looked at for them: with www and without is one. */
const LOOKED_AT = 20;

/** What is typed and not looked up yet, and what was last. */
let toSuggest = null;
let suggestedFor = "";
let suggesting = false;

/** Answers the newest of what is typed while an answer is worked out. */
async function suggest(text) {
  toSuggest = text;
  if (suggesting) {
    return;
  }
  suggesting = true;
  try {
    while (toSuggest !== null) {
      suggestedFor = toSuggest;
      toSuggest = null;
      const [visited, marked] = await Promise.all([
        sitesFrom(suggestedFor),
        bookmarksFrom(suggestedFor),
      ]);
      const visitedToo = ({ url }) => visited.some(site => site.url == url);
      const others = marked.filter(one => !visitedToo(one));
      const sites = [
        ...visited.slice(0, SUGGESTIONS - others.length),
        ...others,
      ];
      control.send({ event: "suggested", text: suggestedFor, sites });
    }
  } finally {
    suggesting = false;
  }
}

/** A host without what only says that it is a website, or a phone's. */
const plainHost = host => host.replace(/^m\./, "").replace(/^www\./, "");

/**
 * The websites whose name starts with what is typed, the most visited first.
 * It is their first page that is suggested, never one further in: those are a
 * sign-in of last week, or what was searched for.
 */
async function sitesFrom(typed) {
  const start = plainHost(shortAddress(typed.trim().toLowerCase()));
  if (!start) {
    return [];
  }
  const db = await PlacesUtils.promiseDBConnection();
  const found = await db.executeCached(
    `SELECT o.prefix || o.host || "/" AS first, o.host, SUM(p.visit_count) AS visits,
            MAX(p.last_visit_date) AS visited, p.url,
            (SELECT title FROM moz_places f
             WHERE f.url_hash = hash(o.prefix || o.host || "/")
               AND f.url = o.prefix || o.host || "/")
     FROM moz_origins o JOIN moz_places p ON p.origin_id = o.id
     WHERE o.prefix IN ("https://", "http://")
       AND p.last_visit_date NOT NULL AND p.hidden = 0
       AND (instr(o.host, :start) = 1 OR instr(o.host, "www." || :start) = 1
            OR instr(o.host, "m." || :start) = 1)
     GROUP BY o.id
     ORDER BY visits DESC, visited DESC
     LIMIT ${LOOKED_AT}`,
    { start }
  );
  const sites = new Map();
  for (const row of found) {
    const [first, host, last, title] = [0, 1, 4, 5].map(at => row.getResultByIndex(at));
    const name = plainHost(host);
    const site = sites.get(name);
    if (!site) {
      sites.set(name, { url: first, last, title: title ?? "" });
    } else {
      site.title ||= title ?? "";
      if (site.url.startsWith("http:") && first.startsWith("https:")) {
        site.url = first;
      }
    }
  }
  return Promise.all(
    [...sites].slice(0, SITES).map(async ([host, { url, last, title }]) => ({
      url,
      host,
      title: title.slice(0, 200),
      png: (await iconAt(url)) ?? (await iconAt(last)),
    }))
  );
}

/**
 * The bookmarks with every word of what is typed in their title or address:
 * first those with a word that starts so, then the most visited.
 */
async function bookmarksFrom(typed) {
  const words = shortAddress(typed.trim().toLowerCase()).split(/\s+/);
  if (!words[0]) {
    return [];
  }
  const found = [];
  for (const { title, url, visits } of await bookmarks.all()) {
    const text = `${title} ${shortAddress(url)}`.toLowerCase();
    if (words.every(word => text.includes(word))) {
      const starts = text.split(/[^\p{L}\p{N}]+/u);
      const first = words.every(word => starts.some(one => one.startsWith(word)));
      found.push({ title, url, visits, first });
    }
  }
  found.sort((a, b) => b.first - a.first || b.visits - a.visits);
  return Promise.all(
    found.slice(0, MARKED).map(async ({ title, url }) => ({
      url,
      host: plainHost(hostOf(url)),
      title: (title || shortAddress(url)).slice(0, 200),
      png: await iconAt(url),
      bookmark: true,
    }))
  );
}

/** The icons already made, by where they are from. */
const madeIcons = new Map();

/** The icon the history has for a page, or none. */
async function iconAt(url) {
  try {
    const icon = await PlacesUtils.favicons.getFaviconForPage(
      Services.io.newURI(url),
      ICON
    );
    if (!icon) {
      return null;
    }
    const { spec } = icon.uri;
    if (!madeIcons.has(spec)) {
      madeIcons.set(spec, await pngOf(icon.dataURI.spec));
    }
    return madeIcons.get(spec);
  } catch (error) {
    console.error(error);
    return null;
  }
}

async function forget(host) {
  const { button } =
    (await ask(null, {
      title: "Forget this website?",
      text: host,
      buttons: ["Forget", null],
    }).answer) ?? {};
  if (button !== 0) {
    return;
  }
  const db = await PlacesUtils.promiseDBConnection();
  const found = await db.executeCached(
    `SELECT p.url FROM moz_origins o JOIN moz_places p ON p.origin_id = o.id
     WHERE o.host IN (:host, "www." || :host, "m." || :host)
       AND p.last_visit_date NOT NULL`,
    { host }
  );
  const pages = found.map(row => row.getResultByIndex(0));
  if (pages.length) {
    await PlacesUtils.history.remove(pages);
  }
  await suggest(suggestedFor);
}

/** The side of a shortcut's icon, on a dense screen. */
const TILE = 144;
/** How long a site has to answer. */
const SITE_WITHIN = 10000;

async function getFrom(at) {
  const answer = await fetch(at, {
    credentials: "omit",
    signal: AbortSignal.timeout(SITE_WITHIN),
  });
  if (!answer.ok) {
    throw new Error(`${at}: ${answer.status}`);
  }
  return answer;
}

/** The picture at an address, as one that has all of it. */
async function pictureFrom(at) {
  const bytes = await (await getFrom(at)).blob();
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(bytes);
  });
}

/**
 * Where the icons of the website at an address are, the best first: what it has
 * for a phone's home screen, which fills a tile, or else its largest other one.
 */
async function iconsOf(url) {
  let icons = [];
  let base = url;
  try {
    const page = await getFrom(url);
    base = page.url;
    const links = new DOMParser()
      .parseFromString(await page.text(), "text/html")
      .querySelectorAll("link[rel][href]");
    icons = [...links]
      .map(link => {
        const rel = link.getAttribute("rel").toLowerCase().split(/\s+/);
        const side = parseInt(link.getAttribute("sizes")) || 0;
        const vector = link.getAttribute("type") == "image/svg+xml";
        const worth = rel.some(one => one.startsWith("apple-touch-icon"))
          ? 10000 + side
          : rel.includes("icon") && (vector ? 1000 : side || 1);
        return { worth, at: URL.parse(link.getAttribute("href"), base)?.href };
      })
      .filter(({ worth, at }) => worth && /^(https?|data):/.test(at))
      .sort((a, b) => b.worth - a.worth);
  } catch (error) {
    console.error(error);
  }
  icons.push({ worth: 1, at: new URL("/apple-touch-icon.png", base).href });
  icons.push({ worth: 0, at: new URL("/favicon.ico", base).href });
  return icons;
}

async function sendSiteIcon(url) {
  for (const { at } of await iconsOf(url)) {
    try {
      const picture = await pictureOf(await pictureFrom(at), TILE);
      control.send({ event: "siteIcon", url, ...picture });
      return;
    } catch (error) {
      console.error(error);
    }
  }
}
