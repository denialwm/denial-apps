/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/**
 * Firefox's extensions: a list of them, with one to block ads for whoever has
 * none, and Firefox's questions about them. The popup of one's button opens
 * over the active page (ext-popup.js).
 */

/* import-globals-from asks.js */
/* import-globals-from ext-popup.js */
/* import-globals-from gbrowser.js */
/* import-globals-from lists.js */
/* import-globals-from window.js */

"use strict";

ChromeUtils.defineESModuleGetters(this, {
  AddonManager: "resource://gre/modules/AddonManager.sys.mjs",
  AddonRepository: "resource://gre/modules/addons/AddonRepository.sys.mjs",
  ExtensionData: "resource://gre/modules/Extension.sys.mjs",
  ExtensionPermissions: "resource://gre/modules/ExtensionPermissions.sys.mjs",
});

const SUGGESTED = [
  {
    id: "uBlock0@raymondhill.net",
    title: "uBlock Origin",
    detail: "Blocks ads and trackers",
  },
];
// Firefox for Android's on a phone.
const MORE = `https://addons.mozilla.org/${settings.has("phone") ? "android" : "firefox"}/`;
const PRIVATE = {
  permissions: ["internal:privateBrowsingAllowed"],
  origins: [],
};

const extensions = {
  icons: new Map(),

  /** An extension's own icon, as a row has it. */
  async iconOf({ id, version, iconURL }) {
    const which = `${id} ${version}`;
    if (iconURL && !this.icons.has(which)) {
      this.icons.set(which, await pngOf(iconURL).catch(() => null));
    }
    return this.icons.get(which);
  },

  /** `brief`: only those that do something. */
  async rows(text, refresh, brief) {
    startExtensions();
    const all = (await AddonManager.getAddonsByTypes(["extension"]))
      .filter(addon => !addon.isSystem && !addon.hidden)
      .filter(addon => !brief || addon.isActive)
      .sort((a, b) => a.name.localeCompare(b.name));
    const has = id => all.some(addon => addon.id == id);
    const rows = await Promise.all(
      all.map(async addon => ({
        title: addon.name,
        detail: addon.isActive ? addon.description : "Off",
        icon: "extension",
        png: await this.iconOf(addon),
        end: "more",
        addon,
      }))
    );
    if (brief) {
      return rows;
    }
    const others = SUGGESTED.filter(({ id }) => !has(id)).map(one => ({
      ...one,
      icon: "extension",
      end: "plus",
    }));
    others.push({
      title: "More extensions",
      detail: "addons.mozilla.org",
      icon: "site",
      url: MORE,
    });
    return [
      ...rows,
      { title: "Add", detail: "", heading: true },
      ...others,
    ].filter(
      row =>
        row.heading ||
        `${row.title} ${row.detail}`.toLowerCase().includes(text)
    );
  },

  async tap({ addon, id, url }, action) {
    if (url) {
      openPage(url, "here");
    } else if (id) {
      await this.add(id);
    } else if (action == "end" || !addon.isActive || !this.press(addon)) {
      await this.offer(addon);
    }
  },

  /** What a tap on an extension's button does, for the page it is over. */
  press(addon) {
    const extension = WebExtensionPolicy.getByID(addon.id)?.extension;
    const global = extension?.apiManager.global;
    const browserButton = global?.browserActionFor?.(extension);
    const pageButton = global?.pageActionFor?.(extension);
    const tab = gBrowser.selectedTab;
    const button =
      browserButton ??
      (tab && pageButton?.action.isShownForTab(tab) ? pageButton : null);
    if (!button) {
      return false;
    }
    if (isExtensionPopupOpen(extension.id)) {
      closeExtensionPopup();
      return true;
    }
    if (tab) {
      button.triggerAction(window);
      if (!isExtensionPopupOpen()) {
        gBrowser.selectedTab = tab;
      }
      return true;
    }
    const url = button.action.getPopupUrl(null);
    if (!url) {
      return false;
    }
    openExtensionPopup(extension, url, { browserStyle: button.browserStyle });
    return true;
  },

  async offer(addon) {
    const inPrivate = (await ExtensionPermissions.get(addon.id)).permissions
      .includes(PRIVATE.permissions[0]);
    await offer(null, { title: addon.name, text: addon.description }, [
      ...(addon.isActive && addon.optionsURL
        ? [["Settings", "settings", () => openOptions(addon)]]
        : []),
      addon.userDisabled
        ? ["Turn on", "power", () => addon.enable()]
        : ["Turn off", "power", () => addon.disable()],
      ...(addon.isActive
        ? [
            [
              inPrivate ? "Not in private tabs" : "In private tabs too",
              "private",
              async () => {
                await ExtensionPermissions[inPrivate ? "remove" : "add"](
                  addon.id,
                  PRIVATE
                );
                await addon.reload();
              },
            ],
          ]
        : []),
      ["Remove", "delete", () => addon.uninstall()],
    ]);
  },

  /** Adds one from Mozilla's collection. */
  async add(id) {
    let install;
    try {
      const [found] = await AddonRepository.getAddonsByIDs([id]);
      install = await AddonManager.getInstallForURL(found.sourceURI.spec, {
        name: found.name,
        telemetryInfo: { source: "amo" },
      });
      install.promptHandler = async info => {
        if (!(await askToAdd(null, info, "Add"))) {
          throw new Error("Not added");
        }
      };
      await install.install();
      notice(`${found.name} is added`);
    } catch (error) {
      if (!install?.addon) {
        console.error(error);
        notice("The extension did not download");
      }
    }
  },
};

