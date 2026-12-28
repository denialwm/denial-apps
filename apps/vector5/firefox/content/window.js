/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * `firefox --chrome chrome://denial/content/window.xhtml?control=SOCKET` opens
 * this window, for Denial's browser to show inside its own. On a phone
 * `&phone` is in it too, and `&app=URL` in the window of the web app that starts
 * there. Each window of Denial's browser has one, all in one Firefox: the first
 * opens the others. Its title is the name of its socket, by which Denial's
 * browser knows which is which.
 *
 * Web pages in tabs, one of them shown, driven by Denial's browser over the
 * Unix socket: one JSON object per line each way. A tab is a number: Denial's
 * browser gives those it opens positive ones, and those a page opens get
 * negative ones here.
 *
 * In:  {cmd: "load", tab, text, private, desktop} (makes the tab if there is
 *      none),
 *      {cmd: "window", text} (opens another window: its address),
 *      {cmd: "select", tab} (null: none is on screen), {cmd: "close", tab},
 *      {cmd: "hold", tab, value} (it is closed for now, or is not after all),
 *      {cmd: "back" | "forward" | "reload" | "stop", tab},
 *      {cmd: "preview", tab, path, scale},
 *      {cmd: "settings"}, {cmd: "set", name, value},
 *      {cmd: "addEngine", name, url}, {cmd: "editEngine", was, name, url},
 *      {cmd: "removeEngine", name}, {cmd: "clear"},
 *      {cmd: "answer", ...} (see asks.js),
 *      {cmd: "leaveFullscreen"} (see fullscreen.js), and those of ext-popup.js,
 *      lists.js, glass.js, move.js, pip.js, site.js, suggest.js, tools.js,
 *      webapp.js and zoom.js
 * Out: {event: "location", tab, url, site, outside, back, forward} (`site`: the
 *      extension whose page it is, `outside`: it is not of the web app's
 *      website), {event: "title", tab, title},
 *      {event: "loading", tab, on}, {event: "shown", tab},
 *      {event: "preview", tab, path, width, height},
 *      {event: "opened", tab, from, popup, behind}, {event: "closed", tab},
 *      {event: "gone", tab} (its process died: its page has to load again),
 *      {event: "settings", engines, engine, strict, httpsOnly, zoom,
 *      version},
 *      {event: "searched", text} (what was loaded is no address: it was
 *      looked up), {event: "cleared"}, {event: "ask"}, {event: "unask"} (see
 *      asks.js), {event: "fullscreen"} (see fullscreen.js), and those of
 *      ext-popup.js, lists.js, move.js, pip.js, site.js, suggest.js, tools.js,
 *      webapp.js and zoom.js
 */

/* import-globals-from asks.js */
/* import-globals-from ext-popup.js */
/* import-globals-from extensions.js */
/* import-globals-from fullscreen.js */
/* import-globals-from gbrowser.js */
/* import-globals-from glass.js */
/* import-globals-from lists.js */
/* import-globals-from move.js */
/* import-globals-from pip.js */
/* import-globals-from shared.js */
/* import-globals-from site.js */
/* import-globals-from tools.js */
/* import-globals-from webapp.js */
/* import-globals-from zoom.js */

"use strict";

/** On a phone a page is laid out for one, and told it is touched by a finger. */
if (settings.has("phone")) {
  document.documentElement.classList.add("phone");
  const version = Services.appinfo.version.split(".")[0];
  const prefs = Services.prefs.getDefaultBranch("");
  // Firefox for Android's own user agent, at this Firefox's version.
  prefs.setStringPref(
    "general.useragent.override",
    `Mozilla/5.0 (Android 16; Mobile; rv:${version}.0) Gecko/${version}.0 Firefox/${version}.0`
  );
  prefs.setBoolPref("dom.meta-viewport.enabled", true);
  prefs.setIntPref("dom.w3c_touch_events.enabled", 1);
  prefs.setBoolPref("dom.w3c_touch_events.legacy_apis.enabled", true);
  prefs.setIntPref("ui.primaryPointerCapabilities", 1);
  prefs.setIntPref("ui.allPointerCapabilities", 1);
  // Keep phone memory and process spawn overhead tight without breaking Fission.
  prefs.setIntPref("dom.ipc.processPrelaunch.fission.number", 1);
  prefs.setIntPref("dom.ipc.processCount.webIsolated", 2);
  prefs.setBoolPref("browser.tabs.unloadOnLowMemory", true);
} else {
  const prefs = Services.prefs.getDefaultBranch("");
  // A computer's tabs show their sites' icons (gbrowser.js) and can pop
  // videos out into Picture-in-Picture (pip.js).
  prefs.setBoolPref("browser.chrome.site_icons", true);
  prefs.setBoolPref("media.videocontrols.picture-in-picture.enabled", true);
}

