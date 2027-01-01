// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

// What only a phone has is in content/window.js.

// Firefox for Android's touch scrolling (mobile/android/app/geckoview-prefs.js).
pref("apz.axis_lock.breakout_angle", "0.5235988");
pref("apz.content_response_timeout", 600);
pref("apz.drag.enabled", false);
pref("apz.fling_curve_function_x1", "0.59");
pref("apz.fling_curve_function_x2", "0.05");
pref("apz.fling_curve_function_y1", "0.46");
pref("apz.fling_curve_function_y2", "1.00");
pref("apz.fling_curve_threshold_inches_per_ms", "0.01");
pref("apz.fling_friction", "0.004");
pref("apz.fling_stopped_threshold", "0.0");
pref("apz.max_velocity_inches_per_ms", "0.07");
pref("apz.second_tap_tolerance", "0.3");
pref("apz.touch_move_tolerance", "0.03");
pref("apz.touch_start_tolerance", "0.06");

// Firefox for Android's handles on selected text. Denial shows what can be
// done with it.
pref("layout.accessiblecaret.always_tilt", true);
pref("layout.accessiblecaret.caret_shown_when_long_tapping_on_empty_content", true);
pref("layout.accessiblecaret.extend_selection_for_phone_number", true);
pref("layout.accessiblecaret.height", "22.0");
pref("layout.accessiblecaret.margin-left", "-11.5");
pref("layout.accessiblecaret.width", "22.0");
pref("layout.accessiblecaret.script_change_update_mode", 1);

// Denial's browser is the window: Firefox opens none of its own.
pref("browser.link.open_newwindow.restriction", 0);
pref("browser.startup.blankWindow", false);
pref("browser.shell.checkDefaultBrowser", false);
pref("datareporting.policy.dataSubmissionEnabled", false);

// Picture-in-picture is off on phones (where every window fills the panel) and
// turned on for computers in content/window.js.
pref("media.videocontrols.picture-in-picture.enabled", false);

// Our own sheet picks a color, not GTK's window.
pref("dom.forms.html_color_picker.enabled", true);

// What is typed in a page's fields is not offered again, so it is not kept.
pref("browser.formfill.enable", false);
// Firefox's own page of passwords, and other browsers' ones.
pref("signon.showAutoCompleteImport", "");
pref("signon.firefoxRelay.feature", "disabled");

// Desktop features that Denial's browser replaces or never shows.
pref("extensions.formautofill.available", "off");
pref("extensions.formautofill.addresses.enabled", false);
pref("extensions.formautofill.creditCards.enabled", false);
pref("browser.chrome.site_icons", false);
pref("browser.sessionstore.resume_from_crash", false);
// After a few starts that were cut short Firefox asks about its safe mode, in a
// window that nobody sees.
pref("toolkit.startup.max_resumed_crashes", -1);
pref("browser.ml.enable", false);
pref("browser.newtabpage.enabled", false);
pref("accessibility.force_disabled", 1);
