/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * Floating popups for WebExtensions (action, browserAction, pageAction and
 * popup windows) shown over the active page instead of opening a new tab.
 *
 * In:  {cmd: "closePopup"}
 * Out: {event: "popup", open}
 */

/* import-globals-from asks.js */
/* import-globals-from extensions.js */
/* import-globals-from window.js */

"use strict";

ChromeUtils.defineESModuleGetters(this, {
  ExtensionParent: "resource://gre/modules/ExtensionParent.sys.mjs",
});

const EXT_POPUP_MAX_WIDTH = 800;
const EXT_POPUP_MAX_HEIGHT = 600;
const EXT_POPUP_MIN_WIDTH = 160;
const EXT_POPUP_MIN_HEIGHT = 80;
const EXT_POPUP_DEFAULT_WIDTH = 360;
const EXT_POPUP_DEFAULT_HEIGHT = 480;
const EXT_POPUP_STYLESHEET = "chrome://browser/content/extension.css";
const EXT_POPUP_PANEL_STYLESHEET =
  "chrome://browser/content/extension-popup-panel.css";
const EXT_BROWSER_FRAME_SCRIPT =
  "chrome://extensions/content/ext-browser-content.js";

let extensionPopup = null;
let extensionPopupWired = false;

function isExtensionPopupBrowser(browser) {
  return !!browser && extensionPopup?.browser === browser;
}

function isExtensionPopupOpen(extensionId = null) {
  if (!extensionPopup) {
    return false;
  }
  return extensionId ? extensionPopup.extensionId === extensionId : true;
}

function extensionPopupLimits() {
  const isPhone = settings.has("phone");
  const maxWidth = Math.max(
    EXT_POPUP_MIN_WIDTH,
    Math.min(
      isPhone ? 440 : EXT_POPUP_MAX_WIDTH,
      (window.innerWidth || 800) - 24
    )
  );
  const maxHeight = Math.max(
    EXT_POPUP_MIN_HEIGHT,
    Math.min(
      isPhone ? 680 : EXT_POPUP_MAX_HEIGHT,
      (window.innerHeight || 600) - (isPhone ? 48 : 28)
    )
  );
  return { maxWidth, maxHeight };
}

function syncExtensionPopupBackdrop() {
  const popupOnly = !!extensionPopup && shown === null;
  document.documentElement.classList.toggle("popup-only", popupOnly);
}

function sizeExtensionPopup(popup, width, height) {
  if (!popup || popup !== extensionPopup) {
    return;
  }
  const { maxWidth, maxHeight } = extensionPopupLimits();
  const isPhone = settings.has("phone");
  const clampedWidth = isPhone
    ? maxWidth
    : Math.max(
        EXT_POPUP_MIN_WIDTH,
        Math.min(maxWidth, Math.ceil(width || popup.width || EXT_POPUP_DEFAULT_WIDTH))
      );
  const clampedHeight = Math.max(
    EXT_POPUP_MIN_HEIGHT,
    Math.min(maxHeight, Math.ceil(height || popup.height || EXT_POPUP_DEFAULT_HEIGHT))
  );
  popup.width = clampedWidth;
  popup.height = clampedHeight;
  popup.browser.style.width = `${clampedWidth}px`;
  popup.browser.style.minWidth = `${clampedWidth}px`;
  popup.browser.style.height = `${clampedHeight}px`;
  popup.browser.style.minHeight = `${clampedHeight}px`;
}

function revealExtensionPopup(popup) {
  if (!popup || popup !== extensionPopup || popup.revealed) {
    return;
  }
  popup.revealed = true;
  clearTimeout(popup.revealTimer);
  const card = document.getElementById("extension-popup-card");
  card?.classList.add("ready");
}

function wireExtensionPopupChrome() {
  if (extensionPopupWired) {
    return;
  }
  extensionPopupWired = true;
  const backdrop = document.getElementById("extension-popup-backdrop");
  backdrop?.addEventListener("pointerdown", event => {
    if (event.target === backdrop) {
      event.preventDefault();
      event.stopPropagation();
      closeExtensionPopup();
    }
  });
  window.addEventListener(
    "keydown",
    event => {
      if (event.key == "Escape" && extensionPopup) {
        event.preventDefault();
        event.stopPropagation();
        closeExtensionPopup();
      }
    },
    true
  );
  window.addEventListener("resize", () => {
    if (extensionPopup) {
      sizeExtensionPopup(
        extensionPopup,
        extensionPopup.width,
        extensionPopup.height
      );
    }
  });
}

/**
 * Opens an extension popup anchored over the current page (or transparently
 * over Home when no page is shown).
 */
