/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * Picture-in-Picture on computers: keeps tabs whose video is playing out in a
 * floating window alive while in the background, tells Denial's browser when a
 * tab has an eligible or active PiP video, and handles the keyboard shortcut
 * and toggle context menu.
 *
 * In:  {cmd: "pip", tab}
 * Out: {event: "pip", tab, available, active}
 */

/* import-globals-from lists.js */
/* import-globals-from shared.js */
/* import-globals-from window.js */

"use strict";

const PIP_ENABLED_PREF = "media.videocontrols.picture-in-picture.enabled";
const PIP_TOGGLE_POSITION_PREF =
  "media.videocontrols.picture-in-picture.video-toggle.position";
const PIP_WINDOW_TYPE = "Toolkit:PictureInPicture";

let pipModule = null;
let pipHooksInstalled = false;
/** Last {available, active} sent for each <browser>, to avoid noisy repeats. */
const pipReported = new WeakMap();

function pipEnabled() {
  return (
    !settings.has("phone") && Services.prefs.getBoolPref(PIP_ENABLED_PREF, false)
  );
}

/** Whether `browser` currently owns an open Picture-in-Picture window. */
function isInPip(browser) {
  return !!browser?.denialTab?.hasAttribute("pictureinpicture");
}

/** Syncs tab activity and reports PiP state when the tab attribute changes. */
function onPipAttributeChanged(browser) {
  if (!browser) {
    return;
  }
  if (!isInPip(browser) && pipModule?.isOriginatingBrowser(browser)) {
    pipModule.removePiPBrowserFromWeakMap(browser);
  }
  syncTabActivity(browser);
  reportPip(browser);
}

/** Keeps a tab's compositor layers and docShell alive while shown or in PiP. */
function syncTabActivity(browser) {
  if (!browser) {
    return;
  }
  const selected = tabOf(browser) === shown;
  const inPip = isInPip(browser);
  browser.preserveLayers(selected || inPip);
  browser.docShellIsActive = inPip || (selected && !document.hidden);
}

/** Tells Denial's browser whether a tab has an eligible or active PiP video. */
function reportPip(browser) {
  if (!browser || !control) {
    return;
  }
  const tab = tabOf(browser);
  if (tab === undefined) {
    return;
  }
  const active = isInPip(browser);
  let available = false;
  if (pipModule && pipEnabled()) {
    const { totalPipCount } = pipModule.getEligiblePipVideoCount(browser);
    available = totalPipCount > 0;
  }
  const prev = pipReported.get(browser);
  if (prev && prev.available === available && prev.active === active) {
    return;
  }
  pipReported.set(browser, { available, active });
  control.send({ event: "pip", tab, available, active });
}

/** Installs Picture-in-Picture hooks once on computers. */
function installPipHooks() {
  if (pipHooksInstalled || settings.has("phone")) {
    return;
  }
  pipHooksInstalled = true;
  const { PictureInPicture } = ChromeUtils.importESModule(
    "moz-src:///toolkit/components/pictureinpicture/PictureInPicture.sys.mjs"
  );
  pipModule = PictureInPicture;

  // Report video eligibility to Denial's address bar instead of Firefox's
  // hidden urlbar stub (which would otherwise invoke PageActions).
  PictureInPicture.updateUrlbarToggle = function (browser) {
    DenialHooks.of(browser)?.reportPip?.(browser);
  };

  // Private tabs live in private.xhtml inside our window's <browser class="place">,
  // whose browsingContext is not the top-level AppWindow.
  PictureInPicture.setOriginatingWindowActive = function (
    browsingContext,
    isActive
  ) {
    browsingContext.top.forceAppWindowActive = isActive;
  };

  // Right-clicking the hover PiP toggle opens our own context menu instead of
  // Firefox's XUL #pictureInPictureToggleContextMenu.
  PictureInPicture.openToggleContextMenu = function (win) {
    const browser = win?.gBrowser?.selectedBrowser;
    const target = DenialHooks.of(browser) ?? DenialHooks.current();
    target?.openPipToggleContextMenu?.(browser ?? target.gBrowser.selectedBrowser);
  };

  // Close floating PiP players owned by this window when it closes.
  window.addEventListener("unload", () => {
    for (const win of Services.wm.getEnumerator(PIP_WINDOW_TYPE)) {
      if (win.closed) {
        continue;
      }
      const owner = pipModule.weakWinToBrowser.get(win);
      if (!owner || DenialHooks.of(owner) == window) {
        win.close();
      }
    }
  });
}

function openPipToggleContextMenu(browser) {
  if (!pipModule || !browser) {
    return;
  }
  const position = Services.prefs.getStringPref(
    PIP_TOGGLE_POSITION_PREF,
    "right"
  );
  const moveLabel =
    position == "left"
      ? "Move Picture-in-Picture toggle to right"
      : "Move Picture-in-Picture toggle to left";
  offer(browser, {}, [
    [moveLabel, "pip", () => pipModule.moveToggle()],
    [
      "Hide Picture-in-Picture toggle",
      "block",
      () => pipModule.hideToggle(),
    ],
  ]).catch(console.error);
}

/** Closes any open Picture-in-Picture player belonging to `browser`. */
function closePipForBrowser(browser) {
  if (!pipModule || !browser) {
    return;
  }
  for (const win of Services.wm.getEnumerator(PIP_WINDOW_TYPE)) {
    if (!win.closed && pipModule.weakWinToBrowser.get(win) === browser) {
      if (typeof win.closeFromForeground == "function") {
        win.closeFromForeground();
      } else {
        pipModule.removePiPBrowserFromWeakMap(browser);
        pipModule.closePipWindow(win).catch(console.error);
      }
    }
  }
}

/** Opens Picture-in-Picture for a tab's video, or closes it if already open. */
async function togglePip(browser) {
  if (!pipEnabled() || !browser) {
    return;
  }
  installPipHooks();
  if (isInPip(browser)) {
    closePipForBrowser(browser);
    return;
  }
  let fallbackGlobal = null;
  for (const { windowGlobal, pipCount } of pipModule.windowGlobalPipCountGenerator(
    browser
  )) {
    if (pipCount === 1) {
      windowGlobal
        .getActor("PictureInPictureToggle")
        .sendAsyncMessage("PictureInPicture:UrlbarToggle", {});
      return;
    }
    if (pipCount > 0 && !fallbackGlobal) {
      fallbackGlobal = windowGlobal;
    }
  }
  const focused = Services.focus.focusedContentBrowsingContext;
  const targetGlobal =
    fallbackGlobal ??
    (focused?.top == browser.browsingContext
      ? focused.currentWindowGlobal
      : browser.browsingContext.currentWindowGlobal);
  targetGlobal
    ?.getActor("PictureInPictureLauncher")
    .sendAsyncMessage("PictureInPicture:KeyToggle");
}

/** Opens or closes Picture-in-Picture for the clicked video element. */
function togglePipForVideo(page, targetIdentifier) {
  if (!pipEnabled() || !page) {
    return;
  }
  installPipHooks();
  page.getActor("ContextMenu").sendAsyncMessage("ContextMenu:MediaCommand", {
    command: "pictureinpicture",
    targetIdentifier,
    handlingUserInput: true,
  });
}
