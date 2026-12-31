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

let contentAreaUtilsLoaded = false;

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

/** Copies the picture the menu is for, which Firefox keeps in mind itself. */
function copyImage(page) {
  // Straight to the page: a finger held on a picture does not focus it, and
  // `edits` goes where the keyboard is.
  page.getActor("Controllers").doCommand("cmd_copyImage");
  notice("Copied");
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
  const hasLinkChoices = choices.length > 0;
  const mediaChoices = [];
  if (context.onVideo && pipEnabled()) {
    mediaChoices.push([
      "Watch in Picture-in-Picture",
      "pip",
      () => togglePipForVideo(page, context.targetIdentifier),
    ]);
  }
  // Pictures and films a script put together are the page's alone, and have no
  // address for others. A copy of the picture itself needs none.
  const hasMediaUrl = (onImage || video) && /^(https?|data):/.test(mediaURL);
  const what = onImage ? "image" : "media";
  if (hasMediaUrl) {
    mediaChoices.push(
      [`Open ${what} in new tab`, "image", () => openPage(mediaURL, "new")],
      [`Save ${what}`, "save", save(mediaURL, data.referrerInfo)]
    );
  }
  if (context.onLoadedImage) {
    mediaChoices.push(["Copy image", "copy", () => copyImage(page)]);
  }
  if (hasMediaUrl && !mediaURL.startsWith("data:")) {
    mediaChoices.push([`Copy ${what} link`, "copy", () => copy(mediaURL)]);
  }
  if (hasLinkChoices && mediaChoices.length) {
    choices.push("-");
  }
  choices.push(...mediaChoices);
  const { MOZ_SOURCE_MOUSE } = MouseEvent;
  const fromMouse = context.inputSource == MOZ_SOURCE_MOUSE;
  if (!choices.length && fromMouse) {
    const said = data.selectionInfo?.fullText?.trim();
    await offer(browser, {}, plainChoices(browser, context, said));
  } else if (choices.length) {
    const address = onLink ? linkURL : hasMediaUrl ? mediaURL : "";
    const header =
      !fromMouse && address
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

async function openOutside(browser, uri, principal) {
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
}

function opensOutside(scheme) {
  return Cc["@mozilla.org/uriloader/external-protocol-service;1"]
    .getService(Ci.nsIExternalProtocolService)
    .externalProtocolHandlerExists(scheme);
}
