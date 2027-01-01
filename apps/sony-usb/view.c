// SPDX-License-Identifier: GPL-2.0-only
// A local UVC monitor. Only consume a descriptor selected by the desktop user.
#define _GNU_SOURCE
#include <errno.h>
#include <linux/videodev2.h>
#include <poll.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <syslog.h>
#include <turbojpeg.h>
#include <unistd.h>

// Keep the launcher ABI in sync with the target headers.
_Static_assert(VIDIOC_G_FMT == 0xc0d05604 && VIDIOC_S_FMT == 0xc0d05605 &&
                   offsetof(struct v4l2_format, fmt.pix) == 8,
               "v4l2_format ABI");
_Static_assert(VIDIOC_G_PARM == 0xc0cc5615 && VIDIOC_S_PARM == 0xc0cc5616 &&
                   offsetof(struct v4l2_streamparm, parm.capture.timeperframe) == 12,
               "streamparm ABI");

struct frame {
    void *data;
    size_t len;
};
static struct frame buffer[6];
static int width, height, srcw, srch, step;
static unsigned format, stride;
static bool uhd30;
static unsigned int received, decoded, shown, bad;

static int request(int fd, unsigned long op, void *arg) {
    int r;
    do
        r = ioctl(fd, op, arg);
    while (r < 0 && errno == EINTR);
    return r;
}

static void record(const char *stage, int error) {
    syslog(LOG_NOTICE, "event=%s err=%d rx=%u decoded=%u shown=%u bad=%u", stage, error, received,
           decoded, shown, bad);
}

#include "present.h"

static int fail(const char *reason, int error) {
    record(reason, error);
    record("CALLBACKS", callbacks);
    return 1;
}

static unsigned clamp8(int n) { return n < 0 ? 0 : n > 255 ? 255 : (unsigned)n; }

// For a 4K source, sample each chroma cell once and average its four luma values.
static bool yuv(const unsigned char *buf, size_t len, uint32_t *rgb) {
    if (stride < (unsigned)srcw || stride > 32768 || stride % 2)
        return false;
    size_t plane = (size_t)stride * srch;
    if (len < plane + plane / 2)
        return false;
    bool planar = format == V4L2_PIX_FMT_YUV420 || format == V4L2_PIX_FMT_YVU420;
    bool swap = format == V4L2_PIX_FMT_YVU420 || format == V4L2_PIX_FMT_NV21;
    for (int y = 0; y < height; y++) {
        const unsigned char *lum = buf + stride * (y * step);
        const unsigned char *cb = buf + plane + (y * step / 2) * (planar ? stride / 2 : stride);
        const unsigned char *cr = cb + (planar ? plane / 4 : 1);
        if (swap) {
            const unsigned char *tmp = cb;
            cb = cr;
            cr = tmp;
        }
        for (int x = 0; x < width; x++) {
            int i = x * step, k = planar ? i / 2 : i & ~1;
            int l = lum[i];
            if (step == 2)
                l = (l + lum[i + 1] + lum[stride + i] + lum[stride + i + 1] + 2) / 4;
            int a = 298 * (l - 16) + 128, u = cb[k] - 128, v = cr[k] - 128;
            rgb[y * width + x] = 0xff000000u | (clamp8((a + 459 * v) >> 8) << 16) |
                                 (clamp8((a - 55 * u - 136 * v) >> 8) << 8) |
                                 clamp8((a + 541 * u) >> 8);
        }
    }
    return true;
}

static bool decode(tjhandle jpeg, const void *bytes, size_t size, uint32_t *rgb) {
    if (format != V4L2_PIX_FMT_MJPEG)
        return yuv(bytes, size, rgb);
    int w, h, sub, space;
    if (size < 4 || tjDecompressHeader3(jpeg, bytes, size, &w, &h, &sub, &space) < 0 || w != srcw ||
        h != srch)
        return false;
    int r = tjDecompress2(jpeg, bytes, size, (unsigned char *)rgb, width, width * 4, height,
                          TJPF_BGRA, TJFLAG_FASTDCT | TJFLAG_FASTUPSAMPLE);
    return r == 0 || tjGetErrorCode(jpeg) == TJERR_WARNING;
}

#include "workers.h"