function openExtensionPopup(extension, url, options = {}) {
  if (!url) {
    return null;
  }
  wireExtensionPopupChrome();
  closeExtensionPopup({ notify: false });

  const backdrop = document.getElementById("extension-popup-backdrop");
  const card = document.getElementById("extension-popup-card");
  const host = document.getElementById("extension-popup-host");
  if (!backdrop || !card || !host) {
    return null;
  }

  const isExtensionUrl = url.startsWith("moz-extension://");
  const isPhone = settings.has("phone");
  const explicitWidth = Number.isFinite(options.width) && options.width > 0
    ? options.width
    : null;
  const explicitHeight = Number.isFinite(options.height) && options.height > 0
    ? options.height
    : null;
  const fixedWidth = isPhone || explicitWidth !== null;

  const browser = document.createXULElement("browser");
  browser.setAttribute("type", "content");
  browser.setAttribute("disableglobalhistory", "true");
  browser.setAttribute("autocompletepopup", "offers");
  browser.setAttribute("constrainpopups", "false");
  browser.setAttribute("flex", "1");

  if (isExtensionUrl && extension) {
    browser.setAttribute("messagemanagergroup", "webext-browsers");
    browser.setAttribute("class", "webextension-popup-browser");
    browser.setAttribute("webextension-view-type", "popup");
    browser.setAttribute(
      "initialBrowsingContextGroupId",
      extension.policy.browsingContextGroupId
    );
    if (extension.remote) {
      browser.setAttribute("remote", "true");
      browser.setAttribute("remoteType", extension.remoteType);
      browser.setAttribute("maychangeremoteness", "true");
    }
  } else {
    browser.setAttribute("messagemanagergroup", "browsers");
    browser.setAttribute("remote", "true");
    browser.setAttribute("maychangeremoteness", "true");
    browser.setAttribute(
      "remoteType",
      ChromeUtils.predictRemoteTypeForURI(null, { window })
    );
  }

  const popup = {
    extension: extension ?? null,
    extensionId: extension?.id ?? null,
    windowId: options.windowId ?? null,
    windowType: options.windowType ?? "popup",
    incognito: !!options.incognito,
    onClose: options.onClose ?? null,
    forTab: shown ?? lastShown,
    browser,
    width: explicitWidth ?? EXT_POPUP_DEFAULT_WIDTH,
    height: explicitHeight ?? EXT_POPUP_DEFAULT_HEIGHT,
    revealed: false,
    revealTimer: 0,
    destroyed: false,
    close() {
      if (popup === extensionPopup) {
        closeExtensionPopup();
      }
    },
    receiveMessage({ name, data }) {
      if (popup.destroyed || popup !== extensionPopup) {
        return;
      }
      switch (name) {
        case "Extension:BrowserBackgroundChanged":
          card.style.backgroundColor = data?.background || "#fff";
          break;
        case "Extension:BrowserResized":
          sizeExtensionPopup(
            popup,
            explicitWidth ?? data.width,
            explicitHeight ?? data.height
          );
          if (
            explicitWidth ||
            explicitHeight ||
            data.width >= 40 ||
            data.height >= 40
          ) {
            revealExtensionPopup(popup);
          }
          break;
        case "Extension:BrowserContentLoaded":
          if (explicitWidth && explicitHeight) {
            revealExtensionPopup(popup);
          }
          window.promiseDocumentFlushed(() => {
            if (!popup.destroyed && popup === extensionPopup) {
              browser.messageManager?.sendAsyncMessage(
                "Extension:GrabFocus",
                {}
              );
            }
          });
          break;
      }
    },
  };

  extensionPopup = popup;
  extension?.callOnClose(popup);
  card.classList.remove("ready");
  card.style.backgroundColor = "#fff";
  backdrop.hidden = false;
  syncExtensionPopupBackdrop();

  const initFrame = () => {
    if (popup.destroyed || popup !== extensionPopup) {
      return;
    }
    if (isExtensionUrl && extension) {
      const mm = browser.messageManager;
      if (mm) {
        mm.addMessageListener("Extension:BrowserBackgroundChanged", popup);
        mm.addMessageListener("Extension:BrowserContentLoaded", popup);
        mm.addMessageListener("Extension:BrowserResized", popup);
        ExtensionParent.apiManager.emit("extension-browser-inserted", browser);
        const { maxWidth, maxHeight } = extensionPopupLimits();
        const stylesheets = [];
        if (options.browserStyle) {
          stylesheets.push(EXT_POPUP_STYLESHEET);
        }
        if (!fixedWidth) {
          stylesheets.push(EXT_POPUP_PANEL_STYLESHEET);
        }
        mm.loadFrameScript(EXT_BROWSER_FRAME_SCRIPT, false, true);
        mm.sendAsyncMessage("Extension:InitBrowser", {
          allowScriptsToClose: options.allowScriptsToClose !== false,
          blockParser: false,
          fixedWidth,
          maxWidth: explicitWidth ? Math.min(explicitWidth, maxWidth) : maxWidth,
          maxHeight: explicitHeight
            ? Math.min(explicitHeight, maxHeight)
            : maxHeight,
          stylesheets,
        });
      }
    }
  };

  browser.addEventListener("DOMWindowClose", event => {
    event.preventDefault();
    if (popup === extensionPopup) {
      closeExtensionPopup();
    }
  });
  browser.addEventListener("oop-browser-crashed", event => {
    if (event.isTopFrame && popup === extensionPopup) {
      closeExtensionPopup();
    }
  });
  browser.addEventListener("DidChangeBrowserRemoteness", initFrame);

  const remote = browser.getAttribute("remote") == "true";
  const ready = remote
    ? new Promise(resolve =>
        browser.addEventListener("XULFrameLoaderCreated", resolve, {
          once: true,
        })
      )
    : Promise.resolve();

  host.replaceChildren(browser);
  if (!remote) {
    void browser.contentWindow;
  }
  sizeExtensionPopup(popup, popup.width, popup.height);
  browser.preserveLayers(true);
  browser.docShellIsActive = !document.hidden;

  // Never stay invisible if a popup page does not trigger a resize event.
  popup.revealTimer = setTimeout(() => revealExtensionPopup(popup), 180);

  ready.then(() => {
    if (popup.destroyed || popup !== extensionPopup) {
      return;
    }
    initFrame();
    const triggeringPrincipal =
      options.principal ??
      (isExtensionUrl && extension
        ? extension.principal
        : Services.scriptSecurityManager.getSystemPrincipal());
    browser.fixupAndLoadURIString(url, { triggeringPrincipal });
    if (!isExtensionUrl) {
      revealExtensionPopup(popup);
    }
  });

  control?.send({ event: "popup", open: true });
  return popup;
}