const lazy = {};
ChromeUtils.defineESModuleGetters(this, {
  E10SUtils: "resource://gre/modules/E10SUtils.sys.mjs",
  PrivateBrowsingUtils: "resource://gre/modules/PrivateBrowsingUtils.sys.mjs",
  SearchService: "moz-src:///toolkit/components/search/SearchService.sys.mjs",
  SearchUtils: "moz-src:///toolkit/components/search/SearchUtils.sys.mjs",
  UserSearchEngine:
    "moz-src:///toolkit/components/search/UserSearchEngine.sys.mjs",
});
ChromeUtils.defineESModuleGetters(lazy, {
  ContentBlockingPrefs:
    "moz-src:///browser/components/protections/ContentBlockingPrefs.sys.mjs",
});
const nav = Ci.nsIWebNavigation;

/** Each tab's <browser>, by its number. */
const tabs = new Map();
let shown = null;
let lastShown = null;
let opened = 0;
let control;

class Control {
  constructor(path) {
    const file = Cc["@mozilla.org/file/local;1"].createInstance(Ci.nsIFile);
    file.initWithPath(path);
    const transport = Cc["@mozilla.org/network/socket-transport-service;1"]
      .getService(Ci.nsISocketTransportService)
      .createUnixDomainTransport(file);
    this.output = transport.openOutputStream(0, 0, 0);
    this.writer = Cc["@mozilla.org/binaryoutputstream;1"].createInstance(
      Ci.nsIBinaryOutputStream
    );
    this.writer.setOutputStream(this.output);
    this.encoder = new TextEncoder();
    this.input = transport
      .openInputStream(0, 0, 0)
      .QueryInterface(Ci.nsIAsyncInputStream);
    this.reader = Cc["@mozilla.org/binaryinputstream;1"].createInstance(
      Ci.nsIBinaryInputStream
    );
    this.reader.setInputStream(this.input);
    this.decoder = new TextDecoder();
    this.pending = "";
    this.wait();
  }

  wait() {
    this.input.asyncWait(this, 0, 0, Services.tm.mainThread);
  }

  onInputStreamReady() {
    let bytes;
    try {
      bytes = this.reader.readByteArray(this.input.available());
    } catch {
      // The window of Denial's browser is gone that this page is in.
      DenialHooks.leave(window);
      return;
    }
    this.pending += this.decoder.decode(new Uint8Array(bytes), {
      stream: true,
    });
    const lines = this.pending.split("\n");
    this.pending = lines.pop();
    this.wait();
    for (const line of lines) {
      command(JSON.parse(line)).catch(console.error);
    }
  }

  send(message) {
    const bytes = this.encoder.encode(JSON.stringify(message) + "\n");
    try {
      this.writer.writeByteArray(bytes);
    } catch (error) {
      console.error(error);
    }
  }
}

