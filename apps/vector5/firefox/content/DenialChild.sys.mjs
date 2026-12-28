/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/** How far a page is scrolled before the bar goes or comes, and how much of its
 * height only a keyboard takes: the bar takes less. */
const TURN = 24;
const KEYBOARD = 100;
/** How long a page takes to stay where it is after its height changed. */
const SETTLES = 150;

const FIXED_SIZE = ",user-scalable=no";

/** What DenialParent needs done inside a page, and knows from it. */
export class DenialChild extends JSWindowActorChild {
  #height = 0;
  /** The box a finger scrolls, how far down it was, and how far it went since
   * it last turned. */
  #box = null;
  #top = 0;
  #run = 0;
  /** This page is followed as it scrolls; what the finger did was said. */
  #followed = false;
  #said = false;
  /** The bar is away, as far as this page had it go. */
  #away = false;
  /** Until then the page moves because its height changed. */
  #settles = 0;

  /** An app's page that is made for a phone stays at its size, as many ask for
   * themselves. One that is not is too small to read without two fingers. */
  #fixSize() {
    const { browsingContext, document } = this;
    if (
      browsingContext.top != browsingContext ||
      browsingContext.displayMode != "standalone"
    ) {
      return;
    }
    // The last one counts, and the last of its words.
    const viewport = [
      ...document.querySelectorAll("meta[name=viewport i][content]"),
    ].at(-1);
    if (viewport && !viewport.content.endsWith(FIXED_SIZE)) {
      viewport.content += FIXED_SIZE;
    }
  }

  /** A finger is on the page. */
  #finger() {
    const { contentWindow: page, document } = this;
    if (!this.#followed) {
      this.#followed = true;
      const how = { capture: true, passive: true, mozSystemGroup: true };
      page.addEventListener("scroll", this, how);
    }
    this.#run = 0;
    this.#said = false;
    if (!this.#box?.isConnected) {
      this.#box = document.scrollingElement;
      this.#top = this.#box?.scrollTop ?? 0;
    }
    // What the bar went away for is gone, and nothing would bring it back.
    if (this.#away && !(this.#box?.scrollHeight > this.#box?.clientHeight)) {
      this.#say(false);
    }
  }

  /** Says once which way a finger scrolls the page: the bar goes away as it
   * goes on, and comes back as it goes back. */
  #scrolled(target) {
    const { contentWindow: page, document } = this;
    const box = target == document ? document.scrollingElement : target;
    // A row of pictures or a field that scrolls is not the page.
    if (
      !box ||
      (target != document &&
        box != this.#box &&
        box.clientHeight < page.innerHeight / 2)
    ) {
      return;
    }
    const top = box.scrollTop;
    const by = top - this.#top;
    const other = box != this.#box;
    this.#box = box;
    this.#top = top;
    if (other || !by || Date.now() < this.#settles) {
      return;
    }
    if (by * this.#run < 0) {
      this.#run = 0;
      this.#said = false;
    }
    this.#run += by;
    if (this.#said) {
      return;
    }
    const away = this.#run > 0;
    if (Math.abs(this.#run) <= TURN && (away || top > 0)) {
      return;
    }
    // One that would not scroll any more without the bar keeps it.
    if (away && box.scrollHeight - box.clientHeight < KEYBOARD) {
      return;
    }
    this.#said = true;
    this.#say(away);
  }

  #say(away) {
    this.#away = away;
    this.sendAsyncMessage("scrolled", { away });
  }

  handleEvent(event) {
    const { type, target } = event;
    const { contentWindow: page, document } = this;
    switch (type) {
      case "DOMHeadElementParsed":
      case "DOMContentLoaded":
        this.#fixSize();
        break;
      case "scroll":
        this.#scrolled(target);
        break;
      // Firefox gives a page the keyboard with the click, which is too late
      // for what only the focused page may do. A field that would bring the
      // keyboard up again waits for a finger on itself.
      case "pointerdown": {
        if (
          event.inputSource == event.MOZ_SOURCE_TOUCH &&
          this.browsingContext.top == this.browsingContext
        ) {
          this.#finger();
        }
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
          const { innerHeight } = page;
          const grew = innerHeight - this.#height;
          this.#height = innerHeight;
          this.#settles = Date.now() + SETTLES;
          if (this.browsingContext.top == this.browsingContext) {
            if (grew < -KEYBOARD) {
              this.sendAsyncMessage("shrunk");
            } else if (grew > 0) {
              // This frame draws it.
              page.requestAnimationFrame(() => this.sendAsyncMessage("grown"));
            }
          }
        }
        break;
    }
  }

  receiveMessage({ name }) {
    switch (name) {
      case "fixSize":
        this.#fixSize();
        break;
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
