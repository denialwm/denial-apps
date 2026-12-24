/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * What can be done with a page: find something in it, have it as a computer
 * gets it, share it, and what a finger held on a link or a picture offers.
 *
 * In:  {cmd: "find", tab, text, before} (again with the same text goes on to
 *      the next one, or the one before; no text ends it),
 *      {cmd: "desktop", tab, value}, {cmd: "share", tab}
 * Out: {event: "found", tab, at, of}
 */

/* import-globals-from ext-popup.js */
/* import-globals-from lists.js */
/* import-globals-from pip.js */
/* import-globals-from window.js */

"use strict";

function find(tab, browser, text, before) {
  const { finder } = browser;
  if (!text) {
    finder.highlight(false);
    finder.removeSelection();
    finder.onFindbarClose();
    finder.removeResultListener(browser.denialFind);
    browser.denialFind = null;
    return;
  }
  if (!browser.denialFind) {
    browser.denialFind = {
      onFindResult({ searchString }) {
        finder.requestMatchesCount(searchString, { linksOnly: false });
      },
      onHighlightFinished() {},
      onMatchesCountResult({ current, total }) {
        control.send({ event: "found", tab, at: current, of: total });
      },
    };
    finder.addResultListener(browser.denialFind);
    finder.onFindbarOpen();
  }
  if (browser.denialFind.text == text) {
    finder.findAgain(text, before, false, false);
    return;
  }
  browser.denialFind.text = text;
  finder.caseSensitive = false;
  finder.fastFind(text, false, false);
  finder.highlight(true, text, false);
}

/** Has a tab's pages come as for a computer, or as for a phone. */
function setDesktop(browser, on) {
  const { appinfo } = Services;
  const version = appinfo.version.split(".")[0];
  browser.browsingContext.customUserAgent = on
    ? `Mozilla/5.0 (X11; Linux x86_64; rv:${version}.0) Gecko/20100101 Firefox/${version}.0`
    : "";
  browser.browsingContext.forceDesktopViewport = on;
}

let toolHooksInstalled = false;
let contentAreaUtilsLoaded = false;

/** Installs the context menu hook after the control socket connects. */
function installToolHooks() {
  if (toolHooksInstalled) {
    return;
  }
  toolHooksInstalled = true;
  const { ContextMenuParent } = ChromeUtils.importESModule(
    "resource:///actors/ContextMenuParent.sys.mjs"
  );
  ContextMenuParent.prototype.receiveMessage = function ({ data }) {
    const browser = this.browsingContext.top.embedderElement;
    if (gBrowser.selectedBrowser == browser || isExtensionPopupBrowser(browser)) {
      held(browser, this.manager, data).catch(console.error);
    }
  };
}

function loadSaveURL() {
  if (!contentAreaUtilsLoaded) {
    contentAreaUtilsLoaded = true;
    Services.scriptloader.loadSubScript(
      "chrome://global/content/contentAreaUtils.js",
      window
    );
  }
}

/** What a file whose address is all of it is saved as. */
function nameInside(url) {
  const type = url.match(/^data:([^;,]+)/)?.[1];
  const known = Cc["@mozilla.org/mime;1"].getService(Ci.nsIMIMEService);
  return type
    ? `${type.split("/")[0]}.${known.getPrimaryExtension(type, "")}`
    : null;
}

/** Does what one of Firefox's own commands does, where the keyboard is. */
function edits(name) {
  return () =>
    document.commandDispatcher.getControllerForCommand(name)?.doCommand(name);
}

/** What a right click offers where there is no link and no picture. */
function plainChoices(browser, { onTextInput, onEditable }, said) {
  const choices = [];
  const editable = onTextInput || onEditable;
  if (said && editable) {
    choices.push(["Cut", "cut", edits("cmd_cut")]);
  }
  if (said) {
    choices.push(["Copy", "copy", edits("cmd_copy")]);
  }
  if (editable) {
    choices.push(
      ["Paste", "paste", edits("cmd_paste")],
      ["Select all", "list", edits("cmd_selectAll")]
    );
  } else if (said) {
    choices.push(["Search the web", "search", () => openPage(said, "new")]);
  }
  if (!choices.length) {
    if (browser.canGoBack) {
      choices.push(["Back", "back", () => browser.goBack()]);
    }
    if (browser.canGoForward) {
      choices.push(["Forward", "forward", () => browser.goForward()]);
    }
    choices.push(["Reload", "retry", () => browser.reload()]);
  }
  return choices;
}

