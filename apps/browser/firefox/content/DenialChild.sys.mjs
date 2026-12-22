/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/** What DenialParent needs done inside a page, and knows from it. */
export class DenialChild extends JSWindowActorChild {
  #height = 0;

  handleEvent(event) {
    const { type, target } = event;
    const { contentWindow: page, document } = this;
    switch (type) {
      // Firefox gives a page the keyboard with the click, which is too late
      // for what only the focused page may do. A field that would bring the
      // keyboard up again waits for a finger on itself.
      case "pointerdown": {
        const { activeElement } = document;
        if (
          !document.hasFocus() &&
          (!activeElement || activeElement == document.body)
        ) {
          this.sendAsyncMessage("focus");
        }
        break;
      }
      // The finger that is held on one of these wants what can be done with
      // it, not the word under it, which Firefox selects unless the event is
      // prevented. ContextMenuChild leaves a prevented one alone.
      case "contextmenu":
        if (
          !event.defaultPrevented &&
          // A right click is for anything there is.
          event.inputSource != event.MOZ_SOURCE_MOUSE &&
          event.composedTarget.closest?.(
            "a[href], area[href], img, video, audio"
          )
        ) {
          this.manager.getActor("ContextMenu").handleEvent(event);
          event.preventDefault();
        }
        break;
      case "resize":
        if (target == page) {
          if (page.innerHeight < this.#height && this.browsingContext.top == this.browsingContext) {
            this.sendAsyncMessage("shrunk");
          }
          this.#height = page.innerHeight;
        }
        break;
    }
  }

  receiveMessage({ name }) {
    switch (name) {
      // What of the page is on screen, and how much larger than it is.
      case "seen": {
        const { pageLeft, pageTop, width, height, scale } =
          this.contentWindow.visualViewport;
        return { pageLeft, pageTop, width, height, scale };
      }
      // The keyboard is up: the field it is for has to be over it, and clear
      // of what a page keeps at its bottom.
      case "reveal": {
        const field = this.document?.activeElement;
        if (!field || field == this.document.body) {
          return undefined;
        }
        const { top, bottom } = field.getBoundingClientRect();
        const { innerHeight } = this.contentWindow;
        const inFrame = this.browsingContext.parent;
        // In one taller than the page Firefox follows the caret.
        if (inFrame || (bottom - top < innerHeight && bottom > innerHeight * 0.8)) {
          field.scrollIntoView({ block: "center", behavior: "smooth" });
        }
        break;
      }
    }
    return undefined;
  }
}
