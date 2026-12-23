/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * The pages of the history that go with what is typed in the address.
 *
 * In:  {cmd: "suggest", text}, {cmd: "forget", text} (takes the page at the
 *      address `text` out of the history)
 * Out: {event: "suggested", text, pages: [{url, title, address, host, png}]}
 */

/* import-globals-from gbrowser.js */
/* import-globals-from lists.js */
/* import-globals-from window.js */

"use strict";

/** How many pages are sent. */
const PAGES = 4;
/** How many are looked at for them: some are left out. */
const LOOKED_AT = 60;
/** How many of the typed words count. */
const WORDS = 6;

/** What is typed and not looked up yet. */
let toSuggest = null;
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
      const typed = toSuggest;
      toSuggest = null;
      control.send({ event: "suggested", text: typed, pages: await pagesWith(typed) });
    }
  } finally {
    suggesting = false;
  }
}

/**
 * Those whose site's name starts with what is typed come first, a site's own
 * first page before its others, and then the last visited.
 */
async function pagesWith(typed) {
  const words = shortAddress(typed.trim().toLowerCase())
    .replace(/^www\./, "")
    .split(/\s+/)
    .slice(0, WORDS);
  if (!words[0]) {
    return [];
  }
  const db = await PlacesUtils.promiseDBConnection();
  const found = await db.executeCached(
    `WITH pages AS (
       SELECT url, IFNULL(title, "") AS title, last_visit_date AS visited,
              substr(url, instr(url, "://") + 3) AS address
       FROM moz_places
       WHERE last_visit_date NOT NULL AND hidden = 0 AND url GLOB "http*"
     ), named AS (
       SELECT url, title, visited,
              CASE WHEN address GLOB "www.*" THEN substr(address, 5)
                   ELSE address END AS address
       FROM pages
     )
     SELECT url, title FROM named
     WHERE ${words
       .map((_, at) => `(instr(lower(title), :w${at}) OR instr(lower(address), :w${at}))`)
       .join(" AND ")}
     ORDER BY instr(lower(address), :w0) = 1 DESC,
              instr(lower(address), :w0) = 1
                AND instr(address, "/") = length(address) DESC,
              visited DESC
     LIMIT ${LOOKED_AT}`,
    Object.fromEntries(words.map((word, at) => [`w${at}`, word]))
  );
  await SearchService.init();
  const pages = new Map();
  for (const row of found) {
    const [url, title] = [0, 1].map(at => row.getResultByIndex(at));
    const address = shortAddress(url);
    // What was searched for is kept only where the person wants that, and
    // not here.
    if (pages.has(address) || SearchService.parseSubmissionURL(url).engine) {
      continue;
    }
    pages.set(address, {
      url,
      title: title.slice(0, 200),
      address: address.slice(0, 200),
      host: hostOf(url).replace(/^www\./, ""),
    });
    if (pages.size == PAGES) {
      break;
    }
  }
  return Promise.all(
    pages.values().map(async page => ({ ...page, png: await iconAt(page.url) }))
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
