// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

// For ARM64, where phones are.

// Videos on the phone's own decoder. The system's FFmpeg knows it, but Firefox
// takes its bundled one first for VP9 and AV1, unless the graphics card
// decodes with Vulkan: it is told that it does. That is tried first then,
// fails, and the phone's decoder is next. Where a phone has none for a format,
// the CPU does it.
pref("media.ffvpx-hw.enabled", false);
pref("media.hardware-video-decoding-vulkan.enabled", true);
pref("media.hardware-video-decoding-vulkan.prefer-system-ffmpeg", true);
pref("gfx.blacklist.hardwarevideodecodingvulkan", 1);
pref("gfx.blacklist.h264.hw-decode", 1);
pref("gfx.blacklist.hevc.hw-decode", 1);
pref("gfx.blacklist.vp8.hw-decode", 1);
pref("gfx.blacklist.vp9.hw-decode", 1);
pref("gfx.blacklist.av1.hw-decode", 1);
