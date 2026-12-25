/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * A tab that goes from one window to another: its picture under the pointer
 * on the way, and its page, which goes on in the other window as it is.
 *
 * In:  {cmd: "adopt", tab, from, old, text, private, desktop} (takes tab `old`
 *      of the window named `from`; `text` is where it is, should it be gone),
 *      {cmd: "duplicate", tab, old, text, private, desktop} (makes a tab with
 *      the page of tab `old` and those before and after it),
 *      {cmd: "dragPicture", tab, path, scale, across, head, high, name, icon,
 *      font, back, fore, line, radius} (sizes in lp)
 * Out: {event: "dragPicture", tab, path, width, height}
 */

/* import-globals-from shared.js */
/* import-globals-from site.js */
/* import-globals-from window.js */

"use strict";

ChromeUtils.defineESModuleGetters(this, {
  SessionHistory: "resource://gre/modules/sessionstore/SessionHistory.sys.mjs",
});

async function adoptTab(message) {
  const { tab, old, text } = message;
  const from = DenialHooks.named(message.from);
  const browser = await addTab(tab, {
    isPrivate: message.private,
    userContextId: from?.containerOf(old),
  });
  if (from?.giveTab(old, browser)) {
    const { browsingContext } = browser;
    sayLocation(tab, browser, browser.currentURI);
    control.send({ event: "title", tab, title: browser.contentTitle });
    const on = browsingContext.webProgress.isLoadingDocument;
    control.send({ event: "loading", tab, on });
    saySharing(browser);
  } else {
    // It closed on the way, or cannot be moved.
    if (message.desktop) {
      setDesktop(browser, true);
    }
    loadText(browser, text);
  }
  if (tab === shown) {
    show(tab);
  }
}

async function duplicateTab(message) {
  const { tab, old, text } = message;
  const browser = await addTab(tab, {
    isPrivate: message.private,
    userContextId: containerOf(old),
  });
  if (message.desktop) {
    setDesktop(browser, true);
  }
  // One that has not loaded since the last time has no history.
  const like = tabs.get(old)?.browsingContext.sessionHistory;
  const history = like?.count
    ? SessionHistory.collectFromParent(text, true, like)
    : null;
  if (history?.entries[history.index - 1]?.url == text) {
    const { sessionHistory } = browser.browsingContext;
    SessionHistory.restoreFromParent(sessionHistory, history);
    sessionHistory.reloadCurrentEntry();
  } else {
    loadText(browser, text);
  }
  if (tab === shown) {
    show(tab);
  }
}

function containerOf(tab) {
  return tabs.get(tab)?.getAttribute("usercontextid");
}

/** Gives a tab's page to `browser`, in another window. The tab goes. */
function giveTab(tab, browser) {
  const old = tabs.get(tab);
  if (!old) {
    return false;
  }
  const page = old.browsingContext;
  // Each hears of what is in it: neither of the other's page.
  for (const one of [old, browser]) {
    one.removeProgressListener(one.denialProgress);
  }
  browser.swapDocShells(old);
  for (const one of [old, browser]) {
    one.addProgressListener(one.denialProgress, Ci.nsIWebProgress.NOTIFY_ALL);
  }
  removeTab(tab);
  return browser.browsingContext == page;
}

/** Draws a tab with its page under it, as it goes along with the pointer. */
async function sendDragPicture(message) {
  const { tab, path, scale, across, head, radius } = message;
  const browser = tabs.get(tab);
  const page = browser?.getBoundingClientRect();
  // No more of the page than there is, and none under an empty tab.
  const under = page?.width ? (across * page.height) / page.width : 0;
  const high = Math.min(message.high, head + under);
  const [width, height] = [across, high].map(side => Math.round(side * scale));
  const canvas = new OffscreenCanvas(width, height);
  const context = canvas.getContext("2d");
  context.scale(scale, scale);
  context.beginPath();
  context.roundRect(0.5, 0.5, across - 1, high - 1, radius);
  context.save();
  context.clip();
  context.fillStyle = message.back;
  context.fillRect(0, 0, across, high);
  if (under) {
    // One that cannot be drawn leaves its place empty.
    const image = await browser.browsingContext.currentWindowGlobal
      .drawSnapshot(null, (across * scale) / page.width, "white")
      .catch(console.error);
    if (image) {
      context.drawImage(image, 0, head, across, (across * image.height) / image.width);
      image.close();
    }
  }
  let at = 12;
  if (message.icon) {
    const bytes = Uint8Array.fromBase64(message.icon);
    const icon = await createImageBitmap(new Blob([bytes])).catch(() => null);
    if (icon) {
      context.drawImage(icon, at, (head - 18) / 2, 18, 18);
      at += 27;
    }
  }
  context.font = `14px ${JSON.stringify(message.font)}, sans-serif`;
  context.textBaseline = "middle";
  context.fillStyle = message.fore;
  context.fillText(fitted(context, message.name, across - at - 12), at, head / 2 + 1);
  context.restore();
  context.strokeStyle = message.line;
  context.stroke();
  const pixels = context.getImageData(0, 0, width, height).data;
  await IOUtils.write(path, new Uint8Array(pixels.buffer));
  control.send({ event: "dragPicture", tab, path, width, height });
}

/** As much of `text` as there is `room` for. */
function fitted(context, text, room) {
  if (context.measureText(text).width <= room) {
    return text;
  }
  const letters = [...text];
  while (letters.length && context.measureText(`${letters.join("")}…`).width > room) {
    letters.pop();
  }
  return `${letters.join("").trimEnd()}…`;
}
