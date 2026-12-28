/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * What there is once for all our windows: Firefox's own code, where that asks
 * the person something, passes it on to the window whose page it is, and the
 * last of them closes Firefox. It is not in a window's script, which would stop
 * with its window.
 */

const OURS = "chrome://denial/content/window.xhtml";
const TYPE = "navigator:denial";

ChromeUtils.registerWindowActor("Denial", {
  parent: { esModuleURI: "chrome://denial/content/DenialParent.sys.mjs" },
  child: {
    esModuleURI: "chrome://denial/content/DenialChild.sys.mjs",
    events: {
      // Firefox has none of these for its system group.
      pointerdown: { capture: true, passive: true },
      resize: { capture: true, mozSystemGroup: true },
      contextmenu: { mozSystemGroup: true },
      DOMContentLoaded: {},
      DOMHeadElementParsed: {},
    },
  },
  allFrames: true,
  messageManagerGroups: ["browsers"],
  safeForUntrustedWebProcess: true,
});

export const DenialHooks = {
  windows: new Set(),
  /** Those that have no script yet. */
  opening: 0,

  /** Opens one more window. `url` is as the first one's. */
  open(url) {
    if (!url.startsWith(`${OURS}?`)) {
      throw new Error(`${url} is no window of ours`);
    }
    this.opening++;
    Services.ww.openWindow(null, url, "_blank", "chrome,dialog=no,all", null);
  },

  opened(window) {
    this.opening = Math.max(0, this.opening - 1);
    this.windows.add(window);
    // Also one that Firefox closes itself.
    window.addEventListener("unload", () => this.windows.delete(window));
  },

  /** Denial's browser closed a window. */
  leave(window) {
    this.windows.delete(window);
    if (this.windows.size || this.opening) {
      window.close();
    } else {
      Services.startup.quit(Ci.nsIAppStartup.eForceQuit);
    }
  },

  /** The window whose socket has this name. */
  named(name) {
    return [...this.windows].find(({ document }) => document.title == name);
  },

  /** The window the person was in last. */
  current() {
    return Services.wm.getMostRecentWindow(TYPE);
  },

  /** The browser's own, for what is not a web app's. */
  main() {
    const current = this.current();
    return current?.denialApp
      ? ([...this.windows].findLast(({ denialApp }) => !denialApp) ?? current)
      : current;
  },

  /** Whose page is in `browser`. A private tab's is in a window inside ours. */
  of(browser) {
    const window = browser?.documentGlobal;
    const ours = window?.parent ?? window;
    return this.windows.has(ours) ? ours : null;
  },

  extensionsStarted: false,

  startExtensions() {
    if (this.extensionsStarted) {
      return;
    }
    this.extensionsStarted = true;
    const { ExtensionParent } = ChromeUtils.importESModule(
      "resource://gre/modules/ExtensionParent.sys.mjs"
    );
    // Those that are there already wait for a window to start in.
    ExtensionParent.browserPaintedPromise = Promise.resolve();
    Services.obs.notifyObservers(null, "extensions-late-startup");
  },

  installed: false,

  /** Deferred until the first window is there, for what it needs of Firefox. */
  install() {
    if (this.installed) {
      return;
    }
    this.installed = true;
    hookSelect();
    hookPicker();
    hookDevices();
    hookLogins();
    hookOffers();
    hookContextMenu();
    hookOtherApps();
  },
};

const pageOf = actor => actor.browsingContext?.top.embedderElement;

/** The list of a <select> (asks.js). */
function hookSelect() {
  const { SelectParentHelper } = ChromeUtils.importESModule(
    "moz-src:///toolkit/actors/SelectParent.sys.mjs"
  );
  Object.assign(SelectParentHelper, {
    populate(menulist, items, styles, chosen) {
      this.denialList = { items, chosen };
    },

    open(browser, menulist, rect, touched, actor) {
      DenialHooks.of(browser)?.openSelect(this, browser, actor);
    },

    hide() {
      this.denialQuestion?.cancel();
    },

    receiveMessage(browser, { name, data }) {
      if (name == "Forms:UpdateDropDown") {
        this.populate(null, data.options.options, null, data.selectedIndex);
        DenialHooks.of(browser)?.changeSelect(this);
      }
    },
  });
}

/** The date, the time and the color fields (asks.js). */
function hookPicker() {
  const { InputPickerParentCommon } = ChromeUtils.importESModule(
    "moz-src:///toolkit/actors/InputPickerParentCommon.sys.mjs"
  );
  const { prototype } = InputPickerParentCommon;
  prototype.showPicker = function (wanted) {
    if (this.browsingContext.canOpenModalPicker) {
      return DenialHooks.of(pageOf(this))?.openPicker(this, wanted);
    }
    return undefined;
  };
  prototype.close = function () {
    this.denialQuestion?.cancel();
  };
  // Its own asks for a panel before it would close one.
  const { receiveMessage } = prototype;
  prototype.receiveMessage = function (message) {
    if (message.name == "InputPicker:Close") {
      this.close();
      return;
    }
    receiveMessage.call(this, message);
  };
}

