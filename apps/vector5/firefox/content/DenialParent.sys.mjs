/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

export class DenialParent extends JSWindowActorParent {
  receiveMessage({ name, data }) {
    const browser = this.browsingContext?.top.embedderElement;
    if (browser?.documentGlobal.gBrowser?.selectedBrowser != browser) {
      return;
    }
    switch (name) {
      case "focus":
        browser.focus();
        break;
      case "scrolled":
      case "grown":
        browser.documentGlobal.gBrowser.pageSays(browser, name, data);
        break;
      // A field in a frame may be in another process than the page.
      case "shrunk":
        Services.focus.focusedContentBrowsingContext?.currentWindowGlobal
          ?.getActor("Denial")
          .sendAsyncMessage("reveal");
        break;
    }
  }
}