async function command(message) {
  const { cmd, tab, text, name, value, path, scale } = message;
  let browser = tabs.get(tab);
  switch (cmd) {
    case "load":
      if (!URL.canParse(text)) {
        // Words are looked up with the default search engine.
        await SearchService.init();
      }
      browser = tabs.get(tab);
      if (!browser) {
        browser = await addTab(tab, { isPrivate: message.private });
        if (message.desktop) {
          setDesktop(browser, true);
        }
      }
      loadText(browser, text);
      if (tab === shown) {
        show(tab);
      }
      if (!message.private && searchedFor(text)) {
        control.send({ event: "searched", text });
      }
      break;
    case "window":
      DenialHooks.open(text);
      break;
    case "adopt":
      await adoptTab(message);
      break;
    case "duplicate":
      await duplicateTab(message);
      break;
    case "dragPicture":
      await sendDragPicture(message);
      break;
    case "webApp":
      if (browser) {
        await askWebApp(browser, text);
      }
      break;
    case "select":
      show(tab);
      break;
    case "close":
      removeTab(tab);
      break;
    case "hold":
      hold(browser, value);
      break;
    case "back":
      browser?.goBack();
      break;
    case "forward":
      browser?.goForward();
      break;
    case "preview":
      if (browser) {
        await sendPreview(tab, browser, path, scale);
      }
      break;
    case "glass":
      setGlass(name, message.pane);
      break;
    case "press":
      press(message.x, message.y);
      break;
    case "reload":
      browser?.reload();
      break;
    case "stop":
      browser?.stop();
      break;
    case "zoom":
      zoom(browser, value);
      break;
    case "settings":
      await sendSettings();
      break;
    case "set":
      await set(name, value);
      await sendSettings();
      break;
    case "addEngine":
      await addEngine(name, message.url);
      await sendSettings();
      break;
    case "editEngine":
      await editEngine(message.was, name, message.url);
      await sendSettings();
      break;
    case "removeEngine":
      await removeEngine(name);
      await sendSettings();
      break;
    case "leaveFullscreen":
      leaveFullscreen();
      break;
    case "pip":
      await togglePip(browser);
      break;
    case "closePopup":
      closeExtensionPopup();
      break;
    case "answer":
      answered(message);
      break;
    case "find":
      if (browser) {
        find(tab, browser, text, message.before);
      }
      break;
    case "desktop":
      if (browser) {
        setDesktop(browser, value);
        browser.reload();
      }
      break;
    case "share":
      if (browser) {
        await share(browser, browser.currentURI.spec, browser.contentTitle);
      }
      break;
    case "list":
      await showList("screen", message.list && { list: message.list, text });
      break;
    case "brief":
      await showList(
        "brief",
        message.list && { list: message.list, most: message.most }
      );
      break;
    case "site":
      if (browser) {
        await showSite(browser);
      }
      break;
    case "suggest":
      await suggest(text);
      break;
    case "forget":
      await forget(text);
      break;
    case "siteIcon":
      await sendSiteIcon(text);
      break;
    case "row":
      await rowTapped(
        message.brief ? "brief" : "screen",
        message.id,
        message.action
      );
      break;
    case "star":
      await bookmarks.toggle(tab);
      break;
    case "noticed":
      await noticePressed(message.id);
      break;
    case "alert":
      alertNotice(message.id);
      break;
    case "clear":
      Services.clearData.deleteData(
        Ci.nsIClearDataService.CLEAR_COOKIES_AND_SITE_DATA |
          Ci.nsIClearDataService.CLEAR_ALL_CACHES |
          Ci.nsIClearDataService.CLEAR_HISTORY,
        () => control.send({ event: "cleared" })
      );
      break;
  }
}

function loadText(browser, text) {
  browser.fixupAndLoadURIString(text, {
    loadFlags:
      nav.LOAD_FLAGS_ALLOW_THIRD_PARTY_FIXUP |
      nav.LOAD_FLAGS_FIXUP_SCHEME_TYPOS,
    triggeringPrincipal: Services.scriptSecurityManager.getSystemPrincipal(),
  });
}

/** Whether what was typed is looked up, and no address. */
function searchedFor(text) {
  const { FIXUP_FLAG_ALLOW_KEYWORD_LOOKUP, FIXUP_FLAG_FIX_SCHEME_TYPOS } =
    Ci.nsIURIFixup;
  try {
    return !!Services.uriFixup.getFixupURIInfo(
      text,
      FIXUP_FLAG_ALLOW_KEYWORD_LOOKUP | FIXUP_FLAG_FIX_SCHEME_TYPOS
    ).keywordAsSent;
  } catch {
    return false;
  }
}

/** The number of a <browser>'s tab. */
function tabOf(browser) {
  return browser?.denialTab?.number;
}