static int run(int fd, unsigned num, unsigned den) {
    // The launcher has negotiated on the inherited descriptor. A second
    // S_FMT here could reset a 15p or 30p selection to the default.
    struct v4l2_format fmt = {.type = V4L2_BUF_TYPE_VIDEO_CAPTURE};
    if (request(fd, VIDIOC_G_FMT, &fmt) < 0)
        return fail("FORMAT", errno);
    if (fmt.fmt.pix.pixelformat != format || fmt.fmt.pix.width != (unsigned)srcw ||
        fmt.fmt.pix.height != (unsigned)srch)
        return fail("MODE", 0);
    struct v4l2_streamparm param = {.type = fmt.type};
    if (request(fd, VIDIOC_G_PARM, &param) < 0)
        return fail("INTERVAL", errno);
    struct v4l2_fract t = param.parm.capture.timeperframe;
    if (!t.numerator || !t.denominator)
        return fail("INTERVAL", 0);
    uint64_t fps = (1000ULL * t.denominator + t.numerator / 2) / t.numerator;
    if ((uint64_t)t.denominator * den != (uint64_t)t.numerator * num)
        return fail("RATE_CHANGED", fps);
    uhd30 = srch == 2160 && fps >= 29930 && fps <= 30070;
    record("FPS", fps);
    stride = fmt.fmt.pix.bytesperline;
    bool parallel = srch == 2160 || (srch == 1080 && fps >= 49000);
    struct v4l2_requestbuffers req = {
        .count = parallel ? 6 : 4, .type = fmt.type, .memory = V4L2_MEMORY_MMAP};
    if (request(fd, VIDIOC_REQBUFS, &req) < 0)
        return fail("BUFFERS", errno);
    if (!req.count || req.count > 6)
        return fail("COUNT", 0);
    for (unsigned i = 0; i < req.count; i++) {
        struct v4l2_buffer b = {.type = fmt.type, .memory = req.memory, .index = i};
        if (request(fd, VIDIOC_QUERYBUF, &b) < 0)
            return fail("QUERY", errno);
        buffer[i].data = mmap(NULL, b.length, PROT_READ | PROT_WRITE, MAP_SHARED, fd, b.m.offset);
        if (buffer[i].data == MAP_FAILED)
            return fail("MAP", errno);
        buffer[i].len = b.length;
        if (request(fd, VIDIOC_QBUF, &b) < 0)
            return fail("QUEUE", errno);
    }
    unsigned count = parallel ? MAX_WORKERS : 1;
    if (count >= req.count)
        count = req.count > 1 ? req.count - 1 : 1;
    if (!workers_start(count))
        return fail("WORKERS", errno);
    if (request(fd, VIDIOC_STREAMON, &fmt.type) < 0)
        return fail("START", errno);
    record("STARTED", count);
    uint64_t last = now_ms(), stamp = 0, decode_ms = 0, draw_ms = 0;
    unsigned rx0 = 0, out0 = 0, dec0 = 0, seq = 0, drops = 0, head = 0, active = 0;
    int result = 0;
    while (events()) {
        struct job *j = &jobs[head];
        bool ready = active && atomic_load(&j->done);
        if (now_ms() - last > 5500) {
            result = fail(received ? "DECODE" : "NO_FRAME", 0);
            break;
        }
        if (ready && (!pending || now_ms() - submitted_at > 80 || !j->ok)) {
            if (request(fd, VIDIOC_QBUF, &j->frame) < 0) {
                result = fail("RETURN", errno);
                break;
            }
            head = (head + 1) % count;
            active--;
            if (!j->ok) {
                bad++;
                continue;
            }
            decoded++;
            decode_ms += j->ms;
            uint64_t start = now_ms();
            rgb = j->pixels;
            int sent = draw(false);
            rgb = NULL;
            if (sent < 0) {
                result = fail("DISPLAY", pending ? ETIMEDOUT : errno);
                break;
            }
            shown += sent;
            last = now_ms();
            draw_ms += last - start;
            if (!stamp || last - stamp >= 3000) {
                if (stamp) {
                    record("RX_FPS", (received - rx0) * 1000000ULL / (last - stamp));
                    record("OUT_FPS", (shown - out0) * 1000000ULL / (last - stamp));
                    record("DECODE_US", 1000 * decode_ms / (decoded - dec0));
                    record("DRAW_US", 1000 * draw_ms / (decoded - dec0));
                    record("DROPS", drops);
                } else
                    record("FRAME", 0);
                record("CALLBACKS", callbacks);
                rx0 = received;
                out0 = shown;
                dec0 = decoded;
                stamp = last;
                decode_ms = draw_ms = 0;
            }
            continue;
        }
        struct pollfd p[] = {{active < count ? fd : -1, POLLIN, 0},
                             {wake, POLLIN, 0},
                             {wl_display_get_fd(display), POLLIN, 0}};
        int rc = poll(p, 3, 80);
        if (rc < 0 && errno == EINTR)
            continue;
        if (rc < 0 || (p[0].revents & (POLLHUP | POLLNVAL | POLLERR))) {
            result = fail("POLL", rc < 0 ? errno : p[0].revents);
            break;
        }
        if (p[1].revents & POLLIN) {
            eventfd_t value;
            while (eventfd_read(wake, &value) < 0 && errno == EINTR) {
            }
        }
        if (!(p[0].revents & POLLIN))
            continue;
        struct v4l2_buffer b = {.type = fmt.type, .memory = req.memory};
        if (request(fd, VIDIOC_DQBUF, &b) < 0) {
            if (errno == EAGAIN)
                continue;
            result = fail("RECEIVE", errno);
            break;
        }
        if (received && b.sequence - seq > 1 && b.sequence - seq < 100000)
            drops += b.sequence - seq - 1;
        seq = b.sequence;
        received++;
        if (b.index >= req.count || b.bytesused > buffer[b.index].len) {
            result = fail("SIZE", 0);
            break;
        }
        submit(&jobs[(head + active) % count], b);
        active++;
    }
    workers_stop(count);
    request(fd, VIDIOC_STREAMOFF, &fmt.type);
    record("EXIT", callbacks);
    return result;
}

