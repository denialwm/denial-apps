/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * What there is to know and to decide about the website of a tab: how it is
 * connected, what it may do, what it keeps, and what it gets of the camera, the
 * microphone and the screen just now.
 *
 * In:  {cmd: "site", tab} (shows that)
 * Out: {event: "sharing", tab, what} ("screen", "camera", "microphone", or null
 *      once it gets nothing any more)
 */

/* import-globals-from asks.js */
/* import-globals-from gbrowser.js */
/* import-globals-from lists.js */
/* import-globals-from window.js */

"use strict";

ChromeUtils.defineESModuleGetters(this, {
  SiteDataManager: "resource:///modules/SiteDataManager.sys.mjs",
  SitePermissions: "resource:///modules/SitePermissions.sys.mjs",
  webrtcUI: "resource:///modules/webrtcUI.sys.mjs",
});

/** What a website may do or not that is always shown: its name and icon. */
const OFTEN = new Map([
  ["geo", ["Location", "location"]],
  ["camera", ["Camera", "camera"]],
  ["microphone", ["Microphone", "microphone"]],
  ["screen", ["Screen sharing", "screen"]],
  ["desktop-notification", ["Notifications", "bell"]],
  ["autoplay-media", ["Autoplay", "speaker"]],
  ["popup", ["Pop-up windows", "window"]],
]);

/** Each state as it is now, and as a choice. */
function stateWords(id, state) {
  switch (state) {
    case SitePermissions.ALLOW:
      return ["Allowed", "Allow"];
    case SitePermissions.ALLOW_COOKIES_FOR_SESSION:
      return ["Until closing", "Allow until closing"];
    case SitePermissions.AUTOPLAY_BLOCKED_ALL:
      return ["Not allowed", "Don't allow"];
    case SitePermissions.BLOCK:
      return id == "autoplay-media"
        ? ["Without sound", "Only without sound"]
        : ["Not allowed", "Don't allow"];
    default:
      return ["Asks", "Always ask"];
  }
}

const reload = browser => () => browser.isConnected && browser.reload();

async function showSite(browser) {
  const principal = browser.contentPrincipal;
  const inUse = webrtcUI.getCombinedStateForBrowser(browser.browsingContext);
  const certificate = browser.securityUI?.secInfo?.serverCert;
  await offer(
    browser,
    { title: siteOf(principal) || hostOf(browser.currentURI.spec), text: connectionOf(browser) },
    [
      inUse.screen && [
        "Stop sharing the screen",
        "close",
        () => stopSharing(browser, "screen"),
      ],
      (inUse.camera || inUse.microphone) && [
        inUse.camera && inUse.microphone
          ? "Stop camera and mic"
          : `Stop the ${inUse.camera ? "camera" : "microphone"}`,
        "close",
        () => stopSharing(browser, "devices"),
      ],
      certificate && [
        "Certificate",
        "shield",
        () => showCertificate(browser),
        certificate.issuerOrganization || certificate.issuerCommonName,
      ],
      ...permissionsOf(principal, browser).map(({ id, label, icon, state }) => [
        label,
        icon,
        () => askPermission(browser, principal, id, label),
        stateWords(id, state)[0],
      ]),
      /^https?$/.test(principal?.scheme) && [
        "Delete its data",
        "delete",
        () => askToForget(browser, principal),
      ],
    ].filter(choice => choice)
  );
}

function connectionOf(browser) {
  const { currentURI, documentURI, securityUI } = browser;
  const listener = Ci.nsIWebProgressListener;
  const state = securityUI?.state ?? 0;
  if (/^about:(net|cert|https)/.test(documentURI?.spec)) {
    return "This page did not load";
  }
  if (!/^https?$/.test(currentURI.scheme)) {
    return "This page is not from the internet";
  }
  if (state & listener.STATE_CERT_USER_OVERRIDDEN) {
    return "You let this website show itself with a certificate that is not valid. It may be another one";
  }
  if (
    state & listener.STATE_IS_BROKEN ||
    state & listener.STATE_LOADED_MIXED_ACTIVE_CONTENT
  ) {
    return "Parts of this page are not secure. Others can see or change them";
  }
  if (browser.contentPrincipal.isLoopbackHost) {
    return "This page comes from this device";
  }
  return state & listener.STATE_IS_SECURE
    ? "The connection is secure"
    : "The connection is not secure. Others can read what you send";
}