/** Where the private tabs are while there are any: a window in ours. */
let privatePlace = null;

/**
 * Makes the place for a private tab. Firefox forgets what private tabs did
 * when the last of them goes, and this with it.
 */
async function makePrivatePlace() {
  privatePlace ??= new Promise(resolve => {
    const frame = document.createXULElement("browser");
    frame.setAttribute("disablehistory", "true");
    frame.className = "place";
    document.querySelector(".tabs").append(frame);
    // Only before it has a page.
    frame.browsingContext.usePrivateBrowsing = true;
    frame.addEventListener("load", () => resolve(frame), {
      capture: true,
      once: true,
    });
    frame.setAttribute("src", "chrome://denial/content/private.xhtml");
  });
  return privatePlace;
}

/** Makes a tab, waiting for the place of a private one if need be. */
function addTab(tab, { isPrivate, ...options }) {
  return isPrivate
    ? makePrivatePlace().then(({ contentDocument }) =>
        makeTab(tab, contentDocument, options)
      )
    : makeTab(tab, document, options);
}

function makeTab(tab, place, { openWindowInfo, userContextId, popupOf } = {}) {
  const browser = place.createXULElement("browser");
  for (const [name, value] of Object.entries({
    type: "content",
    nodefaultsrc: "true",
    maychangeremoteness: "true",
    // What Firefox does for the pages of its own tabs.
    messagemanagergroup: "browsers",
    autocompletepopup: "offers",
    remote: "true",
    remoteType: ChromeUtils.predictRemoteTypeForURI(null, { window }),
  })) {
    browser.setAttribute(name, value);
  }
  if (openWindowInfo) {
    browser.openWindowInfo = openWindowInfo;
  }
  if (userContextId) {
    browser.setAttribute("usercontextid", userContextId);
  }
  browser.denialTab = tabElement(tab, browser, popupOf);
  tabs.set(tab, browser);
  place.querySelector(".tabs").append(browser);
  // The browser holds it weakly.
  browser.denialProgress = progress(tab, browser);
  browser.addProgressListener(
    browser.denialProgress,
    Ci.nsIWebProgress.NOTIFY_ALL
  );
  browser.addEventListener("pagetitlechanged", () => {
    control.send({ event: "title", tab, title: browser.contentTitle });
    browser.denialTab.say("TabAttrModified", { changed: ["label"] });
  });
  // The wheel with Control held.
  browser.addEventListener("DoZoomEnlarge", () => zoom(browser, 1));
  browser.addEventListener("DoZoomReduce", () => zoom(browser, -1));
  // Its page has closed itself.
  browser.addEventListener("DOMWindowClose", event => {
    event.preventDefault();
    removeTab(tab);
    control.send({ event: "closed", tab });
  });
  browser.addEventListener("oop-browser-crashed", event => {
    if (event.isTopFrame) {
      removeTab(tab);
      control.send({ event: "gone", tab });
    }
  });
  browser.addEventListener("XULFrameLoaderCreated", () => {
    if (shown === tab || isInPip(browser)) {
      browser.preserveLayers(true);
    }
  });
  if (window.denialApp) {
    // Its pages know that they are an app's.
    browser.browsingContext.displayMode = "standalone";
  }
  browser.docShellIsActive = false;
  browser.denialTab.say("TabOpen");
  return browser;
}

let previewCanvas = null;
let previewContext = null;

/** Writes what a tab shows to a file, as rows of RGBA. */
async function sendPreview(tab, browser, path, scale) {
  const page = browser.browsingContext.currentWindowGlobal;
  // By itself Firefox draws a window's worth of the page in its own size, which
  // is a corner of one that is made smaller to fit, as those for computers are.
  const seen = await page
    .getActor("Denial")
    .sendQuery("seen")
    .catch(() => null);
  const zoomed = seen && Math.abs(seen.scale - 1) > 0.01;
  const image = await page.drawSnapshot(
    zoomed
      ? new DOMRect(seen.pageLeft, seen.pageTop, seen.width, seen.height)
      : null,
    window.devicePixelRatio * scale * (zoomed ? seen.scale : 1),
    "white"
  );
  const { width, height } = image;
  if (!previewCanvas) {
    previewCanvas = new OffscreenCanvas(width, height);
    previewContext = previewCanvas.getContext("2d", {
      alpha: false,
      willReadFrequently: true,
    });
  } else if (previewCanvas.width != width || previewCanvas.height != height) {
    previewCanvas.width = width;
    previewCanvas.height = height;
  }
  previewContext.drawImage(image, 0, 0);
  image.close();
  const pixels = previewContext.getImageData(0, 0, width, height).data;
  await IOUtils.write(path, new Uint8Array(pixels.buffer));
  control.send({ event: "preview", tab, path, width, height });
}

