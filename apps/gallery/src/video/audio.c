// Sound for a video: samples go into a ring, PipeWire takes them out, and the
// time of what is heard right now comes back. audio.rs has the other side.
//
// PipeWire's thread loop runs the callbacks, so its lock guards everything.

#include <pipewire/pipewire.h>
#include <spa/param/audio/format-utils.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

enum { RATE = 48000, CHANNELS = 2, RING = RATE * 2 };

typedef struct {
    struct pw_thread_loop *loop;
    struct pw_stream *stream;
    struct spa_hook listener;
    float ring[RING * CHANNELS];
    uint32_t head, count;
    /// The time in the video of the sample at `head`.
    int64_t head_time;
    /// What was heard at `heard_at`, in microseconds and pw_stream_get_nsec's
    /// nanoseconds.
    int64_t heard;
    uint64_t heard_at;
    bool heard_valid, active, muted, failed;
} GalleryAudio;

static int64_t frames_to_us(int64_t frames) { return frames * 1000000 / RATE; }

static void on_process(void *data) {
    GalleryAudio *audio = data;
    struct pw_buffer *buffer = pw_stream_dequeue_buffer(audio->stream);
    if (!buffer) return;
    struct spa_data *out = &buffer->buffer->datas[0];
    const uint32_t size = CHANNELS * sizeof(float);
    if (!out->data) {
        pw_stream_queue_buffer(audio->stream, buffer);
        return;
    }
    uint32_t wanted = out->maxsize / size;
    if (buffer->requested && buffer->requested < wanted) wanted = (uint32_t)buffer->requested;
    uint32_t taken = SPA_MIN(wanted, audio->count);

    struct pw_time time;
    if (taken && pw_stream_get_time_n(audio->stream, &time, sizeof(time)) == 0 && time.rate.denom) {
        // The first sample of this buffer is heard after all that waits
        // before it.
        uint64_t now = pw_stream_get_nsec(audio->stream);
        int64_t delay = time.delay * 1000000 * time.rate.num / time.rate.denom;
        delay -= ((int64_t)now - time.now) / 1000;
        delay += frames_to_us((int64_t)(time.queued + time.buffered));
        audio->heard = audio->head_time - delay;
        audio->heard_at = now;
        audio->heard_valid = true;
    }

    float *to = out->data;
    uint32_t first = SPA_MIN(taken, RING - audio->head);
    if (audio->muted) {
        memset(to, 0, (size_t)taken * size);
    } else {
        memcpy(to, audio->ring + (size_t)audio->head * CHANNELS, (size_t)first * size);
        memcpy(to + (size_t)first * CHANNELS, audio->ring, (size_t)(taken - first) * size);
    }
    memset(to + (size_t)taken * CHANNELS, 0, (size_t)(wanted - taken) * size);
    audio->head = (audio->head + taken) % RING;
    audio->count -= taken;
    audio->head_time += frames_to_us(taken);

    out->chunk->offset = 0;
    out->chunk->stride = (int32_t)size;
    out->chunk->size = wanted * size;
    buffer->size = wanted;
    pw_stream_queue_buffer(audio->stream, buffer);
}

static void on_state(void *data, enum pw_stream_state old, enum pw_stream_state state,
                     const char *error) {
    GalleryAudio *audio = data;
    if (state == PW_STREAM_STATE_ERROR) audio->failed = true;
}

static const struct pw_stream_events events = {
    PW_VERSION_STREAM_EVENTS,
    .state_changed = on_state,
    .process = on_process,
};

void gallery_audio_close(GalleryAudio *audio) {
    if (!audio) return;
    if (audio->loop) pw_thread_loop_stop(audio->loop);
    if (audio->stream) pw_stream_destroy(audio->stream);
    if (audio->loop) pw_thread_loop_destroy(audio->loop);
    free(audio);
}

