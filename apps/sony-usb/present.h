// SPDX-License-Identifier: GPL-2.0-only
// xdg-shell toplevel. Buffer ownership and presentation are tracked separately.
#include "viewporter.h"
#include "xdg-shell.h"
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#include <time.h>
static struct wl_display *display;
static struct wl_compositor *comp;
static struct wl_shm *shm;
static struct xdg_wm_base *shell;
static struct wl_surface *surface;
static struct wp_viewporter *viewporter;
static struct wp_viewport *viewport;
static int SIDE = 1280;
static uint64_t resume_at, submitted_at;
static int nextw = 411, nexth = 880;
static struct wl_touch *touch;
static bool closed, configured, rotate, pending;
static int winw = 411, winh = 880;
static uint32_t *rgb;
static unsigned int callbacks;

static uint64_t now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static void touch_down(void *p, struct wl_touch *t, uint32_t s, uint32_t tm, struct wl_surface *sf,
                       int32_t id, wl_fixed_t x, wl_fixed_t y) {
    if (sf != surface)
        return;
    if (wl_fixed_to_int(y) < winh / 6)
        closed = true;
    else
        rotate = !rotate;
}
static void touch_up(void *p, struct wl_touch *t, uint32_t s, uint32_t tm, int32_t id) {}
static void motion(void *p, struct wl_touch *t, uint32_t tm, int32_t id, wl_fixed_t x,
                   wl_fixed_t y) {}
static void ignore_touch(void *p, struct wl_touch *t) {}
static const struct wl_touch_listener touch_events = {.down = touch_down,
                                                      .up = touch_up,
                                                      .motion = motion,
                                                      .frame = ignore_touch,
                                                      .cancel = ignore_touch};
