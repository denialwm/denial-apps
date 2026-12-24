/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * Websites that are apps: what one is called, where it starts and its icon, and
 * what is different in a window that is one's.
 *
 * In:  {cmd: "webApp", tab, text} (asks about its page, which has the title
 *      `text`)
 * Out: {event: "webApp", name, url, png}
 */

/* import-globals-from asks.js */
/* import-globals-from lists.js */
/* import-globals-from shared.js */
/* import-globals-from suggest.js */
/* import-globals-from window.js */

"use strict";

ChromeUtils.defineESModuleGetters(this, {
  ManifestObtainer: "moz-src:///dom/manifest/ManifestObtainer.sys.mjs",
});

/** An icon's side, for the largest place on a dense screen. */
const APP_ICON = 384;
/** As much of the tile as an icon has that is a shape of its own, and one too
 * small to be that large. */
const SHAPE = 0.72;
const SMALL = 0.5;
/** How long the website has for what it says of itself, and for its icon. */
const MANIFEST_WITHIN = 4000;
const ICON_WITHIN = 8000;

/** What `promise` comes to, or null where that takes longer or fails. */
function within(promise, time) {
  return Promise.race([
    promise.catch(error => {
      console.error(error);
      return null;
    }),
    new Promise(resolve => setTimeout(resolve, time, null)),
  ]);
}

/** Asks whether a page's website becomes an app, and makes it one. */
async function askWebApp(browser, title) {
  const page = browser.currentURI.spec;
  const manifest = await within(
    ManifestObtainer.browserObtainManifest(browser),
    MANIFEST_WITHIN
  );
  const start = URL.parse(manifest?.start_url ?? "");
  let name = (manifest?.short_name || manifest?.name || title).trim();
  let url = start?.origin == new URL(page).origin ? start.href : page;
  const tile = within(tileOf(page, manifest?.icons ?? [], name), ICON_WITHIN);
  let text = "";
  for (;;) {
    const answer = await ask(browser, {
      title: settings.has("phone") ? "Add to home" : "Add to apps",
      text,
      fields: [
        { label: "Name", value: name },
        { label: "Address", value: url },
      ],
      buttons: ["Add", null],
    }).answer;
    if (answer?.button !== 0) {
      return;
    }
    const [named, typed] = answer.fields.map(field => field.trim());
    const address =
      URL.parse(typed) ?? (typed ? URL.parse(`https://${typed}`) : null);
    if (/^https?:$/.test(address?.protocol)) {
      control.send({
        event: "webApp",
        name: named || hostOf(address.href),
        url: address.href,
        png: (await tile) ?? (await letterTile(named || hostOf(address.href))),
      });
      return;
    }
    name = named;
    url = typed;
    text = "This is not the address of a website";
  }
}

/** The website's icon as an app's, a PNG in base64. */
async function tileOf(page, given, name) {
  const side = ({ sizes }) =>
    Math.max(0, ...(sizes ?? []).map(size => (size == "any" ? 1024 : parseInt(size) || 0)));
  const own = purpose =>
    given
      .filter(icon => (icon.purpose ?? ["any"]).includes(purpose))
      .sort((a, b) => side(b) - side(a))
      .map(({ src }) => ({ at: src, masked: purpose == "maskable" }))
      .filter(({ at }) => /^(https?|data):/.test(at));
  const links = await iconsOf(page);
  const isTile = ({ worth }) => worth >= 10000;
  const icons = [
    ...own("maskable"),
    ...links.filter(isTile),
    ...own("any"),
    ...links.filter(link => !isTile(link)),
  ];
  for (const { at, masked } of icons) {
    try {
      return await drawTile(await pictureFrom(at), masked);
    } catch (error) {
      console.error(error);
    }
  }
  return letterTile(name);
}