LISTS.extensions = extensions;

function openOptions(addon) {
  gBrowser.selectedTab = gBrowser.addTab(addon.optionsURL);
}

/** Asks whether an extension may have what it wants, null when it is nothing. */
async function askToAdd(browser, info, verb) {
  const strings = ExtensionData.formatPermissionStrings({
    ...info,
    permissions: info.permissions ?? info.addon.installPermissions,
  });
  const msgs = [...strings.msgs, strings.dataCollectionPermissions?.msg].filter(
    msg => msg
  );
  if (!msgs.length && verb != "Add") {
    return true;
  }
  const answer = await ask(browser, {
    title: `${verb} ${info.addon.name}?`,
    text: [msgs.length ? strings.listIntro : "", ...msgs.map(msg => `• ${msg}`)]
      .filter(line => line)
      .join("\n"),
    buttons: [verb, null],
  }).answer;
  return answer?.button === 0;
}

const EXTENSION_ASKS = {
  // A page or a file adds one.
  async "webextension-permission-prompt"({ info }) {
    const verb = info.type == "update" ? "Update" : "Add";
    if (await askToAdd(null, info, verb)) {
      info.resolve();
    } else {
      info.reject();
    }
  },
  // A new version wants more than the one before.
  async "webextension-update-permission-prompt"(info) {
    if (await askToAdd(null, { ...info, type: "update" }, "Update")) {
      info.resolve();
    } else {
      info.reject();
    }
  },
  async "webextension-optional-permission-prompt"(info) {
    const { name, permissions, resolve } = info;
    resolve(
      await askToAdd(
        null,
        { type: "optional", addon: { name }, permissions },
        "Allow"
      )
    );
  },
  "webextension-defaultsearch-prompt"({ respond }) {
    // The settings are where that is chosen.
    respond(false);
  },
  "webextension-install-notify"({ addon, callback }) {
    notice(`${addon.name} is added`);
    callback?.();
  },
  // A page that is not Mozilla's wants to add one.
  async "addon-install-blocked"(info) {
    const answer = await ask(null, {
      title: hostOf(info.originatingURI?.spec ?? ""),
      text: "This site wants to add an extension",
      buttons: ["Continue", null],
    }).answer;
    if (answer?.button === 0) {
      info.install();
    } else {
      info.cancel?.();
    }
  },
  "addon-install-failed"() {
    notice("The extension could not be added");
  },
};

for (const [topic, answer] of Object.entries(EXTENSION_ASKS)) {
  follow(topic, subject => {
    // One of our windows asks.
    if (DenialHooks.current() == window) {
      Promise.resolve(answer(subject.wrappedJSObject)).catch(console.error);
    }
  });
}

const extensionChanged = () => listChanged("extensions");
let extensionsStarted = false;

/** Deferred until after the control socket connects so initial page loads start sooner. */
function startExtensions() {
  if (extensionsStarted) {
    return;
  }
  extensionsStarted = true;
  const listener = {
    onEnabled: extensionChanged,
    onDisabled: extensionChanged,
    onInstalled: extensionChanged,
    onUninstalled: extensionChanged,
  };
  AddonManager.addAddonListener(listener);
  window.addEventListener("unload", () =>
    AddonManager.removeAddonListener(listener)
  );
  DenialHooks.startExtensions();
}

// What extensions' own calls use of the window.

window.gBrowserInit = {
  delayedStartupFinished: true,
  isAdoptingTab: () => false,
  getTabToAdopt: () => null,
};
window.BROWSER_NEW_TAB_URL = "about:blank";
window.gURLBar = { select() {} };
window.gUnifiedExtensions = { isPanelOpen: () => false };
window.SidebarController = { promiseInitialized: Promise.resolve() };
window.BrowserAddonUI = {
  /** `view` is "addons://detail/ID/preferences". */
  async openAddonsMgr(view) {
    const id = decodeURIComponent(view.split("/")[3]);
    const addon = await AddonManager.getAddonByID(id);
    if (addon?.optionsURL) {
      openOptions(addon);
    }
  },
};
window.switchToTabHavingURI = (url, openNew) => {
  const there = gBrowser.tabs.find(
    tab => tab.linkedBrowser.currentURI.spec == url
  );
  if (there || openNew) {
    gBrowser.selectedTab = there ?? gBrowser.addTab(url);
  }
  return !!there;
};
window.openTrustedLinkIn = url => {
  gBrowser.selectedTab = gBrowser.addTab(url);
};