function removeTab(tab) {
  const browser = tabs.get(tab);
  if (!browser) {
    return;
  }
  if (extensionPopup?.forTab === tab) {
    closeExtensionPopup();
  }
  closePipForBrowser(browser);
  browser.denialTab.say("TabClose");
  tabs.delete(tab);
  dropAsks(browser);
  browser.removeProgressListener(browser.denialProgress);
  browser.denialTab.remove();
  const place = browser.ownerDocument;
  browser.remove();
  if (place != document && !place.querySelector("browser")) {
    privatePlace?.then(frame => frame.remove());
    privatePlace = null;
  }
}

/** A tab is closed, but may come back for a moment. */
function hold(browser, on) {
  if (!browser) {
    return;
  }
  if (on) {
    if (extensionPopup?.forTab === tabOf(browser)) {
      closeExtensionPopup();
    }
    dropAsks(browser);
    closePipForBrowser(browser);
    browser.browsingContext.mediaController?.mute();
    stopSharing(browser, "screen");
    stopSharing(browser, "devices");
  } else {
    browser.browsingContext.mediaController?.unmute();
  }
}

/** Shows a tab, and says so once there is something of it to see. */
function show(tab) {
  const previousTab = gBrowser.selectedTab;
  shown = tab;
  lastShown = tab ?? lastShown;
  if (
    tab !== null &&
    extensionPopup &&
    extensionPopup.forTab !== null &&
    extensionPopup.forTab !== tab
  ) {
    closeExtensionPopup();
  }
  syncExtensionPopupBackdrop();
  // A field in a page keeps its place there, but the keyboard comes up for a
  // finger on it, not for its tab being shown again.
  Services.focus.clearFocus(window);
  for (const [other, browser] of tabs) {
    const selected = other === tab;
    browser.classList.toggle("shown", selected);
    browser.setAttribute("primary", selected);
    syncTabActivity(browser);
  }
  const browser = tabs.get(tab);
  privatePlace?.then(frame => {
    frame.classList.toggle(
      "shown",
      browser?.ownerDocument == frame.contentDocument
    );
  });
  if (!browser) {
    return;
  }
  reportPip(browser);
  if (gBrowser.selectedTab != previousTab) {
    browser.denialTab.lastAccessed = Date.now();
    browser.denialTab.say("TabSelect", { previousTab });
  }
  const say = () => {
    if (shown === tab) {
      control.send({ event: "shown", tab });
    }
  };
  if (browser.hasLayers) {
    say();
  } else {
    browser.addEventListener("MozLayerTreeReady", say, { once: true });
  }
}

const SETTINGS = {
  strict: "browser.contentblocking.category",
  httpsOnly: "dom.security.https_only_mode",
};

function engineUrl(engine) {
  if (!(engine instanceof UserSearchEngine)) {
    return null;
  }
  const url = engine.getURLOfType(SearchUtils.URL_TYPE.SEARCH);
  return url ? url.template.replaceAll("{searchTerms}", "%s") : "";
}

async function sendSettings() {
  await SearchService.init();
  const engines = await SearchService.getVisibleEngines();
  control.send({
    event: "settings",
    engines: engines.map(engine => ({
      name: engine.name,
      url: engineUrl(engine),
    })),
    engine: SearchService.defaultEngine.name,
    strict: Services.prefs.getStringPref(SETTINGS.strict, "") == "strict",
    httpsOnly: Services.prefs.getBoolPref(SETTINGS.httpsOnly),
    zoom: Math.round(usualZoom * 100),
    version: Services.appinfo.version,
  });
}

