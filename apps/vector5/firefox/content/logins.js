/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * The passwords Firefox keeps: asks before it saves one, offers those there
 * are for a field that is tapped, and shows them all in a list.
 */

/* import-globals-from asks.js */
/* import-globals-from lists.js */
/* import-globals-from window.js */

"use strict";

ChromeUtils.defineESModuleGetters(this, {
  LoginManagerPrompter: "resource://gre/modules/LoginManagerPrompter.sys.mjs",
  AutoCompleteParent: "moz-src:///toolkit/actors/AutoCompleteParent.sys.mjs",
});

const savedLogins = {
  async rows(text) {
    const rows = (await Services.logins.getAllLogins())
      .map(login => ({
        title: hostOf(login.origin),
        detail: login.username,
        icon: "key",
        end: "more",
        login,
      }))
      .concat(
        Services.logins.getAllDisabledHosts().map(origin => ({
          title: hostOf(origin),
          detail: "Never saved here",
          icon: "block",
          end: "close",
          origin,
        }))
      );
    return rows
      .filter(({ title, detail }) =>
        `${title} ${detail}`.toLowerCase().includes(text)
      )
      .sort((a, b) => a.title.localeCompare(b.title));
  },

  async tap({ login, origin, title }, action) {
    if (origin) {
      if (action == "end") {
        Services.logins.setLoginSavingEnabled(origin, true);
        listChanged("passwords");
      }
      return;
    }
    await offer(null, { title, text: login.username }, [
      ["Copy password", "copy", () => copy(login.password)],
      ...(login.username
        ? [["Copy username", "person", () => copy(login.username)]]
        : []),
      ["Show password", "key", () => this.show(login, title)],
      ["Edit", "rename", () => this.edit(login, title)],
      ...(/^https?:/.test(login.origin)
        ? [["Open the site", "site", () => openPage(login.origin, "new")]]
        : []),
      [
        "Delete",
        "delete",
        async () => {
          await Services.logins.removeLoginAsync(login);
          notice("Password deleted", "Undo", () =>
            Services.logins.addLoginAsync(login)
          );
        },
      ],
    ]);
  },

  show(login, title) {
    return ask(null, { title, text: login.password, buttons: [null] }).answer;
  },

  async edit(login, title) {
    const answer = await ask(null, {
      title,
      fields: loginFields(login),
      buttons: ["Save", null],
    }).answer;
    if (answer?.button === 0 && answer.fields[1]) {
      const changed = login.clone();
      [changed.username, changed.password] = answer.fields;
      await LoginManagerPrompter._updateLogin(login, changed);
    }
  },
};

LISTS.passwords = savedLogins;

const loginFields = ({ username, password }) => [
  { label: "Username", value: username },
  { label: "Password", value: password, secret: true },
];

Services.obs.addObserver(
  () => listChanged("passwords"),
  "passwordmgr-storage-changed"
);

// The question before one is saved.

/**
 * `old` is the one that is saved already, if there is. Firefox tells early of
 * what is typed, before it is sent anywhere: `dismissed`, and nothing to ask.
 */
function askToSave(browser, login, old, dismissed, isSaved) {
  if (isSaved) {
    notice("Password saved");
  }
  if (dismissed || isSaved) {
    return { dismiss() {} };
  }
  browser.denialSaving?.cancel();
  const question = ask(browser, {
    title: old ? "Update the password?" : "Save the password?",
    text: hostOf(login.origin),
    fields: loginFields(login),
    buttons: old ? ["Update", "Not now"] : ["Save", "Not now", "Never here"],
  });
  browser.denialSaving = question;
  question.answer
    .then(async answer => {
      if (browser.denialSaving == question) {
        browser.denialSaving = null;
      }
      if (answer?.button === 2) {
        Services.logins.setLoginSavingEnabled(login.origin, false);
      }
      if (answer?.button !== 0 || !answer.fields[1]) {
        return;
      }
      const saved = login.clone();
      [saved.username, saved.password] = answer.fields;
      // The name may have been changed to that of another one.
      const same = (
        await Services.logins.searchLoginsAsync({
          origin: login.origin,
          httpRealm: login.httpRealm,
        })
      ).find(one => one.username == saved.username);
      const there = same ?? old;
      if (there) {
        await LoginManagerPrompter._updateLogin(there, saved);
      } else {
        await Services.logins.addLoginAsync(saved);
      }
      notice("Password saved");
    })
    .catch(console.error);
  return { dismiss: () => question.cancel() };
}