static void capabilities(void *p, struct wl_seat *seat, uint32_t caps) {
    if (!touch && (caps & WL_SEAT_CAPABILITY_TOUCH)) {
        touch = wl_seat_get_touch(seat);
        wl_touch_add_listener(touch, &touch_events, NULL);
    }
}
static const struct wl_seat_listener seat_events = {.capabilities = capabilities};
static void ping(void *p, struct xdg_wm_base *b, uint32_t serial) { xdg_wm_base_pong(b, serial); }
static const struct xdg_wm_base_listener ping_events = {.ping = ping};
static void bind(void *p, struct wl_registry *r, uint32_t n, const char *name, uint32_t v) {
    if (!strcmp(name, "wl_compositor"))
        comp = wl_registry_bind(r, n, &wl_compositor_interface, v >= 3 ? 3 : 1);
    if (!strcmp(name, "wl_shm"))
        shm = wl_registry_bind(r, n, &wl_shm_interface, 1);
    if (!strcmp(name, "wp_viewporter"))
        viewporter = wl_registry_bind(r, n, &wp_viewporter_interface, 1);
    if (!strcmp(name, "xdg_wm_base")) {
        shell = wl_registry_bind(r, n, &xdg_wm_base_interface, 1);
        xdg_wm_base_add_listener(shell, &ping_events, NULL);
    }
    if (!strcmp(name, "wl_seat")) {
        struct wl_seat *seat = wl_registry_bind(r, n, &wl_seat_interface, 1);
        wl_seat_add_listener(seat, &seat_events, NULL);
    }
}
static void gone(void *p, struct wl_registry *r, uint32_t n) {}
static const struct wl_registry_listener globals = {bind, gone};
static void resize(void *p, struct xdg_toplevel *top, int32_t w, int32_t h, struct wl_array *a) {
    if (w >= 32 && h >= 32 && w <= 4096 && h <= 4096) {
        nextw = w;
        nexth = h;
    }
}
static void finish(void *p, struct xdg_toplevel *top) { closed = true; }
static const struct xdg_toplevel_listener top_events = {.configure = resize, .close = finish};
static void configure(void *p, struct xdg_surface *x, uint32_t serial) {
    xdg_surface_ack_configure(x, serial);
    if (winw != nextw || winh != nexth) {
        if (configured) {
            resume_at = now_ms() + 240;
            record("RESIZE_W", nextw);
            record("RESIZE_H", nexth);
        }
        winw = nextw;
        winh = nexth;
    }
    configured = true;
}
static const struct xdg_surface_listener config_events = {configure};
static void done(void *p, struct wl_callback *cb, uint32_t time) {
    wl_callback_destroy(cb);
    pending = false;
    callbacks++;
}
static const struct wl_callback_listener frame_events = {done};
struct page {
    uint32_t *pixels;
    struct wl_buffer *buffer;
    bool busy;
};
static struct page pages[3];
static void release(void *p, struct wl_buffer *b) { ((struct page *)p)->busy = false; }
static const struct wl_buffer_listener buffer_events = {release};
static bool allocate(struct page *p) {
    const int w = SIDE, h = SIDE;
    int len = w * h * 4, fd = memfd_create("uvc-preview", MFD_CLOEXEC);
    if (fd < 0)
        return false;
    if (ftruncate(fd, len) < 0) {
        close(fd);
        return false;
    }
    p->pixels = mmap(NULL, len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (p->pixels == MAP_FAILED) {
        close(fd);
        return false;
    }
    struct wl_shm_pool *pool = wl_shm_create_pool(shm, fd, len);
    close(fd);
    p->buffer = wl_shm_pool_create_buffer(pool, 0, w, h, 4 * w, WL_SHM_FORMAT_XRGB8888);
    wl_shm_pool_destroy(pool);
    wl_buffer_add_listener(p->buffer, &buffer_events, p);
    return true;
}

static void compose(uint32_t *out, int w, int h, int pitch, bool waiting) {
    for (int y = 0; y < h; y++)
        memset(out + pitch * y, 0, (size_t)w * 4);
    int sw = rotate ? height : width, sh = rotate ? width : height;
    int dw = w, dh = h;
    if (w * sh > h * sw)
        dw = h * sw / sh;
    else
        dh = w * sh / sw;
    int x0 = (w - dw) / 2, y0 = (h - dh) / 2;
    int cols[1920];
    for (int x = 0; x < dw; x++) {
        int u = x * sw / dw;
        cols[x] = rotate ? (height - 1 - u) * width : u;
    }
    if (!waiting) {
        for (int y = 0; y < dh; y++) {
            uint32_t *dst = out + (y0 + y) * pitch + x0;
            int v = y * sh / dh;
            const uint32_t *row = rgb + (rotate ? v : v * width);
            for (int x = 0; x < dw; x++)
                dst[x] = row[cols[x]];
        }
    }
    // Live indicator distinguishes a running stream from a black preview.
    int r = (w < h ? w : h) / 85;
    if (!r)
        return;
    for (int y = -r; y <= r; y++)
        for (int x = -r; x <= r; x++)
            if (x * x + y * y <= r * r)
                out[(y + 4 * r) * pitch + 4 * r + x] = waiting ? 0xffefac58
                                                       : uhd30 ? 0xff29c9ff
                                                               : 0xff33ddaa;
}

static bool events(void) {
    if (wl_display_dispatch_pending(display) < 0)
        return false;
    if (wl_display_flush(display) < 0 && errno != EAGAIN)
        return false;
    struct pollfd p = {.fd = wl_display_get_fd(display), .events = POLLIN};
    if (poll(&p, 1, 0) > 0 && wl_display_dispatch(display) < 0)
        return false;
    return !closed;
}
static void canvas(int *w, int *h) {
    *w = winw >= winh ? SIDE : SIDE * winw / winh;
    *h = winh >= winw ? SIDE : SIDE * winh / winw;
}

static int draw(bool waiting) {
    // Keep buffer layout constant through orientation changes. The
    // compositor only sees a new source rectangle and destination.
    if (!configured || closed || now_ms() < resume_at)
        return 0;
    if (pending)
        return now_ms() - submitted_at > 4500 ? -1 : 0;
    int i = 0, w, h;
    while (i < 3 && pages[i].busy)
        i++;
    if (i == 3)
        return now_ms() - submitted_at > 4500 ? -1 : 0;
    struct page *p = &pages[i];
    canvas(&w, &h);
    compose(p->pixels, w, h, SIDE, waiting);
    wp_viewport_set_source(viewport, 0, 0, wl_fixed_from_int(w), wl_fixed_from_int(h));
    wp_viewport_set_destination(viewport, winw, winh);
    wl_surface_attach(surface, p->buffer, 0, 0);
    wl_surface_damage(surface, 0, 0, winw, winh);
    if (!pending) {
        wl_callback_add_listener(wl_surface_frame(surface), &frame_events, NULL);
        pending = true;
        submitted_at = now_ms();
    }
    p->busy = true;
    wl_surface_commit(surface);
    if (wl_display_flush(display) < 0 && errno != EAGAIN)
        return -1;
    return 1;
}
static bool start_window(void) {
    display = wl_display_connect(NULL);
    if (!display)
        return false;
    struct wl_registry *r = wl_display_get_registry(display);
    wl_registry_add_listener(r, &globals, NULL);
    if (wl_display_roundtrip(display) < 0 || !comp || !shell || !shm || !viewporter)
        return false;
    surface = wl_compositor_create_surface(comp);
    viewport = wp_viewporter_get_viewport(viewporter, surface);
    for (int i = 0; i < 3; i++)
        if (!allocate(&pages[i]))
            return false;
    struct xdg_surface *xdg = xdg_wm_base_get_xdg_surface(shell, surface);
    xdg_surface_add_listener(xdg, &config_events, NULL);
    struct xdg_toplevel *top = xdg_surface_get_toplevel(xdg);
    xdg_toplevel_add_listener(top, &top_events, NULL);
    xdg_toplevel_set_app_id(top, "org.denialwm.SonyUSB");
    xdg_toplevel_set_title(top, "USB camera monitor");
    wl_surface_commit(surface);
    uint64_t end = now_ms() + 3000;
    while (!configured && events() && now_ms() < end)
        usleep(5000);
    if (!configured)
        return false;
    record("WIDTH", winw);
    record("HEIGHT", winh);
    return draw(true) == 1;
}
