PREFIX ?= /usr
APP = $(DESTDIR)$(PREFIX)/lib/denial-apps/xperia-video

.PHONY: check install
check:
	python3 -B test_movie.py
install:
	install -d $(APP)
	install -m644 movie.py bus.py mic_route.py $(APP)/
	install -Dm644 ../../LICENSE.md $(DESTDIR)$(PREFIX)/share/licenses/xperia-video/LICENSE.md
	install -Dm644 org.denialwm.XperiaVideo.desktop $(DESTDIR)$(PREFIX)/share/applications/org.denialwm.XperiaVideo.desktop
	sed -i 's|/usr/lib/denial-apps|$(PREFIX)/lib/denial-apps|' $(DESTDIR)$(PREFIX)/share/applications/org.denialwm.XperiaVideo.desktop
