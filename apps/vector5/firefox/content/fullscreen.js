/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * A page's element that takes the whole screen, as DOMFullscreenParent asks
 * of its window: frames in other processes are told one after the other, from
 * the outermost to the one that asked.
 *
 * Out: {event: "fullscreen", on}
 * In:  {cmd: "leaveFullscreen"}
 */

/* import-globals-from window.js */

"use strict";

window.FullScreen = {
  enterDomFullscreen(browser, actor) {
    if (!document.fullscreenElement) {
      actor.requestOrigin = null;
      return;
    }
    const [target, remoteFrameBC] = this.next(actor, false);
    if (!target) {
      leaveFullscreen();
      return;
    }
    target.waitingForChildEnterFullscreen = true;
    target.sendAsyncMessage("DOMFullscreen:Entered", { remoteFrameBC });
    if (remoteFrameBC) {
      return;
    }
    if (gBrowser.selectedBrowser != browser) {
      leaveFullscreen();
      return;
    }
    document.documentElement.setAttribute("inDOMFullscreen", true);
  },

  /** Whether a page still has to say that it left. */
  cleanupDomFullscreen(actor) {
    const [target, remoteFrameBC] = this.next(actor, true);
    if (target) {
      target.waitingForChildExitFullscreen = true;
      target.sendAsyncMessage("DOMFullscreen:CleanUp", { remoteFrameBC });
    }
    if (!remoteFrameBC) {
      document.documentElement.removeAttribute("inDOMFullscreen");
    }
    return !!target;
  },

  /**
   * The actor to tell next: that of the closest frame around this one's in
   * another process, with the frame in it, or else the one that asked.
   */
  next(actor, cached) {
    const usable = one =>
      one && !one.hasBeenDestroyed() && !one.windowContext?.isInBFCache;
    for (let at = cached && actor.nextMsgRecipient; at; ) {
      if (usable(at[0]) && at[0].windowContext) {
        return at;
      }
      at = at[0].nextMsgRecipient;
    }
    if (actor.hasBeenDestroyed()) {
      return [null, null];
    }
    let child = actor.browsingContext;
    let { parent } = child;
    while (
      parent &&
      child.currentWindowGlobal &&
      child.currentWindowGlobal.osPid == parent.currentWindowGlobal?.osPid
    ) {
      child = parent;
      ({ parent } = child);
    }
    const around = parent?.currentWindowGlobal?.getActor("DOMFullscreen");
    if (around) {
      actor.nextMsgRecipient = [around, child];
    }
    const next = around ? [around, child] : [actor.requestOrigin, null];
    return usable(next[0]) ? next : [null, null];
  },
};

// Denial's browser says how to leave, as its pages have no other way out.
window.PointerlockFsWarning = { showFullScreen() {}, close() {} };

function leaveFullscreen() {
  // Not while the change that calls this is still going on.
  setTimeout(() => document.exitFullscreen().catch(() => {}));
}

document.addEventListener("fullscreenchange", () =>
  control.send({ event: "fullscreen", on: !!document.fullscreenElement })
);
