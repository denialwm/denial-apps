/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/** What this window is, and what the other scripts share. It comes first. */

"use strict";

const { DenialHooks } = ChromeUtils.importESModule(
  "chrome://denial/content/DenialHooks.sys.mjs"
);

const settings = new URLSearchParams(location.search);

/** Where the web app starts whose window this is, or null. */
window.denialApp = settings.get("app");
document.title = PathUtils.filename(settings.get("control"));
DenialHooks.opened(window);

/** Has `heard` called on Firefox's `topic` for as long as the window is there. */
function follow(topic, heard) {
  Services.obs.addObserver(heard, topic);
  window.addEventListener("unload", () =>
    Services.obs.removeObserver(heard, topic)
  );
}