/** Vector5's own tile (icon.svg), for `draw` to fill. */
async function tilePng(background, draw) {
  const canvas = new OffscreenCanvas(APP_ICON, APP_ICON);
  const context = canvas.getContext("2d");
  const unit = APP_ICON / 1024;
  const inset = 14 * unit;
  context.beginPath();
  context.roundRect(
    inset,
    inset,
    APP_ICON - 2 * inset,
    APP_ICON - 2 * inset,
    108 * unit
  );
  context.clip();
  context.fillStyle = background;
  context.fillRect(0, 0, APP_ICON, APP_ICON);
  draw(context);
  return (await (await canvas.convertToBlob()).bytes()).toBase64();
}

async function drawTile(url, masked) {
  const image = new Image();
  image.src = url;
  await image.decode();
  // One that states no size is drawn in any.
  const width = image.naturalWidth || APP_ICON;
  const height = image.naturalHeight || APP_ICON;
  const vector = url.startsWith("data:image/svg");
  const large = Math.min(width, height);
  const look = new OffscreenCanvas(32, 32);
  const seen = look.getContext("2d", { willReadFrequently: true });
  seen.drawImage(image, 0, 0, 32, 32);
  // A tile of its own is filled up to its corners, or near them.
  const filled = [
    [1, 1],
    [30, 1],
    [1, 30],
    [30, 30],
  ].every(([x, y]) => seen.getImageData(x, y, 1, 1).data[3] > 250);
  const whole = (masked || filled) && (vector || large >= 96);
  const share = whole ? 1 : vector || large >= 96 ? SHAPE : SMALL;
  const scale = (APP_ICON * share) / Math.max(width, height);
  const size = [Math.round(width * scale), Math.round(height * scale)];
  // Scaled before it is drawn, as in pictureOf.
  const icon = await createImageBitmap(image, {
    resizeWidth: size[0],
    resizeHeight: size[1],
    resizeQuality: "high",
  });
  return tilePng("white", context =>
    context.drawImage(icon, (APP_ICON - size[0]) / 2, (APP_ICON - size[1]) / 2)
  );
}

/** For a website without an icon: the first letter of its name. */
function letterTile(name) {
  const letter = [...(name.trim() || "?")][0].toLocaleUpperCase();
  return tilePng("#3b4252", context => {
    context.fillStyle = "white";
    context.font = `600 ${APP_ICON * 0.5}px sans-serif`;
    context.textAlign = "center";
    const { actualBoundingBoxAscent: up, actualBoundingBoxDescent: down } =
      context.measureText(letter);
    context.fillText(letter, APP_ICON / 2, (APP_ICON + up - down) / 2);
  });
}

// In an app's window.

/** The website a page is of, by the name it was registered under. */
function websiteOf(uri) {
  try {
    return Services.eTLD.getBaseDomain(uri);
  } catch {
    // An address in numbers, or a computer in this network.
    return uri.asciiHost;
  }
}

/** Whether this is an app's window and a page is not of its website. */
function isOutside(uri) {
  if (!window.denialApp || uri.schemeIs("about")) {
    return false;
  }
  return (
    !/^https?$/.test(uri.scheme) ||
    websiteOf(uri) != websiteOf(Services.io.newURI(window.denialApp))
  );
}

/**
 * A link that opens another website in a new tab does so in the browser. A
 * window a page's script opens stays with the app: that may be a sign-in, which
 * tells the page of it.
 */
function leaveApp(uri, info) {
  const isLink = !info || info.forceNoOpener;
  if (uri && isLink && isOutside(uri)) {
    openPage(uri.spec, "new");
    throw Components.Exception("It is in the browser", Cr.NS_ERROR_ABORT);
  }
}

/** Has an app's page be shown as one, and stay at its size (DenialChild). */
function fixSize(browser) {
  if (!window.denialApp) {
    return;
  }
  // Another page may have another context.
  const context = browser.browsingContext;
  context.displayMode = "standalone";
  try {
    context.currentWindowGlobal?.getActor("Denial").sendAsyncMessage("fixSize");
  } catch {
    // It is a page of Firefox's own.
  }
}
