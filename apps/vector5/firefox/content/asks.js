/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * What a page or Firefox itself asks the person: Denial's browser shows it,
 * and answers. Firefox's own code finds here what it uses of its window: page
 * dialogs `DialogBox`, permissions `PopupNotifications`. The
 * lists of <select> and the choice of a camera are answered in place of the
 * popups that code would build: DenialHooks.sys.mjs passes those on.
 *
 * Out: {event: "ask", id, tab, title, text, options, chosen, fields, check,
 *       buttons}, again with the same id when it changes, {event: "unask", id}
 *      options: [{label, value, icon, heading, disabled}]; without buttons, a tap on
 *      one is the answer. fields: [{label, value, secret}]. check: {label, on}.
 *      buttons: labels, the one that agrees first; null is OK or Cancel.
 *      pick: {value, date, time, min, max, months, weekdays, first}, a day, a
 *      time or, with neither, a color: the first of the answer's fields.
 *      inField: it is for the field that is typed in, which keeps the keyboard.
 * In:  {cmd: "answer", id, button, option, fields, check}; button and option
 *      are null when the person turned away.
 */

/* import-globals-from site.js */
/* import-globals-from window.js */

"use strict";

const asks = new Map();
let asked = 0;

/**
 * Asks something of the person at `browser`'s tab, or wherever they are if it
 * is null. `answer` resolves to what they said, or to null when nobody is left to ask.
 */
function ask(browser, question) {
  const id = ++asked;
  const say = changed =>
    control.send({ event: "ask", id, tab: tabOf(browser) ?? null, ...changed });
  const { promise, resolve } = Promise.withResolvers();
  asks.set(id, { browser, resolve });
  say(question);
  return {
    answer: promise,
    change: say,
    cancel() {
      if (asks.delete(id)) {
        control.send({ event: "unask", id });
        resolve(null);
      }
    },
  };
}

function answered({ id, ...answer }) {
  const at = asks.get(id);
  asks.delete(id);
  at?.resolve(answer);
}

/** A tab is closed: nobody answers what it asked. */
function dropAsks(browser) {
  for (const [id, at] of asks) {
    if (at.browser == browser) {
      asks.delete(id);
      control.send({ event: "unask", id });
      at.resolve(null);
    }
  }
}

/** Whose page it is, as the person knows it. */
function siteOf(principal) {
  try {
    return principal.isNullPrincipal
      ? ""
      : principal.addonPolicy?.name || principal.URI.displayHostPort;
  } catch {
    return "";
  }
}

/** A label without the mark of its access key. */
function plainLabel(label) {
  return label
    ?.replace(/ *\(&[^&]\)(:?)$/, "$1")
    .replace(/&(&?)/g, "$1");
}

// Page dialogs, sign-ins and Firefox's own questions about a tab.

const DIALOG_BUTTONS = { alert: 1, confirmEx: 0, select: 2 };

class DialogBox {
  constructor(browser) {
    this.browser = browser;
  }

