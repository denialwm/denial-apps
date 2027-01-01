PREFIX ?= /usr
APP = $(DESTDIR)$(PREFIX)/lib/denial-apps/sony-usb
BUILD ?= build
PROTOCOLS ?= /usr/share/wayland-protocols/stable
LIBS ?= -lwayland-client -lturbojpeg
SOURCES = view.c $(BUILD)/xdg.c $(BUILD)/viewporter.c
HEADERS = present.h workers.h $(BUILD)/xdg-shell.h $(BUILD)/viewporter.h
FLAGS = -O2 -Wall -Wextra -Wno-unused-parameter -pthread -I$(BUILD)

.PHONY: all check install
all: $(BUILD)/uvc-view

$(BUILD):
	mkdir -p $@
$(BUILD)/xdg.c $(BUILD)/xdg-shell.h &: $(PROTOCOLS)/xdg-shell/xdg-shell.xml | $(BUILD)
	wayland-scanner client-header $< $(BUILD)/xdg-shell.h
	wayland-scanner private-code $< $(BUILD)/xdg.c
$(BUILD)/viewporter.c $(BUILD)/viewporter.h &: $(PROTOCOLS)/viewporter/viewporter.xml | $(BUILD)
	wayland-scanner client-header $< $(BUILD)/viewporter.h
	wayland-scanner private-code $< $(BUILD)/viewporter.c
$(BUILD)/uvc-view: $(SOURCES) $(HEADERS)
	$(CC) $(CPPFLAGS) $(FLAGS) $(CFLAGS) $(SOURCES) $(LDFLAGS) $(LIBS) -o $@
$(BUILD)/test: $(SOURCES) $(HEADERS)
	$(CC) $(CPPFLAGS) $(FLAGS) $(CFLAGS) -DSELF_TEST $(SOURCES) $(LDFLAGS) $(LIBS) -o $@
check: $(BUILD)/test
	python3 -B test_viewfinder.py
	set -e; for size in "1280 720" "1920 1080" "3840 2160"; do \
	  for fmt in MJPG NV12 YU12 NV21 YV12; do $(BUILD)/test -1 $$size 30 1 $$fmt; done; done
install: all
	install -Dm755 $(BUILD)/uvc-view $(APP)/uvc-view
	install -m644 viewfinder.py uvc_monitor.py $(APP)/
	install -Dm644 LICENSE $(DESTDIR)$(PREFIX)/share/licenses/sony-usb/LICENSE
	install -Dm644 org.denialwm.SonyUSB.desktop $(DESTDIR)$(PREFIX)/share/applications/org.denialwm.SonyUSB.desktop
	sed -i 's|/usr/lib/denial-apps|$(PREFIX)/lib/denial-apps|' $(DESTDIR)$(PREFIX)/share/applications/org.denialwm.SonyUSB.desktop