/// A stream that waits for gallery_audio_play, or NULL without PipeWire.
GalleryAudio *gallery_audio_open(void) {
    pw_init(NULL, NULL);
    GalleryAudio *audio = calloc(1, sizeof(*audio));
    if (!audio) return NULL;
    audio->loop = pw_thread_loop_new("gallery-sound", NULL);
    if (!audio->loop) goto failed;
    audio->stream = pw_stream_new_simple(
        pw_thread_loop_get_loop(audio->loop), "Gallery",
        pw_properties_new(PW_KEY_MEDIA_TYPE, "Audio", PW_KEY_MEDIA_CATEGORY, "Playback",
                          PW_KEY_MEDIA_ROLE, "Movie", PW_KEY_APP_NAME, "Gallery",
                          PW_KEY_APP_ID, "org.denialwm.Gallery", PW_KEY_APP_ICON_NAME,
                          "org.denialwm.Gallery", PW_KEY_NODE_LATENCY, "2048/48000", NULL),
        &events, audio);
    if (!audio->stream) goto failed;
    uint8_t storage[1024];
    struct spa_pod_builder builder = SPA_POD_BUILDER_INIT(storage, sizeof(storage));
    const struct spa_pod *params[] = {spa_format_audio_raw_build(
        &builder, SPA_PARAM_EnumFormat,
        &SPA_AUDIO_INFO_RAW_INIT(.format = SPA_AUDIO_FORMAT_F32, .channels = CHANNELS, .rate = RATE,
                                 .position = {SPA_AUDIO_CHANNEL_FL, SPA_AUDIO_CHANNEL_FR}))};
    if (pw_stream_connect(audio->stream, PW_DIRECTION_OUTPUT, PW_ID_ANY,
                          PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS |
                              PW_STREAM_FLAG_INACTIVE,
                          params, 1) < 0)
        goto failed;
    if (pw_thread_loop_start(audio->loop) < 0) goto failed;
    return audio;
failed:
    gallery_audio_close(audio);
    return NULL;
}

void gallery_audio_play(GalleryAudio *audio, bool play) {
    pw_thread_loop_lock(audio->loop);
    if (audio->active != play) {
        audio->active = play;
        audio->heard_valid = false;
        pw_stream_set_active(audio->stream, play);
    }
    pw_thread_loop_unlock(audio->loop);
}

void gallery_audio_mute(GalleryAudio *audio, bool muted) {
    pw_thread_loop_lock(audio->loop);
    audio->muted = muted;
    pw_thread_loop_unlock(audio->loop);
}

/// Forgets what was not heard yet. The next samples begin at `time`.
void gallery_audio_flush(GalleryAudio *audio, int64_t time) {
    pw_thread_loop_lock(audio->loop);
    audio->head = audio->count = 0;
    audio->head_time = time;
    audio->heard_valid = false;
    pw_stream_flush(audio->stream, false);
    pw_thread_loop_unlock(audio->loop);
}

/// Adds samples, or silence for NULL; returns how many fit.
uint32_t gallery_audio_write(GalleryAudio *audio, const float *samples, uint32_t count) {
    pw_thread_loop_lock(audio->loop);
    count = SPA_MIN(count, RING - audio->count);
    uint32_t tail = (audio->head + audio->count) % RING;
    uint32_t first = SPA_MIN(count, RING - tail);
    const size_t size = CHANNELS * sizeof(float);
    if (samples) {
        memcpy(audio->ring + (size_t)tail * CHANNELS, samples, first * size);
        memcpy(audio->ring, samples + (size_t)first * CHANNELS, (count - first) * size);
    } else {
        memset(audio->ring + (size_t)tail * CHANNELS, 0, first * size);
        memset(audio->ring, 0, (count - first) * size);
    }
    audio->count += count;
    pw_thread_loop_unlock(audio->loop);
    return count;
}

/// Samples waiting in the ring, or -1 once the stream broke.
int32_t gallery_audio_waiting(GalleryAudio *audio) {
    pw_thread_loop_lock(audio->loop);
    int32_t waiting = audio->failed ? -1 : (int32_t)audio->count;
    pw_thread_loop_unlock(audio->loop);
    return waiting;
}

/// The time in the video of what is heard now. False while nothing is.
bool gallery_audio_heard(GalleryAudio *audio, int64_t *time) {
    pw_thread_loop_lock(audio->loop);
    uint64_t past = pw_stream_get_nsec(audio->stream) - audio->heard_at;
    bool valid = audio->heard_valid && past < 300000000;
    *time = audio->heard + (int64_t)(past / 1000);
    pw_thread_loop_unlock(audio->loop);
    return valid;
}