function showCertificate(browser) {
  const chain = browser.securityUI?.secInfo?.succeededCertChain ?? [];
  const certificates = chain.map(
    one => `cert=${encodeURIComponent(one.getBase64DERString())}`
  );
  gBrowser.selectedTab = gBrowser.addTab(
    `about:certificate?${certificates.join("&")}`
  );
}

/** Those always shown, and what else was decided for the website. */
function permissionsOf(principal, browser) {
  if (!principal || !SitePermissions.isSupportedPrincipal(principal)) {
    return [];
  }
  const often = [...OFTEN].map(([id, [label, icon]]) => ({
    id,
    label,
    icon,
    state: SitePermissions.getForPrincipal(principal, id, browser).state,
  }));
  const others = SitePermissions.getAllPermissionDetailsForBrowser(browser)
    // A device by its number is one the page had a moment ago.
    .filter(({ id }) => !OFTEN.has(id) && !/^(camera|microphone)\^/.test(id))
    .filter(({ label }) => label)
    .map(({ id, label, state }) => ({ id, label, state, icon: "settings" }));
  return [...often, ...others];
}

async function askPermission(browser, principal, id, label) {
  const { state } = SitePermissions.getForPrincipal(principal, id, browser);
  const answer = await ask(browser, {
    title: label,
    text: siteOf(principal),
    options: SitePermissions.getAvailableStates(id).map(value => ({
      label: stateWords(id, value)[1],
      value,
    })),
    chosen: state,
  }).answer;
  const chosen = answer?.option;
  if (chosen === null || chosen === undefined || chosen == state) {
    return;
  }
  // Also what was decided for the tab alone.
  SitePermissions.removeFromPrincipal(principal, id, browser);
  if (chosen != SitePermissions.getDefault(id)) {
    SitePermissions.setForPrincipal(principal, id, chosen);
  }
  if (chosen != SitePermissions.ALLOW) {
    if (id == "screen") {
      stopSharing(browser, "screen");
    } else if (id == "camera" || id == "microphone") {
      stopSharing(browser, "devices");
    }
  }
  notice("The page may have to load again for this", "Reload", reload(browser));
}

async function askToForget(browser, principal) {
  // What a website keeps is of all its parts: of a.example.com and example.com.
  const site = SiteDataManager.getBaseDomainFromHost(principal.host);
  const answer = await ask(browser, {
    title: "Delete the data of this website?",
    text: site,
    buttons: ["Delete", null],
  }).answer;
  if (answer?.button === 0) {
    await SiteDataManager.remove(site);
    notice("The website's data is deleted", "Reload", reload(browser));
  }
}

/** Takes the "screen" back from a page, or the "devices". */
function stopSharing(browser, what) {
  // Otherwise it would have those again for a moment without asking.
  webrtcUI.forgetActivePermissionsFromBrowser(browser);
  for (const { browsingContext, topBrowsingContext, state } of webrtcUI._streams) {
    if (topBrowsingContext.embedderElement == browser) {
      browsingContext.currentWindowGlobal
        ?.getActor("WebRTC")
        .sendAsyncMessage(
          "webrtc:StopSharing",
          what == "screen" ? `screen:${state.windowId}` : state.windowId
        );
    }
  }
}

/** Says what a tab's page gets now, once that is something else. */
function saySharing(browser) {
  const { sharing } = webrtcUI.getCombinedStateForBrowser(browser.browsingContext);
  const what = sharing ?? null;
  if ((browser.denialSharing ?? null) !== what) {
    browser.denialSharing = what;
    control.send({ event: "sharing", tab: tabOf(browser), what });
  }
}

/** Something is shared, or no longer, in one of our windows. */
function sharingChanged() {
  for (const browser of tabs.values()) {
    saySharing(browser);
  }
}