int main(int argc, char **argv) {
    openlog("sony-usb", LOG_PID, LOG_USER);
    if (argc != 7)
        return 2;
    int fd = atoi(argv[1]);
    srcw = atoi(argv[2]);
    srch = atoi(argv[3]);
    if (strlen(argv[6]) != 4)
        return 2;
    memcpy(&format, argv[6], 4);
    if (format != V4L2_PIX_FMT_MJPEG && format != V4L2_PIX_FMT_NV12 &&
        format != V4L2_PIX_FMT_NV21 && format != V4L2_PIX_FMT_YUV420 &&
        format != V4L2_PIX_FMT_YVU420)
        return 2;
    unsigned num = strtoul(argv[4], NULL, 10), den = strtoul(argv[5], NULL, 10);
    if (!((srcw == 1280 && srch == 720) || (srcw == 1920 && srch == 1080) ||
          (srcw == 3840 && srch == 2160)) ||
        !num || !den)
        return 2;
    step = srcw == 3840 ? 2 : 1;
    width = srcw / step;
    height = srch / step;
    SIDE = width;
#ifdef SELF_TEST
    rgb = calloc(width * height, 4);
    if (!rgb)
        return fail("MEMORY", errno);
    if (format != V4L2_PIX_FMT_MJPEG) {
        stride = srcw + 32;
        size_t plane = stride * srch;
        unsigned char *test = malloc(plane * 3 / 2);
        if (!test)
            return 3;
        memset(test, 235, plane);
        memset(test + plane, 128, plane / 2);
        if (decode(NULL, test, plane * 3 / 2 - 1, rgb) || !decode(NULL, test, plane * 3 / 2, rgb) ||
            rgb[width * height - 1] != 0xffffffffu)
            return 8;
        free(test);
        free(rgb);
        puts("PASS padded YUV and short buffer");
        return 0;
    }
    unsigned char *source = calloc(srcw * srch, 4);
    unsigned char *encoded = NULL;
    unsigned long len = 0;
    tjhandle compressor = tjInitCompress(), decoder = tjInitDecompress();
    if (!compressor || !decoder ||
        tjCompress2(compressor, source, srcw, 0, srch, TJPF_BGRA, &encoded, &len, TJSAMP_420, 85,
                    0))
        return 3;
    if (!decode(decoder, encoded, len, rgb) || decode(decoder, encoded, 2, rgb))
        return 4;
    if (!test_workers(encoded, len))
        return 9;
    free(source);
    tjFree(encoded);
    tjDestroy(compressor);
    tjDestroy(decoder);
    rgb[0] = 0xffcc0055;
    uint32_t *dest = calloc(width * height, 4);
    compose(dest, width, height, width, false);
    if (dest[0] != rgb[0])
        return 5;
    rotate = true;
    compose(dest, height, width, height, false);
    if (dest[height - 1] != rgb[0])
        return 6;
    free(dest);
    dest = calloc(SIDE * SIDE, 4);
    for (int i = 0; i < 64; i++) {
        winw = (i & 1) ? 411 : 960;
        winh = (i & 1) ? 960 : 411;
        rotate = (i & 2) != 0;
        int w, h;
        canvas(&w, &h);
        if (w > SIDE || h > SIDE || h < 1 || w < 1)
            return 7;
        compose(dest, w, h, SIDE, false);
    }
    free(dest);
    puts("PASS JPEG decode, truncated input rejection and portrait rotation");
    free(rgb);
    return fd < 0 ? 0 : 2;
#endif
    if (!start_window())
        return fail("WINDOW", errno);
    int r = run(fd, num, den);
    close(fd);
    wl_display_disconnect(display);
    return r;
}
