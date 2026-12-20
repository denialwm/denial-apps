// SPDX-License-Identifier: GPL-2.0-only
// One decoder per slot. Only the main thread accesses V4L2 and Wayland.
// A slot keeps its dequeued mapping until the main thread consumes its result.
#include <pthread.h>
#include <semaphore.h>
#include <stdatomic.h>
#include <sys/eventfd.h>

enum { MAX_WORKERS = 3 };
struct job {
    pthread_t thread;
    sem_t start;
    atomic_bool done;
    bool ok;
    struct v4l2_buffer frame;
    uint32_t *pixels;
    tjhandle jpeg;
    uint64_t ms;
};
static struct job jobs[MAX_WORKERS];
static atomic_bool stopping;
static int wake;

static void *worker(void *arg) {
    struct job *j = arg;
    while (true) {
        int r;
        do
            r = sem_wait(&j->start);
        while (r < 0 && errno == EINTR);
        if (r < 0 || atomic_load(&stopping))
            return NULL;
        struct v4l2_buffer b = j->frame;
        uint64_t start = now_ms();
        j->ok = !(b.flags & V4L2_BUF_FLAG_ERROR) &&
                decode(j->jpeg, buffer[b.index].data, b.bytesused, j->pixels);
        j->ms = now_ms() - start;
        atomic_store(&j->done, true);
        while (eventfd_write(wake, 1) < 0 && errno == EINTR) {
        }
    }
}

static bool workers_start(unsigned count) {
    wake = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
    if (wake < 0)
        return false;
    for (unsigned i = 0; i < count; i++) {
        struct job *j = &jobs[i];
        j->jpeg = tjInitDecompress();
        j->pixels = calloc(width * height, 4);
        if (!j->jpeg || !j->pixels || sem_init(&j->start, 0, 0) ||
            pthread_create(&j->thread, NULL, worker, j))
            return false;
    }
    return true;
}

static void workers_stop(unsigned count) {
    atomic_store(&stopping, true);
    for (unsigned i = 0; i < count; i++) {
        struct job *j = &jobs[i];
        sem_post(&j->start);
        pthread_join(j->thread, NULL);
        sem_destroy(&j->start);
        tjDestroy(j->jpeg);
        free(j->pixels);
    }
    close(wake);
}

static void submit(struct job *j, struct v4l2_buffer b) {
    j->frame = b;
    atomic_store(&j->done, false);
    sem_post(&j->start);
}

#ifdef SELF_TEST
static bool test_workers(unsigned char *bytes, unsigned long len) {
    if (!workers_start(MAX_WORKERS))
        return false;
    for (unsigned n = 0; n < 4; n++) {
        for (unsigned i = 0; i < MAX_WORKERS; i++) {
            buffer[i] = (struct frame){bytes, len};
            submit(&jobs[i], (struct v4l2_buffer){.index = i, .bytesused = i == n ? 2 : len});
        }
        for (unsigned i = 0; i < MAX_WORKERS; i++) {
            while (!atomic_load(&jobs[i].done)) {
                struct pollfd p = {.fd = wake, .events = POLLIN};
                eventfd_t value;
                if (poll(&p, 1, 3000) <= 0 || eventfd_read(wake, &value) < 0)
                    return false;
            }
            if (jobs[i].ok != (i != n))
                return false;
        }
    }
    workers_stop(MAX_WORKERS);
    return true;
}
#endif