let loginHooksInstalled = false;

/** Installs password prompt and autofill hooks after the control socket connects. */
function installLoginHooks() {
  if (loginHooksInstalled) {
    return;
  }
  loginHooksInstalled = true;

  LoginManagerPrompter.prototype.promptToSavePassword = (
    browser,
    login,
    dismissed = false,
    isSaved = false
  ) => askToSave(browser, login, null, dismissed, isSaved);

  LoginManagerPrompter.prototype.promptToChangePassword = (
    browser,
    old,
    login,
    dismissed = false,
    isSaved = false
  ) => askToSave(browser, login, old, dismissed, isSaved);

  // What there is for a field, in place of the popup under it. Firefox looks for
  // it again with every letter: only an empty field asks, and once a page.

  const startSearch = AutoCompleteParent.prototype.receiveMessage;
  AutoCompleteParent.prototype.receiveMessage = function (message) {
    if (message.name == "AutoComplete:StartSearch") {
      this.denialTyped = message.data.searchString;
      this.denialPassword = message.data.data.some(
        ({ options }) => options.hasBeenTypePassword
      );
      if (this.denialTyped) {
        this.denialQuestion?.cancel();
      }
    } else if (message.name == "AutoComplete:ClosePopup") {
      this.denialQuestion?.cancel();
    }
    return startSearch.call(this, message);
  };

  AutoCompleteParent.prototype.showPopupWithResults = async function ({
    results,
  }) {
    const closed = () =>
      this.sendAsyncMessage("AutoComplete:PopupClosed", {
        selectedRowComment: "",
        selectedRowStyle: "",
      });
    const offers = results
      .filter(({ style }) => /^(loginWithOrigin|generatedPassword)$/.test(style))
      .map(({ style, label, comment }) => ({
        label,
        made: style == "generatedPassword",
        ...JSON.parse(comment),
      }));
    if (
      !offers.length ||
      this.denialTyped ||
      this.denialDeclined ||
      this.denialQuestion ||
      !this.browsingContext.canOpenModalPicker
    ) {
      closed();
      return;
    }
    const isMade = offers.every(({ made }) => made);
    const question = ask(this.browsingContext.top.embedderElement, {
      title: isMade ? "Use a strong password?" : "Use a saved password?",
      text: isMade ? "It is saved for this site" : "",
      options: offers.map(({ label, made, generatedPassword }, value) => ({
        label: made ? generatedPassword : label,
        icon: made ? "key" : "person",
        value,
      })),
      inField: true,
    });
    this.denialQuestion = question;
    // With a popup open Firefox says when typing should close it.
    this.sendAsyncMessage("AutoComplete:PopupOpened");
    const answer = await question.answer;
    this.denialQuestion = null;
    try {
      const chosen = offers[answer?.option];
      if (chosen) {
        const logins = this.manager.getActor("LoginManager");
        // The popup writes a password into its field before it says that it was
        // chosen. The message is named for the one use Firefox has for it.
        if (this.denialPassword) {
          logins.sendAsyncMessage(
            "PasswordManager:FillRelayUsername",
            chosen.generatedPassword ?? chosen.fillMessageData.password
          );
        }
        await logins.onAutoCompleteEntrySelected(
          chosen.fillMessageName,
          chosen.fillMessageData
        );
      } else if (answer) {
        this.denialDeclined = true;
      }
      closed();
    } catch {
      // The page is gone.
    }
  };
}
