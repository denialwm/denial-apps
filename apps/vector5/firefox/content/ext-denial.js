/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

"use strict";

/* global Window, windowTracker */

// Extensions see the windows of Denial's browser as a browser's windows. Their
// `gBrowser` (gbrowser.js) has what they ask of one. What they open goes to the
// browser's own before a web app's.

{
  const { DenialHooks } = ChromeUtils.importESModule(
    "chrome://denial/content/DenialHooks.sys.mjs"
  );
  const { isBrowserWindow } = windowTracker;
  const { topWindow, topNonPBWindow } = Object.getOwnPropertyDescriptors(
    Object.getPrototypeOf(Object.getPrototypeOf(windowTracker))
  );
  const ours = () => DenialHooks.main();
  const isOurs = window =>
    window.document.documentElement.getAttribute("windowtype") ==
    "navigator:denial";
  const { getTopNormalWindow } = windowTracker;

  // ext-browserAction.js comes when the first extension with a button does. The
  // button is drawn nowhere, and its popup opens as an overlay via ext-popup.js.
  let browserAction;
  Object.defineProperty(this, "browserAction", {
    configurable: true,
    enumerable: true,
    get: () => browserAction,
    set(type) {
      browserAction = type;
      const { openPopup, updateWindow } = type.prototype;
      type.prototype.updateWindow = function (window) {
        if (!isOurs(window)) {
          updateWindow.call(this, window);
        }
      };
      type.prototype.openPopup = async function (window, ...args) {
        if (!isOurs(window)) {
          await openPopup.call(this, window, ...args);
          return;
        }
        const url = this.action.getPopupUrl(window.gBrowser.selectedTab);
        if (url) {
          window.openExtensionPopup(this.extension, url, {
            browserStyle: this.browserStyle,
          });
        }
      };
    },
  });

  // ext-pageAction.js also uses a popup anchored to Firefox's urlbar; route it
  // into the same extension popup overlay.
  let pageAction;
  Object.defineProperty(this, "pageAction", {
    configurable: true,
    enumerable: true,
    get: () => pageAction,
    set(type) {
      pageAction = type;
      const { handleClick, updateButton } = type.prototype;
      type.prototype.updateButton = function (window) {
        if (!isOurs(window)) {
          updateButton.call(this, window);
        }
      };
      type.prototype.handleClick = async function (window, clickInfo) {
        if (!isOurs(window)) {
          await handleClick.call(this, window, clickInfo);
          return;
        }
        const tab = window.gBrowser.selectedTab;
        const url = this.action.triggerClickOrPopup(tab, clickInfo);
        if (url) {
          window.openExtensionPopup(this.extension, url, {
            browserStyle: this.browserStyle,
          });
        }
      };
    },
  });

  // ext-windows.js opens stock chrome://browser/content/browser.xhtml on
  // windows.create(); route popup windows into our overlay and normal windows
  // into tabs of our single browser window.
  let nextPopupWindowId = 100000;
  const popupCloseListeners = new Set();
  let windowsApi;
  Object.defineProperty(this, "windows", {
    configurable: true,
    enumerable: true,
    get: () => windowsApi,
    set(type) {
      windowsApi = type;
      const { getAPI, windowEventRegistrar } = type.prototype;
      type.prototype.windowEventRegistrar = function (event, listener) {
        const register = windowEventRegistrar.call(this, event, listener);
        if (event != "domwindowclosed") {
          return register;
        }
        return ({ fire }) => {
          const reg = register({ fire });
          const onPopupClosed = id => fire.async(id);
          popupCloseListeners.add(onPopupClosed);
          return {
            unregister() {
              popupCloseListeners.delete(onPopupClosed);
              reg.unregister();
            },
            convert(_fire) {
              fire = _fire;
              reg.convert(_fire);
            },
          };
        };
      };
      type.prototype.getAPI = function (context) {
        const api = getAPI.call(this, context);
        const origCreate = api.windows.create;
        const origGet = api.windows.get;
        const origUpdate = api.windows.update;
        const origRemove = api.windows.remove;
        const popupWindowFor = windowId =>
          [...DenialHooks.windows].find(w => w.getExtensionPopupInfo?.(windowId));
        api.windows.get = async (windowId, getInfo) => {
          const info = popupWindowFor(windowId)?.getExtensionPopupInfo?.(windowId);
          return info ?? origGet(windowId, getInfo);
        };
        api.windows.update = async (windowId, updateInfo) => {
          const info = popupWindowFor(windowId)?.updateExtensionPopup?.(
            windowId,
            updateInfo
          );
          return info ?? origUpdate(windowId, updateInfo);
        };
        api.windows.remove = async windowId => {
          const win = popupWindowFor(windowId);
          if (win) {
            win.closeExtensionPopup();
            return;
          }
          return origRemove(windowId);
        };
        api.windows.create = async createData => {
          const win = ours();
          if (!win) {
            return origCreate(createData);
          }
          const isPopup =
            createData.type !== null &&
            createData.type !== undefined &&
            createData.type != "normal";
          const rawUrls =
            createData.url == null
              ? []
              : Array.isArray(createData.url)
                ? createData.url
                : [createData.url];
          const urls = rawUrls.map(u => context.uri.resolve(u));
          for (const url of urls) {
            if (
              !context.checkLoadURL(url, { dontReportErrors: true }) &&
              !url.startsWith("moz-extension://")
            ) {
              throw new ExtensionUtils.ExtensionError(`Illegal URL: ${url}`);
            }
          }
          if (isPopup && urls.length) {
            const url = urls[0];
            const windowId = ++nextPopupWindowId;
            win.openExtensionPopup(context.extension, url, {
              width: createData.width,
              height: createData.height,
              allowScriptsToClose: createData.allowScriptsToClose !== false,
              principal: context.principal,
              windowId,
              windowType: createData.type,
              incognito: !!createData.incognito,
              onClose() {
                for (const listener of popupCloseListeners) {
                  listener(windowId);
                }
              },
            });
            return win.getExtensionPopupInfo(windowId);
          }
          for (const url of urls) {
            const tab = win.gBrowser.addTab(url, {
              triggeringPrincipal: context.principal,
            });
            if (createData.focused !== false) {
              win.gBrowser.selectedTab = tab;
            }
          }
          return context.extension.windowManager
            .getWrapper(win)
            .convert({ populate: true });
        };
        return api;
      };
    },
  });

  const activeTabDesc = Object.getOwnPropertyDescriptor(
    Window.prototype,
    "activeTab"
  );
  if (activeTabDesc?.get) {
    Object.defineProperty(Window.prototype, "activeTab", {
      configurable: true,
      get() {
        if (isOurs(this.window) && !this.window.gBrowser.selectedTab) {
          return null;
        }
        return activeTabDesc.get.call(this);
      },
    });
  }

  Object.defineProperties(windowTracker, {
    isBrowserWindow: {
      value(window) {
        return isOurs(window) || isBrowserWindow.call(this, window);
      },
    },
    topWindow: {
      get() {
        return ours() ?? topWindow.get.call(this);
      },
    },
    topNonPBWindow: {
      get() {
        return ours() ?? topNonPBWindow.get.call(this);
      },
    },
    getTopNormalWindow: {
      value(context) {
        return ours() ?? getTopNormalWindow.call(this, context);
      },
    },
  });
}
