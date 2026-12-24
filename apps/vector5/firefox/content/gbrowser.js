/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * The tabs as Firefox's own code and its extensions know them: `gBrowser`,
 * with an element for each tab, which is drawn nowhere. Only what that code
 * uses here is there.
 *
 * Out: {event: "front", tab} (it is to be shown), {event: "icon", tab, png}
 */

/* import-globals-from asks.js */
/* import-globals-from pip.js */
/* import-globals-from window.js */

"use strict";

window.gBrowser = new (class extends EventTarget {
  #followers = new Set();

  get tabContainer() {
    return document.getElementById("tabbrowser-tabs");
  }
  get tabs() {
    return [...this.tabContainer.children];
  }
  get visibleTabs() {
    return this.tabs;
  }
  get selectedTabs() {
    return this.selectedTab ? [this.selectedTab] : [];
  }
  /** The tab on screen, or the last that was. */
  get selectedTab() {
    const tab = tabs.get(shown ?? lastShown)?.denialTab;
    return (tab?.popupOf ?? tab)?.parentNode ? (tab.popupOf ?? tab) : null;
  }
  set selectedTab(tab) {
    control.send({ event: "front", tab: tab.number });
  }
  get selectedBrowser() {
    return this.selectedTab?.linkedBrowser;
  }
  get browsers() {
    return [...tabs.values()];
  }

  getTabForBrowser(browser) {
    const tab = browser?.denialTab;
    return tab && !tab.isPopup ? tab : null;
  }

  getBrowserForTab(tab) {
    return tab.linkedBrowser;
  }

  shouldActivateDocShell(browser) {
    return tabOf(browser) === shown && !document.hidden;
  }

  getTabDialogBox(browser) {
    return new DialogBox(browser);
  }

  addTab(url, { triggeringPrincipal, userContextId } = {}) {
    const browser = openTab(null, { userContextId });
    browser.fixupAndLoadURIString(url || "about:blank", {
      triggeringPrincipal:
        triggeringPrincipal ??
        Services.scriptSecurityManager.getSystemPrincipal(),
    });
    return browser.denialTab;
  }

  /** The popup of an extension's button, over the tab it is for. */
  openPopup(url) {
    const popupOf = this.selectedTab;
    const browser = openTab(popupOf?.number ?? null, { popupOf });
    browser.fixupAndLoadURIString(url, {
      triggeringPrincipal:
        Services.scriptSecurityManager.getSystemPrincipal(),
    });
    this.selectedTab = browser.denialTab;
  }

  removeTab({ number }) {
    removeTab(number);
    control.send({ event: "closed", tab: number });
  }

  removeTabs(tabs) {
    for (const tab of tabs) {
      this.removeTab(tab);
    }
  }

  loadURI(uri, options) {
    this.selectedBrowser.loadURI(uri, options);
  }

  addTabsProgressListener(listener) {
    this.#followers.add(listener);
  }

  removeTabsProgressListener(listener) {
    this.#followers.delete(listener);
  }

  /** Tells those listeners of what a tab's page does. */
  tell(name, browser, ...args) {
    if (this.getTabForBrowser(browser)) {
      for (const listener of this.#followers) {
        try {
          listener[name]?.(browser, ...args);
        } catch (error) {
          console.error(error);
        }
      }
    }
  }

  /** Hands on what DenialChild saw in a tab's page. */
  pageSays(browser, name, data) {
    control.send({ event: name, tab: tabOf(browser), ...data });
  }

  getIcon() {
    return null;
  }
  getSuccessor() {
    return null;
  }
  /** A site's icon, which LinkHandlerParent has already loaded. */
  setIcon({ number }, url) {
    sendIcon(number, url).catch(console.error);
  }
  setTabLabelForAuthPrompts() {}
  showTab() {}
  updateBrowserSharing() {}
})();

/** An icon's side: that of the largest place for it, on a dense screen. */
const ICON = 64;

/** A site's icon as a PNG in base64, whatever the site has. */
async function pngOf(url) {
  return (await pictureOf(url, ICON)).png;
}

/** That, and whether it is a shape of its own: its corners are empty. */
async function pictureOf(url, side) {
  const image = new Image();
  image.src = url;
  await image.decode();
  // Scaled before it is drawn: an SVG that states no size is drawn at half its
  // width otherwise.
  const icon = await createImageBitmap(image, {
    resizeWidth: side,
    resizeHeight: side,
    resizeQuality: "high",
  });
  const canvas = new OffscreenCanvas(side, side);
  const context = canvas.getContext("2d");
  context.drawImage(icon, 0, 0);
  const png = (await (await canvas.convertToBlob()).bytes()).toBase64();
  return { png, inset: context.getImageData(0, 0, 1, 1).data[3] < 250 };
}

async function sendIcon(tab, url) {
  control.send({ event: "icon", tab, png: await pngOf(url) });
}

class DenialTab extends MozXULElement {
  static get observedAttributes() {
    return ["pictureinpicture"];
  }

  // Extensions ask for these of every tab.
  attention = false;
  hidden = false;
  linkedPanel = "page";
  muted = false;
  openerTab = null;
  pinned = false;
  soundPlaying = false;
  undiscardable = false;
  lastAccessed = Date.now();

  attributeChangedCallback(name) {
    if (name == "pictureinpicture" && this.linkedBrowser) {
      onPipAttributeChanged(this.linkedBrowser);
    }
  }

  get index() {
    return gBrowser.tabs.indexOf(this);
  }
  get label() {
    return this.linkedBrowser.contentTitle;
  }
  get selected() {
    return gBrowser.selectedTab == this;
  }

  say(type, detail = {}) {
    if (!this.isPopup) {
      this.dispatchEvent(new CustomEvent(type, { bubbles: true, detail }));
    }
  }
}
customElements.define("denial-tab", DenialTab);

/** The element for a tab. */
function tabElement(number, browser, popupOf) {
  const tab = document.createXULElement("denial-tab");
  Object.assign(tab, {
    number,
    linkedBrowser: browser,
    permanentKey: {},
    isPopup: popupOf !== undefined,
    popupOf,
  });
  if (!tab.isPopup) {
    gBrowser.tabContainer.append(tab);
  }
  return tab;
}