/** Closes the open extension popup, if any. */
function closeExtensionPopup({ notify = true } = {}) {
  const popup = extensionPopup;
  if (!popup) {
    return;
  }
  extensionPopup = null;
  popup.destroyed = true;
  clearTimeout(popup.revealTimer);
  popup.extension?.forgetOnClose(popup);

  const { browser } = popup;
  dropAsks(browser);
  const mm = browser.messageManager;
  if (mm) {
    mm.removeMessageListener("Extension:BrowserBackgroundChanged", popup);
    mm.removeMessageListener("Extension:BrowserContentLoaded", popup);
    mm.removeMessageListener("Extension:BrowserResized", popup);
  }
  browser.remove();

  const backdrop = document.getElementById("extension-popup-backdrop");
  const card = document.getElementById("extension-popup-card");
  card?.classList.remove("ready");
  if (backdrop) {
    backdrop.hidden = true;
  }
  syncExtensionPopupBackdrop();

  popup.onClose?.();

  if (notify) {
    control?.send({ event: "popup", open: false });
  }
}

function getExtensionPopupInfo(windowId) {
  if (!extensionPopup || extensionPopup.windowId !== windowId) {
    return null;
  }
  return {
    id: extensionPopup.windowId,
    focused: true,
    top: 0,
    left: 0,
    width: extensionPopup.width,
    height: extensionPopup.height,
    incognito: extensionPopup.incognito,
    type: extensionPopup.windowType,
    state: "normal",
    alwaysOnTop: false,
    tabs: [],
  };
}

function updateExtensionPopup(windowId, { width, height } = {}) {
  if (!extensionPopup || extensionPopup.windowId !== windowId) {
    return null;
  }
  if (Number.isFinite(width) || Number.isFinite(height)) {
    sizeExtensionPopup(
      extensionPopup,
      Number.isFinite(width) ? width : extensionPopup.width,
      Number.isFinite(height) ? height : extensionPopup.height
    );
  }
  return getExtensionPopupInfo(windowId);
}

window.openExtensionPopup = openExtensionPopup;
window.closeExtensionPopup = closeExtensionPopup;
window.isExtensionPopupOpen = isExtensionPopupOpen;
window.isExtensionPopupBrowser = isExtensionPopupBrowser;
window.getExtensionPopupInfo = getExtensionPopupInfo;
window.updateExtensionPopup = updateExtensionPopup;
