/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

"use strict";

/* global windowTracker */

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
  // button is drawn nowhere, and its popup opens as extensions.js has it.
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
          window.gBrowser.openPopup(url);
        }
      };
    },
  });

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
