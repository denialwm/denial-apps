/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * How large pages are: by the keys, by the wheel with Control held, and kept
 * for each website, where Firefox's own window keeps it.
 *
 * In:  {cmd: "zoom", tab, value} (steps in or out, or 0 for none)
 * Out: {event: "zoom", tab, percent, asked} (`asked`: it was changed just now,
 *      and not found so)
 */

/* import-globals-from window.js */

"use strict";

const ZOOM = "browser.content.full-zoom";
const ZOOMS = [0.3, 0.5, 0.67, 0.8, 0.9, 1, 1.1, 1.2, 1.33, 1.5, 1.7, 2, 2.4, 3, 4, 5];
const ofSites = Cc["@mozilla.org/content-pref/service;1"].getService(
  Ci.nsIContentPrefService2
);

function setZoom(browser, zoomed, asked = false) {
  browser.fullZoom = zoomed;
  const percent = Math.round(zoomed * 100);
  control.send({ event: "zoom", tab: tabOf(browser), percent, asked });
}

/** Makes a page larger or smaller, by one of Firefox's own steps. */
function zoom(browser, by) {
  // An app stays as it is: its website has the size it has in the browser.
  if (!browser || window.denialApp) {
    return;
  }
  const now = browser.fullZoom;
  const next =
    by > 0
      ? ZOOMS.find(step => step > now + 0.01)
      : ZOOMS.findLast(step => step < now - 0.01);
  const zoomed = by ? (next ?? now) : 1;
  setZoom(browser, zoomed, true);
  if (!hasZoom(browser)) {
    return;
  }
  const { spec } = browser.currentURI;
  const context = browser.loadContext;
  if (zoomed == 1) {
    ofSites.removeByDomainAndName(spec, ZOOM, context);
  } else {
    ofSites.set(spec, ZOOM, zoomed, context);
  }
  // The website's other tabs.
  const site = ofSites.extractDomain(spec);
  for (const other of tabs.values()) {
    if (
      other != browser &&
      hasZoom(other) &&
      other.loadContext.usePrivateBrowsing == context.usePrivateBrowsing &&
      ofSites.extractDomain(other.currentURI.spec) == site
    ) {
      setZoom(other, zoomed);
    }
  }
}

/** Whether a page has its website's size: a PDF and a picture have their own. */
function hasZoom(browser) {
  return (
    browser.currentURI &&
    browser.currentURI.spec != "about:blank" &&
    !browser.isSyntheticDocument &&
    browser.contentPrincipal?.spec != "resource://pdf.js/web/viewer.html"
  );
}

/** Gives the page a tab has come to the size its website was left at. */
function restoreZoom(browser) {
  if (!hasZoom(browser)) {
    setZoom(browser, 1);
    return;
  }
  const { spec } = browser.currentURI;
  const context = browser.loadContext;
  const known = ofSites.getCachedByDomainAndName(spec, ZOOM, context);
  if (known) {
    setZoom(browser, known.value ?? 1);
    return;
  }
  let zoomed = 1;
  ofSites.getByDomainAndName(spec, ZOOM, context, {
    handleResult({ value }) {
      zoomed = value;
    },
    handleCompletion() {
      if (browser.isConnected && browser.currentURI.spec == spec) {
        setZoom(browser, zoomed);
      }
    },
    handleError: console.error,
  });
}