  open(uri, { modalType }, bag) {
    const args = {};
    for (const { name, value } of bag.enumerator) {
      args[name] = value;
    }
    const type = args.promptType;
    let count = DIALOG_BUTTONS[type] ?? 2;
    const labels = [0, 1, 2, 3].map(at => plainLabel(args[`button${at}Label`]));
    if (type == "confirmEx") {
      count = labels.findLastIndex(label => label) + 1;
    }
    const secret = { label: "Password", value: args.pass ?? "", secret: true };
    const fields = {
      prompt: [{ label: "", value: args.value ?? "" }],
      promptUserAndPass: [{ label: "Username", value: args.user ?? "" }, secret],
      promptPassword: [secret],
    }[type];
    const isPages = modalType == Services.prompt.MODAL_TYPE_CONTENT;
    const question = ask(this.browser, {
      title: isPages
        ? siteOf(args.promptPrincipal)
        : (args.channel?.URI.displayHostPort ?? args.title),
      text: args.text?.slice(0, 10000),
      options: args.list?.map((label, value) => ({ label, value })),
      chosen: args.list && 0,
      fields,
      check: args.checkLabel && {
        label: plainLabel(args.checkLabel),
        on: !!args.checked,
      },
      buttons: Array.from({ length: count }, (_, at) => labels[at] ?? null),
    });
    const closedPromise = question.answer.then(answer => {
      const button = answer?.button ?? 1;
      const said = { ok: button == 0, buttonNumClicked: button };
      if (!answer) {
        said.promptAborted = true;
      } else if (said.ok) {
        const [first, second] = answer.fields ?? [];
        Object.assign(
          said,
          {
            prompt: { value: first },
            promptUserAndPass: { user: first, pass: second },
            promptPassword: { pass: first },
            select: { selected: answer.option },
          }[type]
        );
      }
      if (answer && args.checkLabel) {
        said.checked = answer.check;
      }
      for (const [name, value] of Object.entries(said)) {
        bag.setProperty(name, value);
      }
    });
    return { dialog: { abort: () => question.cancel() }, closedPromise };
  }
}

// Permissions, and what else Firefox asks beside a page's address.

window.gReduceMotion = true;

window.PopupNotifications = {
  open: new Set(),

  /** A page goes to another window: what it asks is turned away with its tab. */
  _swapBrowserNotifications() {},

  show(browser, id, message, anchor, mainAction, secondaryActions, options) {
    this.getNotification(id, browser)?.remove();
    const notification = {
      id,
      browser,
      message,
      mainAction,
      secondaryActions: secondaryActions ?? [],
      options: options ?? {},
      anchorElement: null,
      owner: this,
      dismissed: !!options?.dismissed,
      say(topic, ...more) {
        return this.options.eventCallback?.call(this, topic, ...more);
      },
      remove(turnedAway = false) {
        if (PopupNotifications.open.delete(this)) {
          this.question?.cancel();
          this.say("removed", undefined, turnedAway);
        }
      },
    };
    this.open.add(notification);
    // What Firefox would only put an icon up for is not worth a question.
    if (!notification.dismissed && !notification.say("showing")) {
      this.ask(notification);
    }
    return notification;
  },

  async ask(notification) {
    const { browser, message, mainAction, secondaryActions, options } =
      notification;
    const names = [options.name, options.secondName];
    const text = message
      .replace("<>", names[0] ?? "")
      .replace("{}", names[1] ?? "");
    const actions = [mainAction, ...secondaryActions].filter(action => action);
    const { checkbox } = options;
    notification.question = ask(browser, {
      title: options.displayURI?.asciiHost ? options.displayURI.displayHostPort : "",
      text,
      check: checkbox?.show !== false && checkbox?.label && {
        label: checkbox.label,
        on: !!checkbox.checked,
      },
      buttons: actions.map(action => action.label),
    });
    notification.say("shown");
    const answer = await notification.question.answer;
    const action = actions[answer?.button];
    if (!action) {
      notification.remove(true);
      return;
    }
    action.callback?.({ checkboxChecked: !!answer.check, source: "button" });
    notification.remove();
  },

  getNotification(id, browser = gBrowser.selectedBrowser) {
    const at = [...this.open].filter(one => one.browser == browser);
    return Array.isArray(id)
      ? at.filter(one => id.includes(one.id))
      : (at.find(one => one.id == id) ?? null);
  },

  remove(notifications, turnedAway = false) {
    for (const one of [notifications].flat()) {
      one?.remove(turnedAway);
    }
  },

  /** A tab went to another page. */
  locationChange(browser) {
    for (const one of [...this.open]) {
      if (one.browser == browser && !one.options.persistWhileVisible) {
        one.remove(true);
      }
    }
  },
};

// The list of a <select>.

/** What `SelectParentHelper` was told of the list it is to open. */
const selectList = ({ denialList: { items, chosen } }) => ({
  options: selectOptions(items),
  chosen,
});