async function addEngine(name, url) {
  await SearchService.init();
  const template = url.replaceAll("%s", "{searchTerms}");
  try {
    const engine = await SearchService.addUserEngine({ name, url: template });
    await SearchService.setDefault(engine, SearchService.CHANGE_REASON.USER);
  } catch (error) {
    console.error("addEngine:", error);
    notice("The search engine could not be added");
  }
}

async function editEngine(was, name, url) {
  await SearchService.init();
  const engines = await SearchService.getVisibleEngines();
  const engine = engines.find(
    one => one instanceof UserSearchEngine && one.name == was
  );
  if (!engine) {
    return;
  }
  const template = url.replaceAll("%s", "{searchTerms}");
  try {
    if (name != engine.name && !engine.rename(name)) {
      notice("The search engine could not be saved");
      return;
    }
    const prev = engine.getURLOfType(SearchUtils.URL_TYPE.SEARCH)?.template;
    if (template != prev) {
      engine.changeUrl(SearchUtils.URL_TYPE.SEARCH, template, null);
      engine.updateFavicon();
    }
  } catch (error) {
    console.error("editEngine:", error);
    notice("The search engine could not be saved");
  }
}

async function removeEngine(name) {
  await SearchService.init();
  const engines = await SearchService.getVisibleEngines();
  const engine = engines.find(
    one => one instanceof UserSearchEngine && one.name == name
  );
  if (!engine) {
    return;
  }
  await SearchService.removeEngine(engine, SearchService.CHANGE_REASON.USER);
}

async function set(name, value) {
  switch (name) {
    case "engine": {
      const engines = await SearchService.getVisibleEngines();
      const engine = engines.find(one => one.name == value);
      if (engine) {
        await SearchService.setDefault(
          engine,
          SearchService.CHANGE_REASON.USER
        );
      }
      break;
    }
    case "strict": {
      Services.prefs.setStringPref(
        SETTINGS.strict,
        value ? "strict" : "standard"
      );
      lazy.ContentBlockingPrefs.setPrefExpectationsAndUpdate();
      break;
    }
    case "httpsOnly":
      Services.prefs.setBoolPref(SETTINGS.httpsOnly, value);
      break;
    case "zoom":
      stepUsualZoom(value);
      break;
  }
}

function sayLocation(tab, browser, location) {
  control.send({
    event: "location",
    tab,
    url: location.spec,
    site: WebExtensionPolicy.getByURI(location)?.name,
    outside: isOutside(location),
    back: browser.canGoBack,
    forward: browser.canGoForward,
  });
  bookmarks.say(tab).catch(console.error);
}

function progress(tab, browser) {
  return {
    QueryInterface: ChromeUtils.generateQI([
      "nsIWebProgressListener",
      "nsISupportsWeakReference",
    ]),

    onLocationChange(webProgress, request, location, flags) {
      const { LOCATION_CHANGE_SAME_DOCUMENT } = Ci.nsIWebProgressListener;
      if (webProgress.isTopLevel && !(flags & LOCATION_CHANGE_SAME_DOCUMENT)) {
        PopupNotifications.locationChange(browser);
        restoreZoom(browser);
        reportPip(browser);
        fixSize(browser);
      }
      if (webProgress.isTopLevel && location.spec != "about:blank") {
        sayLocation(tab, browser, location);
      }
      gBrowser.tell("onLocationChange", browser, ...arguments);
    },

    onStateChange(webProgress, request, flags) {
      const listener = Ci.nsIWebProgressListener;
      if (webProgress.isTopLevel && flags & listener.STATE_IS_NETWORK) {
        browser.denialTab.toggleAttribute(
          "busy",
          !!(flags & listener.STATE_START)
        );
        if (flags & listener.STATE_START) {
          control.send({ event: "loading", tab, on: true });
        } else if (flags & listener.STATE_STOP) {
          control.send({ event: "loading", tab, on: false });
          fixSize(browser);
          // A page that Back brings back whole does not say its title again.
          control.send({ event: "title", tab, title: browser.contentTitle });
        }
      }
      gBrowser.tell("onStateChange", browser, ...arguments);
    },
  };
}