/** A finger was held on something in a page, or it was right-clicked. */
async function held(browser, page, { context, ...data }) {
  const { onLink, linkURL, linkTextStr, onImage, mediaURL } = context;
  const video = context.onVideo || context.onAudio;
  const save = (url, referrer) => () => {
    loadSaveURL();
    return saveURL(
      url,
      null,
      nameInside(url),
      null,
      false,
      true,
      E10SUtils.deserializeReferrerInfo(referrer),
      page.cookieJarSettings,
      null,
      PrivateBrowsingUtils.isBrowserPrivate(browser),
      page.documentPrincipal
    );
  };
  const choices = [];
  const isPage = /^https?:/.test(linkURL);
  if (onLink) {
    const said = linkTextStr.trim();
    choices.push(
      ...(isPage
        ? addressChoices(linkURL, said == linkURL ? "" : said)
        : [
            [
              "Copy",
              "copy",
              () => copy(linkURL.replace(/^(mailto|tel|sms):/, "")),
            ],
          ])
    );
    if (isPage) {
      choices.push([
        "Download link",
        "save",
        save(linkURL, data.linkReferrerInfo),
      ]);
    }
  }
  if (context.onVideo && pipEnabled()) {
    choices.push([
      "Watch in Picture-in-Picture",
      "pip",
      () => togglePipForVideo(page, context.targetIdentifier),
    ]);
  }
  // Pictures and films a script put together are the page's alone.
  const hasMediaUrl = (onImage || video) && /^(https?|data):/.test(mediaURL);
  if (hasMediaUrl) {
    const what = onImage ? "image" : "media";
    choices.push(
      [`Open ${what} in new tab`, "image", () => openPage(mediaURL, "new")],
      [`Save ${what}`, "save", save(mediaURL, data.referrerInfo)]
    );
    if (!mediaURL.startsWith("data:")) {
      choices.push([`Copy ${what} link`, "copy", () => copy(mediaURL)]);
    }
  }
  const { MOZ_SOURCE_MOUSE } = MouseEvent;
  if (!choices.length && context.inputSource == MOZ_SOURCE_MOUSE) {
    const said = data.selectionInfo?.fullText?.trim();
    await offer(browser, {}, plainChoices(browser, context, said));
  } else if (choices.length) {
    const address = onLink ? linkURL : hasMediaUrl ? mediaURL : "";
    const header = address
      ? {
          title:
            (onLink && linkTextStr.trim()) ||
            nameInside(address) ||
            hostOf(address),
          text: address.startsWith("data:")
            ? ""
            : shortAddress(address).slice(0, 300),
        }
      : {};
    await offer(browser, header, choices);
  }
}

// Links for other apps, such as a telephone number.

const { nsContentDispatchChooser } = ChromeUtils.importESModule(
  "resource://gre/modules/ContentDispatchChooser.sys.mjs"
);

/** Firefox says nothing of links it knows no app for: have it know these. */
function knowAndroidLinks() {
  const service = Cc["@mozilla.org/uriloader/handler-service;1"].getService(
    Ci.nsIHandlerService
  );
  for (const scheme of ["intent", "market"]) {
    if (!opensOutside(scheme)) {
      const info = Cc["@mozilla.org/uriloader/external-protocol-service;1"]
        .getService(Ci.nsIExternalProtocolService)
        .getProtocolHandlerInfo(scheme);
      const app = Cc["@mozilla.org/uriloader/web-handler-app;1"].createInstance(
        Ci.nsIWebHandlerApp
      );
      app.name = "Android";
      app.uriTemplate = "https://play.google.com/store/search?q=%s";
      info.possibleApplicationHandlers.appendElement(app);
      service.store(info);
    }
  }
}

/** Android's own links have the page to go to where there is no such app. */
function insteadOf(uri) {
  const { spec } = uri;
  if (uri.schemeIs("market")) {
    return spec.replace(/^market:\/\//, "https://play.google.com/store/apps/");
  }
  if (!uri.schemeIs("intent")) {
    return null;
  }
  const [, address, extras] = spec.match(/^intent:(.*?)#Intent;(.*)$/) ?? [];
  const extra = name =>
    extras?.split(";").find(one => one.startsWith(`${name}=`))?.slice(name.length + 1);
  const page = decodeURIComponent(extra("S.browser_fallback_url") ?? "");
  const scheme = extra("scheme");
  return page || (scheme && `${scheme}:${address}`);
}

nsContentDispatchChooser.prototype.handleURI = async function (
  handler,
  uri,
  principal,
  browsingContext
) {
  const browser = browsingContext?.top.embedderElement ?? gBrowser.selectedBrowser;
  const instead = insteadOf(uri);
  if (instead) {
    uri = Services.io.newURI(instead);
    if (/^https?$/.test(uri.scheme)) {
      browser.loadURI(uri, { triggeringPrincipal: principal });
      return;
    }
  }
  if (!opensOutside(uri.scheme)) {
    notice(`No app opens ${uri.scheme} links`);
    return;
  }
  const { answer } = ask(browser, {
    title: siteOf(principal),
    text: "Open this link in another app?",
    buttons: ["Open", null],
  });
  if ((await answer)?.button === 0) {
    launch(uri.spec);
  }
};

function opensOutside(scheme) {
  return Cc["@mozilla.org/uriloader/external-protocol-service;1"]
    .getService(Ci.nsIExternalProtocolService)
    .externalProtocolHandlerExists(scheme);
}