async function openSelect(helper, browser, actor) {
  helper.denialQuestion?.cancel();
  const question = ask(browser, selectList(helper));
  helper.denialQuestion = question;
  const answer = await question.answer;
  if (helper.denialQuestion == question) {
    helper.denialQuestion = null;
  }
  try {
    if (typeof answer?.option == "number") {
      actor.sendAsyncMessage("Forms:SelectDropDownItem", {
        value: answer.option,
        closedWithEnter: false,
      });
    }
    actor.sendAsyncMessage("Forms:DismissedDropDown", {});
  } catch {
    // The page is gone.
  }
}

function changeSelect(helper) {
  helper.denialQuestion?.change(selectList(helper));
}

function selectOptions(items, disabled = false) {
  return items
    .filter(item => !item.isHR && item.display != "none")
    .flatMap(item => {
      const option = {
        label: item.textContent,
        value: item.index,
        heading: item.isOptGroup,
        disabled: disabled || item.disabled,
      };
      return [option, ...selectOptions(item.children, option.disabled)];
    });
}

// The date, the time and the color fields.

const two = number => String(number).padStart(2, "0");

/** What a date or time field has, or now, as <input> writes it. */
function dateValue(value, date, time) {
  const now = new Date();
  const {
    year = now.getFullYear(),
    month = now.getMonth() + 1,
    day = now.getDate(),
    hour = now.getHours(),
    minute = now.getMinutes(),
  } = typeof value == "object" ? value : {};
  const parts = [];
  if (date) {
    parts.push(`${String(year).padStart(4, "0")}-${two(month)}-${two(day)}`);
  }
  if (time) {
    parts.push(`${two(hour)}:${two(minute)}`);
  }
  return parts.join("T");
}

function dateNames() {
  const { firstDayOfWeek } = Services.intl.getCalendarInfo(
    Services.locale.appLocaleAsBCP47
  );
  const first = firstDayOfWeek % 7;
  const name = (options, ...at) =>
    new Date(...at).toLocaleDateString(undefined, options);
  return {
    first,
    months: Array.from({ length: 12 }, (_, at) =>
      name({ month: "long" }, 2023, at, 1)
    ),
    // The first of January 2023 was a Sunday.
    weekdays: Array.from({ length: 7 }, (_, at) =>
      name({ weekday: "short" }, 2023, 0, 1 + first + at)
    ),
  };
}

const dayOf = time =>
  Number.isFinite(time) ? new Date(time).toISOString().slice(0, 10) : null;

function pickedValue(text, date, time) {
  if (!date && !time) {
    const parts = [1, 3, 5].map(at => parseInt(text.slice(at, at + 2), 16) / 255);
    return { rgb: [...parts, 1] };
  }
  const [day, clock] = date ? text.split("T") : [null, text];
  const value = {};
  if (date) {
    [value.year, value.month, value.day] = day.split("-").map(Number);
  }
  if (time) {
    [value.hour, value.minute] = clock.split(":").map(Number);
  }
  return value;
}

async function openPicker(actor, { type, detail }) {
  const isColor = type == "color";
  const date = !isColor && type != "time";
  const time = !isColor && type != "date";
  let pick;
  if (isColor) {
    const { component1, component2, component3 } = detail.value;
    const hex = [component1, component2, component3].map(part =>
      Math.round(Math.min(Math.max(part, 0), 1) * 255)
        .toString(16)
        .padStart(2, "0")
    );
    pick = { value: `#${hex.join("")}` };
  } else {
    pick = {
      value: dateValue(detail.value, date, time),
      date,
      time,
      min: date ? dayOf(detail.min) : null,
      max: date ? dayOf(detail.max) : null,
      ...dateNames(),
    };
  }
  actor.denialQuestion?.cancel();
  const question = ask(actor.browsingContext.top.embedderElement, {
    pick,
    inField: true,
    buttons: ["Set", isColor ? null : "Clear"],
  });
  actor.denialQuestion = question;
  const answer = await question.answer;
  if (actor.denialQuestion != question) {
    return;
  }
  actor.denialQuestion = null;
  try {
    if (answer?.button === 0) {
      actor.sendAsyncMessage(
        "InputPicker:ValueChanged",
        pickedValue(answer.fields[0], date, time)
      );
    } else if (answer?.button === 1 && !isColor) {
      actor.sendAsyncMessage("InputPicker:ValueChanged", null);
    }
    actor.sendAsyncMessage("InputPicker:Closed", {});
  } catch {
    // The page is gone.
  }
}

