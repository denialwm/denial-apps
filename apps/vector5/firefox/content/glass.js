/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * What of the page is seen through frosted glass. A menu over the page is in
 * Denial's window, whose blur does not reach this one: the page is blurred
 * here, right under it, as it is drawn, so that what moves goes on moving.
 *
 * In: {cmd: "glass", name, pane: {x, y, width, height, radius, blur, shown}},
 *     without a pane once it is gone; {cmd: "press", x, y} (a right click there
 *     that Denial's window got)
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
  style.left = `${pane.x}px`;
  style.top = `${pane.y}px`;
  style.width = `${pane.width}px`;
  style.height = `${pane.height}px`;
  style.borderRadius = `${pane.radius}px`;
  style.backdropFilter = `blur(${pane.blur}px)`;
  style.opacity = pane.shown;
}

/** A right click at a point of the window, as one of the pointer's own. */
function press(x, y) {
  for (const [type, buttons] of [
    ["mousedown", 2],
    ["contextmenu", 2],
    ["mouseup", 0],
  ]) {
    window.synthesizeMouseEvent(
      type,
      x,
      y,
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