/** The camera, the microphone and the screen (asks.js, site.js). */
function hookDevices() {
  const { WebRTCParent } = ChromeUtils.importESModule(
    "resource:///actors/WebRTCParent.sys.mjs"
  );
  const { webrtcUI } = ChromeUtils.importESModule(
    "resource:///modules/webrtcUI.sys.mjs"
  );
  // Its own opens a window that says what is shared.
  webrtcUI.updateGlobalIndicator = () => {
    for (const window of DenialHooks.windows) {
      window.sharingChanged();
    }
  };
  const { receiveMessage } = WebRTCParent.prototype;
  WebRTCParent.prototype.receiveMessage = function (message) {
    const { name, data } = message;
    if (name == "webrtc:Request") {
      data.origin = this.manager.topWindowContext.documentPrincipal.origin;
      const window = DenialHooks.of(this.getBrowser());
      if (window) {
        window.askDevices(this, data).catch(error => {
          console.error(error);
          this.denyRequest(data);
        });
      } else {
        this.denyRequest(data);
      }
      return undefined;
    }
    if (name == "webrtc:CancelRequest") {
      for (const window of DenialHooks.windows) {
        window.cancelDevices(data);
      }
      return undefined;
    }
    return receiveMessage.call(this, message);
  };
}

/** Whether to keep a password (logins.js). */
function hookLogins() {
  const { LoginManagerPrompter } = ChromeUtils.importESModule(
    "resource://gre/modules/LoginManagerPrompter.sys.mjs"
  );
  const nobody = { dismiss() {} };
  LoginManagerPrompter.prototype.promptToSavePassword = (
    browser,
    login,
    dismissed = false,
    isSaved = false
  ) =>
    DenialHooks.of(browser)?.askToSave(
      browser,
      login,
      null,
      dismissed,
      isSaved
    ) ?? nobody;

  LoginManagerPrompter.prototype.promptToChangePassword = (
    browser,
    old,
    login,
    dismissed = false,
    isSaved = false
  ) =>
    DenialHooks.of(browser)?.askToSave(
      browser,
      login,
      old,
      dismissed,
      isSaved
    ) ?? nobody;
}

/**
 * What there is for a field, in place of the popup under it (logins.js).
 * Firefox looks for it again with every letter: only an empty field asks, and
 * once a page.
 */
function hookOffers() {
  const { AutoCompleteParent } = ChromeUtils.importESModule(
    "moz-src:///toolkit/actors/AutoCompleteParent.sys.mjs"
  );
  const { prototype } = AutoCompleteParent;
  const { receiveMessage } = prototype;
  prototype.receiveMessage = function (message) {
    if (message.name == "AutoComplete:StartSearch") {
      this.denialTyped = message.data.searchString;
      this.denialPassword = message.data.data.some(
        ({ options }) => options.hasBeenTypePassword
      );
      if (this.denialTyped) {
        this.denialQuestion?.cancel();
      }
    } else if (message.name == "AutoComplete:ClosePopup") {
      this.denialQuestion?.cancel();
    }
    return receiveMessage.call(this, message);
  };
  prototype.showPopupWithResults = function ({ results }) {
    return DenialHooks.of(pageOf(this))?.offerLogins(this, results);
  };
}

/** What a finger is held on, or a right click is on (tools.js). */
function hookContextMenu() {
  const { ContextMenuParent } = ChromeUtils.importESModule(
    "resource:///actors/ContextMenuParent.sys.mjs"
  );
  ContextMenuParent.prototype.receiveMessage = function ({ data }) {
    const browser = pageOf(this);
    const window = DenialHooks.of(browser);
    if (
      window?.gBrowser.selectedBrowser == browser ||
      window?.isExtensionPopupBrowser?.(browser)
    ) {
      window.held(browser, this.manager, data).catch(console.error);
    }
  };
}

/** Links for other apps (tools.js). */
function hookOtherApps() {
  const { nsContentDispatchChooser } = ChromeUtils.importESModule(
    "resource://gre/modules/ContentDispatchChooser.sys.mjs"
  );
  nsContentDispatchChooser.prototype.handleURI = async function (
    handler,
    uri,
    principal,
    browsingContext
  ) {
    const browser = browsingContext?.top.embedderElement;
    const window = DenialHooks.of(browser) ?? DenialHooks.current();
    await window?.openOutside(
      browser ?? window.gBrowser.selectedBrowser,
      uri,
      principal
    );
  };
}