// The camera, the microphone and the screen.

const devicesAsked = new Map();

function cancelDevices(callID) {
  devicesAsked.get(callID)?.cancel();
}

async function askDevices(actor, request) {
  const browser = actor.getBrowser();
  const principal =
    Services.scriptSecurityManager.createContentPrincipalFromOrigin(
      request.origin
    );
  // What is of the screen comes in place of the cameras.
  const { audioInputDevices: microphones, videoInputDevices: cameras } = request;
  const isScreen = request.sharingScreen;
  const kinds = [
    cameras.length && (isScreen ? "screen" : "camera"),
    microphones.length && "microphone",
  ];
  const wanted = kinds.filter(kind => kind);
  const state = kind =>
    SitePermissions.getForPrincipal(principal, kind, browser).state;
  // Neither a tab's sound nor a choice of speakers is offered.
  if (
    !browser ||
    !wanted.length ||
    request.sharingAudio ||
    wanted.some(kind => state(kind) == SitePermissions.BLOCK)
  ) {
    actor.denyRequest(request);
    return;
  }
  if (actor.checkRequestAllowed(request, principal, browser)) {
    return;
  }
  const words = new Localization(["browser/webrtcIndicator.ftl"], true);
  const site = siteOf(principal);
  // Where the system asks what to share, this only says who wants to know.
  const portal = isScreen
    ? cameras.find(one => one.canRequestOsLevelPrompt)
    : undefined;
  const question = ask(browser, {
    title: site,
    text: words.formatValueSync(
      `webrtc-allow-share-${wanted.join("-and-")}`,
      { origin: site }
    ),
    options:
      cameras.length > 1 && !portal
        ? cameras.map(({ name, deviceIndex }) => ({
            label: name,
            value: deviceIndex,
          }))
        : undefined,
    chosen: portal ? undefined : cameras[0]?.deviceIndex,
    // The screen is asked for each time.
    check: isScreen
      ? undefined
      : { label: "Remember for this website", on: false },
    buttons: [portal ? "Choose what to share" : "Allow", "Don't allow"],
  });
  devicesAsked.set(request.callID, question);
  const answer = await question.answer;
  devicesAsked.delete(request.callID);
  const allowed = answer?.button === 0;
  if (answer && answer.button !== null && !isScreen) {
    for (const kind of wanted) {
      if (answer.check || !allowed) {
        SitePermissions.setForPrincipal(
          principal,
          kind,
          allowed ? SitePermissions.ALLOW : SitePermissions.BLOCK,
          answer.check
            ? SitePermissions.SCOPE_PERSISTENT
            : SitePermissions.SCOPE_TEMPORARY,
          browser
        );
      }
    }
  }
  if (!allowed) {
    actor.denyRequest(request);
    return;
  }
  const camera =
    portal ??
    cameras.find(({ deviceIndex }) => deviceIndex == answer.option) ??
    cameras[0];
  if (camera) {
    Services.perms.addFromPrincipal(
      principal,
      "MediaManagerVideo",
      Services.perms.ALLOW_ACTION,
      Services.perms.EXPIRE_SESSION
    );
  }
  const devices = [camera, microphones[0]].filter(device => device);
  for (const { mediaSource, rawId } of devices) {
    actor.activateDevicePerm(request.windowID, mediaSource, rawId);
  }
  actor.sendAsyncMessage("webrtc:Allow", {
    callID: request.callID,
    windowID: request.windowID,
    devices: devices.map(({ deviceIndex }) => deviceIndex),
  });
}