/** Makes a tab that `from` opens: a private tab's are private. */
function openTab(from, options) {
  const tab = --opened;
  const place = tabs.get(from)?.ownerDocument ?? document;
  const browser = makeTab(tab, place, options);
  const popup = options.popupOf !== undefined;
  control.send({ event: "opened", tab, from, popup, behind: !!options.behind });
  return browser;
}

/** Where a page's new tabs and windows open: in a tab, which is shown. */
const pageOpener = {
  QueryInterface: ChromeUtils.generateQI(["nsIBrowserDOMWindow"]),

  get tabCount() {
    return tabs.size;
  },

  open(where, openWindowInfo) {
    const from = shown;
    if (where == Ci.nsIBrowserDOMWindow.OPEN_CURRENTWINDOW && tabs.has(from)) {
      return tabs.get(from);
    }
    if (where == Ci.nsIBrowserDOMWindow.OPEN_PRINT_BROWSER) {
      // Without an error Firefox opens a window of its own.
      throw Components.Exception("No printing", Cr.NS_ERROR_ABORT);
    }
    const browser = openTab(from, { openWindowInfo });
    if (from === null && extensionPopup) {
      gBrowser.selectedTab = browser.denialTab;
    }
    return browser;
  },

  load(browser, uri, principal, policyContainer, referrerInfo) {
    if (uri) {
      browser.loadURI(uri, {
        triggeringPrincipal: principal,
        policyContainer,
        referrerInfo,
      });
    }
    return browser;
  },

  // Firefox loads the page itself in what these two make.
  createContentWindow(uri, info, where) {
    leaveApp(uri, info);
    return this.open(where, info).browsingContext;
  },

  createContentWindowInFrame(uri, params, where) {
    leaveApp(uri, params.openWindowInfo);
    return this.open(where, params.openWindowInfo);
  },

  openURI(uri, info, where, flags, principal, policyContainer) {
    leaveApp(uri, info);
    const browser = this.open(where, info);
    return this.load(browser, uri, principal, policyContainer).browsingContext;
  },

  openURIInFrame(uri, params, where) {
    leaveApp(uri, params.openWindowInfo);
    return this.load(
      this.open(where, params.openWindowInfo),
      uri,
      params.triggeringPrincipal,
      params.policyContainer,
      params.referrerInfo
    );
  },

  canClose() {
    return true;
  },
};

/** A link clicked with the middle button, or with Control held. */
window.openLinkIn = (url, where, params) => {
  if (isOutside(Services.io.newURI(url))) {
    openPage(url, "new");
    return;
  }
  const behind =
    (where == "tab") ==
    Services.prefs.getBoolPref("browser.tabs.loadInBackground");
  const { openerBrowser, userContextId } = params;
  const browser = openTab(tabOf(openerBrowser) ?? shown, {
    userContextId,
    behind,
  });
  pageOpener.load(
    browser,
    Services.io.newURI(url),
    params.triggeringPrincipal,
    params.policyContainer,
    params.referrerInfo
  );
};

// The mouse's own buttons for these.
window.addEventListener("AppCommand", ({ command: name }) => {
  const browser = tabs.get(shown);
  if (name == "Back") {
    browser?.goBack();
  } else if (name == "Forward") {
    browser?.goForward();
  }
});

// Keep the shown tab's compositor layers while the window is occluded or
// minimized (as Firefox's Tabbrowser.on_visibilitychange does), so restoring
// the window does not composite a blank chrome frame before the content
// process repaints.
document.addEventListener("visibilitychange", () => {
  for (const browser of tabs.values()) {
    syncTabActivity(browser);
  }
  if (extensionPopup) {
    extensionPopup.browser.docShellIsActive = !document.hidden;
  }
});

window.addEventListener(
  "load",
  () => {
    window.browserDOMWindow = pageOpener;
    control = new Control(settings.get("control"));
    ChromeUtils.idleDispatch(() => {
      DenialHooks.install();
      installPipHooks();
      startExtensions();
      downloads.start().catch(console.error);
      knowAndroidLinks();
    });
  },
  { once: true }
);
