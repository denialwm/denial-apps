/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * What of the page is seen through frosted glass. A menu over the page is in
 * Denial's window, whose blur does not reach this one: the page is blurred
 * here, right under it, as it is drawn, so that what moves goes on moving.
 *
 * In: {cmd: "glass", name, pane: {x, y, width, height, radius, blur, dark,
 *     shadow, shadowY, shadowBlur, shown}},
 *     without a pane once it is gone; {cmd: "press", x, y} (a right click there
 *     that Denial's window got). All in the screen's pixels: Firefox rounds
 *     how many of them one of its own is, such as 1.1 to 1.09.
 */

"use strict";

const panes = new Map();

function setGlass(name, pane) {
  let glass = panes.get(name);
  if (!pane) {
    glass?.remove();
    panes.delete(name);
    return;
  }
  if (!glass) {
    glass = document.createElementNS("http://www.w3.org/1999/xhtml", "div");
    glass.className = "glass";
    document.documentElement.append(glass);
    panes.set(name, glass);
  }
  const { style } = glass;
  const own = pixels => `${pixels / window.devicePixelRatio}px`;
  style.left = own(pane.x);
  style.top = own(pane.y);
  style.width = own(pane.width);
  style.height = own(pane.height);
  style.borderRadius = own(pane.radius);
  const blur = `blur(${own(pane.blur)})`;
  style.backdropFilter =
    pane.dark === true
      ? `${blur} saturate(1.9) brightness(0.38)`
      : pane.dark === false
        ? `${blur} saturate(1.5) brightness(1.06)`
        : blur;
  if (pane.shadow) {
    const ambientAlpha = Math.min(1, pane.shadow * (pane.dark ? 2.2 : 1.6));
    const keyAlpha = Math.min(1, pane.shadow * (pane.dark ? 1.25 : 0.9));
    const ambientY = own(pane.shadowY * (pane.dark ? 2.5 : 1.8));
    const ambientBlur = own(pane.shadowBlur * (pane.dark ? 1.65 : 1.3));
    const keyY = own(pane.shadowY * 0.5);
    const keyBlur = own(pane.shadowBlur * 0.45);
    style.boxShadow =
      `0 ${ambientY} ${ambientBlur} rgba(0, 0, 0, ${ambientAlpha}), ` +
      `0 ${keyY} ${keyBlur} rgba(0, 0, 0, ${keyAlpha})`;
  } else {
    style.boxShadow = "";
  }
  style.opacity = pane.shown;
}

/** A right click at a point of the window, as one of the pointer's own. */
function press(x, y) {
  const scale = window.devicePixelRatio;
  for (const [type, buttons] of [
    ["mousedown", 2],
    ["contextmenu", 2],
    ["mouseup", 0],
  ]) {
    window.synthesizeMouseEvent(
      type,
      x / scale,
      y / scale,
      {
        button: 2,
        buttons,
        clickCount: type == "contextmenu" ? 0 : 1,
        inputSource: MouseEvent.MOZ_SOURCE_MOUSE,
      },
      { isDOMEventSynthesized: false }
    );
  }
}
