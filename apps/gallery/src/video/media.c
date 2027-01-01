// A video file, read and decoded with FFmpeg. media.rs has the other side of
// these declarations.
//
// The decoder is the first that opens: the phone's own (V4L2), the graphics
// card's (VA-API), the CPU's. Both kinds of hardware leave a frame in a
// DMA-BUF, which goes to the compositor as it is.

#include <drm_fourcc.h>
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/display.h>
#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_drm.h>
#include <libavutil/opt.h>
#include <libavutil/pixdesc.h>
#include <libswresample/swresample.h>
#include <libswscale/swscale.h>
#include <math.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>

enum { AUDIO_RATE = 48000, AUDIO_CHANNELS = 2 };
enum { DECODER_V4L2, DECODER_VAAPI, DECODER_CPU, DECODER_NONE };
/// Frames kept beyond the decoder's own: queued, on screen, on the way back.
enum { HELD_FRAMES = 8 };
/// Damaged packets in a row before a stream counts as broken.
enum { MAX_ERRORS = 60 };

typedef struct {
    AVPacket **items;
    size_t capacity, head, count, bytes;
} Queue;

typedef struct {
    int64_t duration;
    int32_t width, height, rotation, has_audio, decoder;
} GalleryInfo;

typedef struct {
    int64_t pts, duration;
    uint64_t modifier;
    uint32_t fourcc;
    int32_t width, height, planes;
    int32_t fd[4];
    uint32_t offset[4], stride[4];
    int32_t matrix, full_range, transfer, primaries;
    AVFrame *frame;
} GalleryFrame;

typedef struct {
    AVFormatContext *format;
    AVStream *video, *audio;
    AVCodecContext *video_decoder, *audio_decoder;
    AVBufferRef *device;
    enum AVPixelFormat hardware_format;
    int decoder;
    char *render_node;
    Queue video_packets, audio_packets;
    AVFrame *video_frame, *audio_frame;
    struct SwsContext *scaler;
    SwrContext *resampler;
    AVChannelLayout resampled_layout;
    int resampled_format, resampled_rate;
    float *samples;
    int samples_capacity;
    int64_t start;
    int errors;
    bool at_end, video_drained, audio_drained;
    atomic_bool *stop;
} GalleryMedia;

static int push(Queue *queue, AVPacket *packet) {
    if (queue->count == queue->capacity) {
        size_t capacity = queue->capacity ? queue->capacity * 2 : 64;
        AVPacket **items = av_malloc_array(capacity, sizeof(*items));
        if (!items) return AVERROR(ENOMEM);
        for (size_t i = 0; i < queue->count; i++)
            items[i] = queue->items[(queue->head + i) % queue->capacity];
        av_free(queue->items);
        *queue = (Queue){items, capacity, 0, queue->count, queue->bytes};
    }
    queue->items[(queue->head + queue->count++) % queue->capacity] = packet;
    queue->bytes += (size_t)packet->size;
    return 0;
}

static AVPacket *pop(Queue *queue) {
    if (!queue->count) return NULL;
    AVPacket *packet = queue->items[queue->head];
    queue->head = (queue->head + 1) % queue->capacity;
    queue->count--;
    queue->bytes -= (size_t)packet->size;
    return packet;
}

static void empty(Queue *queue) {
    for (AVPacket *packet; (packet = pop(queue));) av_packet_free(&packet);
}

static int stopped(void *data) {
    atomic_bool *stop = data;
    return stop && atomic_load_explicit(stop, memory_order_relaxed);
}

static enum AVPixelFormat pick_format(AVCodecContext *decoder, const enum AVPixelFormat *offered) {
    const GalleryMedia *media = decoder->opaque;
    for (const enum AVPixelFormat *f = offered; *f != AV_PIX_FMT_NONE; f++)
        if (*f == media->hardware_format) return *f;
    for (const enum AVPixelFormat *f = offered; *f != AV_PIX_FMT_NONE; f++)
        if (!(av_pix_fmt_desc_get(*f)->flags & AV_PIX_FMT_FLAG_HWACCEL)) return *f;
    return AV_PIX_FMT_NONE;
}

static const AVCodec *codec_for(GalleryMedia *media, int decoder) {
    enum AVCodecID id = media->video->codecpar->codec_id;
    if (decoder == DECODER_V4L2) {
        char name[64];
        snprintf(name, sizeof(name), "%s_v4l2m2m", avcodec_get_name(id));
        return avcodec_find_decoder_by_name(name);
    }
    if (decoder == DECODER_CPU) return avcodec_find_decoder(id);
    // The first decoder of a codec need not be the one with VA-API: AV1's
    // is dav1d.
    const AVCodec *codec;
    for (void *at = NULL; (codec = av_codec_iterate(&at));) {
        if (codec->id != id || !av_codec_is_decoder(codec)) continue;
        const AVCodecHWConfig *config;
        for (int i = 0; (config = avcodec_get_hw_config(codec, i)); i++)
            if (config->device_type == AV_HWDEVICE_TYPE_VAAPI &&
                (config->methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX))
                return codec;
    }
    return NULL;
}

static int open_decoder(GalleryMedia *media, int decoder) {
    const AVCodec *codec = codec_for(media, decoder);
    if (!codec) return AVERROR_DECODER_NOT_FOUND;
    media->hardware_format = AV_PIX_FMT_NONE;
    if (decoder == DECODER_VAAPI) {
        if (!media->render_node) return AVERROR(ENODEV);
        int opened = av_hwdevice_ctx_create(&media->device, AV_HWDEVICE_TYPE_VAAPI,
                                            media->render_node, NULL, 0);
        if (opened < 0) return opened;
        media->hardware_format = AV_PIX_FMT_VAAPI;
    } else if (decoder == DECODER_V4L2) {
        media->hardware_format = AV_PIX_FMT_DRM_PRIME;
    }
    AVCodecContext *context = avcodec_alloc_context3(codec);
    if (!context) return AVERROR(ENOMEM);
    int result = avcodec_parameters_to_context(context, media->video->codecpar);
    if (result >= 0) {
        context->pkt_timebase = media->video->time_base;
        context->opaque = media;
        context->get_format = pick_format;
        if (decoder == DECODER_V4L2) {
            // The wrapper asks the driver for this format, and knows no
            // planar 10-bit one: some drivers then stay at 8 bits, clipped.
            const AVPixFmtDescriptor *stored = av_pix_fmt_desc_get(context->pix_fmt);
            if (stored && stored->comp[0].depth == 10) context->pix_fmt = AV_PIX_FMT_P010;
        }
        if (decoder == DECODER_VAAPI) {
            context->hw_device_ctx = av_buffer_ref(media->device);
            context->extra_hw_frames = HELD_FRAMES;
        }
        // All cores for the CPU's decoder; a hardware one needs none.
        context->thread_count = decoder == DECODER_CPU ? 0 : 1;
        result = avcodec_open2(context, codec, NULL);
    }
    if (result < 0) {
        avcodec_free_context(&context);
        av_buffer_unref(&media->device);
        return result;
    }
    media->video_decoder = context;
    media->decoder = decoder;
    return 0;
}

static int open_first(GalleryMedia *media, int from) {
    int result = AVERROR_DECODER_NOT_FOUND;
    for (int decoder = from; decoder < DECODER_NONE; decoder++)
        if ((result = open_decoder(media, decoder)) >= 0) return 0;
    return result;
}

void gallery_media_close(GalleryMedia *media) {
    if (!media) return;
    empty(&media->video_packets);
    empty(&media->audio_packets);
    av_free(media->video_packets.items);
    av_free(media->audio_packets.items);
    av_frame_free(&media->video_frame);
    av_frame_free(&media->audio_frame);
    avcodec_free_context(&media->video_decoder);
    avcodec_free_context(&media->audio_decoder);
    av_buffer_unref(&media->device);
    sws_free_context(&media->scaler);
    swr_free(&media->resampler);
    av_channel_layout_uninit(&media->resampled_layout);
    av_free(media->samples);
    av_free(media->render_node);
    avformat_close_input(&media->format);
    av_free(media);
}

/// Opens `path` without sound for a still. `render_node` is the graphics card
/// the frames are for, NULL to decode on the CPU. `stop` ends a slow read.
int gallery_media_open(const char *path, const char *render_node, bool hardware, bool sound,
                       atomic_bool *stop, GalleryMedia **opened) {
    av_log_set_level(AV_LOG_FATAL);
    GalleryMedia *media = av_mallocz(sizeof(*media));
    if (!media) return AVERROR(ENOMEM);
    media->stop = stop;
    int result = AVERROR(ENOMEM);
    media->video_frame = av_frame_alloc();
    media->audio_frame = av_frame_alloc();
    media->format = avformat_alloc_context();
    if (!media->video_frame || !media->audio_frame || !media->format) goto failed;
    if (render_node && !(media->render_node = av_strdup(render_node))) goto failed;
    media->format->interrupt_callback = (AVIOInterruptCB){stopped, stop};
    // Files only: a playlist must not reach for the network.
    av_opt_set(media->format, "protocol_whitelist", "file", 0);
    if ((result = avformat_open_input(&media->format, path, NULL, NULL)) < 0) goto failed;
    if ((result = avformat_find_stream_info(media->format, NULL)) < 0) goto failed;
    result = av_find_best_stream(media->format, AVMEDIA_TYPE_VIDEO, -1, -1, NULL, 0);
    if (result < 0) goto failed;
    media->video = media->format->streams[result];
    if ((result = open_first(media, hardware ? DECODER_V4L2 : DECODER_CPU)) < 0) goto failed;
    if (sound) {
        const AVCodec *codec = NULL;
        int stream = av_find_best_stream(media->format, AVMEDIA_TYPE_AUDIO, -1,
                                         media->video->index, &codec, 0);
        if (stream >= 0 && codec && (media->audio_decoder = avcodec_alloc_context3(codec))) {
            media->audio = media->format->streams[stream];
            media->audio_decoder->pkt_timebase = media->audio->time_base;
            if (avcodec_parameters_to_context(media->audio_decoder, media->audio->codecpar) < 0 ||
                avcodec_open2(media->audio_decoder, codec, NULL) < 0) {
                // A video whose sound nothing decodes plays without it.
                avcodec_free_context(&media->audio_decoder);
                media->audio = NULL;
            }
        }
    }
    for (unsigned i = 0; i < media->format->nb_streams; i++) {
        AVStream *stream = media->format->streams[i];
        if (stream != media->video && stream != media->audio) stream->discard = AVDISCARD_ALL;
    }
    media->start = media->format->start_time == AV_NOPTS_VALUE ? 0 : media->format->start_time;
    *opened = media;
    return 0;
failed:
    gallery_media_close(media);
    return result;
}

void gallery_media_info(const GalleryMedia *media, GalleryInfo *info) {
    const AVCodecParameters *video = media->video->codecpar;
    double width = video->width, height = video->height;
    AVRational aspect = av_guess_sample_aspect_ratio(media->format, media->video, NULL);
    if (aspect.num > 0 && aspect.den > 0) width *= av_q2d(aspect);
    int rotation = 0;
    const AVPacketSideData *matrix = av_packet_side_data_get(
        video->coded_side_data, video->nb_coded_side_data, AV_PKT_DATA_DISPLAYMATRIX);
    if (matrix && matrix->size >= 9 * sizeof(int32_t)) {
        double angle = av_display_rotation_get((const int32_t *)matrix->data);
        // Clockwise, in quarter turns; the angle is counterclockwise.
        if (angle == angle) rotation = (((int)lrint(-angle / 90.0) % 4) + 4) % 4 * 90;
    }
    bool turned = rotation % 180 != 0;
    *info = (GalleryInfo){
        .duration = media->format->duration == AV_NOPTS_VALUE ? 0 : media->format->duration,
        .width = (int32_t)lrint(turned ? height : width),
        .height = (int32_t)lrint(turned ? width : height),
        .rotation = rotation,
        .has_audio = media->audio != NULL,
        .decoder = media->decoder,
    };
}

/// Reads one packet into the queues: 1, or 0 at the end of the file.
int gallery_media_read(GalleryMedia *media) {
    if (media->at_end) return 0;
    AVPacket *packet = av_packet_alloc();
    if (!packet) return AVERROR(ENOMEM);
    int result = av_read_frame(media->format, packet);
    if (result < 0) {
        av_packet_free(&packet);
        if (stopped(media->stop)) return AVERROR_EXIT;
        // A file cut short plays up to where it was cut.
        media->at_end = true;
        return 0;
    }
    Queue *queue = packet->stream_index == media->video->index ? &media->video_packets
                   : media->audio && packet->stream_index == media->audio->index
                       ? &media->audio_packets
                       : NULL;
    if (!queue || push(queue, packet) < 0) av_packet_free(&packet);
    return 1;
}

size_t gallery_media_video_bytes(const GalleryMedia *media) { return media->video_packets.bytes; }

/// Leaves out the frames no other needs, for a decoder that is behind.
void gallery_media_hurry(GalleryMedia *media, bool hurry) {
    media->video_decoder->skip_frame = hurry ? AVDISCARD_NONREF : AVDISCARD_DEFAULT;
}

/// The next frame of `decoder` into `frame`: 1; 0 when it needs a packet
/// read; 2 after the last one.
static int decode(GalleryMedia *media, AVCodecContext *decoder, Queue *queue, bool *drained,
                  AVFrame *frame) {
    for (;;) {
        int result = avcodec_receive_frame(decoder, frame);
        if (result == 0) {
            media->errors = 0;
            return 1;
        }
        if (result == AVERROR_EOF) return 2;
        if (result != AVERROR(EAGAIN) && ++media->errors > MAX_ERRORS) return result;
        if (*drained) {
            if (result == AVERROR(EAGAIN)) return 2;
            continue;
        }
        AVPacket *packet = pop(queue);
        if (!packet && !media->at_end) return 0;
        if (!packet) *drained = true;
        result = avcodec_send_packet(decoder, packet);
        av_packet_free(&packet);
        if (result < 0 && result != AVERROR_EOF && ++media->errors > MAX_ERRORS) return result;
    }
}

static int64_t microseconds(int64_t time, const AVStream *stream) {
    return av_rescale_q(time, stream->time_base, AV_TIME_BASE_Q);
}

/// Names the DMA-BUFs of a DRM_PRIME frame. VA-API describes the planes as
/// layers of one color each.
static bool describe(const AVFrame *source, GalleryFrame *out) {
    const AVDRMFrameDescriptor *drm = (const AVDRMFrameDescriptor *)source->data[0];
    uint32_t first = drm->layers[0].format;
    if (drm->nb_layers == 1) {
        out->fourcc = first;
    } else if (drm->nb_layers == 2 && first == DRM_FORMAT_R8) {
        out->fourcc = DRM_FORMAT_NV12;
    } else if (drm->nb_layers == 2 && first == DRM_FORMAT_R16) {
        out->fourcc = DRM_FORMAT_P010;
    } else {
        return false;
    }
    int planes = 0;
    for (int l = 0; l < drm->nb_layers; l++) {
        for (int p = 0; p < drm->layers[l].nb_planes; p++) {
            if (planes == 4) return false;
            const AVDRMPlaneDescriptor *plane = &drm->layers[l].planes[p];
            out->fd[planes] = drm->objects[plane->object_index].fd;
            out->offset[planes] = (uint32_t)plane->offset;
            out->stride[planes++] = (uint32_t)plane->pitch;
        }
    }
    out->planes = planes;
    out->modifier = drm->objects[0].format_modifier;
    return planes > 0;
}

void gallery_frame_free(AVFrame *frame) { av_frame_free(&frame); }

/// The next picture, as `decode` answers. `planes` is 0 when it is in no
/// DMA-BUF, and gallery_media_convert has to make one of it.
int gallery_media_video(GalleryMedia *media, GalleryFrame *out) {
    int result = decode(media, media->video_decoder, &media->video_packets, &media->video_drained,
                        media->video_frame);
    if (result != 1) return result;
    AVFrame *frame = media->video_frame;
    const AVCodecParameters *stream = media->video->codecpar;
    int64_t pts = frame->best_effort_timestamp;
    int64_t duration = frame->duration;
    if (duration <= 0) {
        AVRational rate = av_guess_frame_rate(media->format, media->video, NULL);
        if (rate.num > 0) duration = av_rescale_q(1, av_inv_q(rate), media->video->time_base);
    }
#define NAMED(field, unknown) (frame->field != unknown ? frame->field : stream->field)
    *out = (GalleryFrame){
        .pts = pts == AV_NOPTS_VALUE ? INT64_MIN : microseconds(pts, media->video) - media->start,
        .duration = microseconds(duration, media->video),
        .width = frame->width,
        .height = frame->height,
        .matrix = frame->colorspace != AVCOL_SPC_UNSPECIFIED ? frame->colorspace
                                                             : stream->color_space,
        .full_range = NAMED(color_range, AVCOL_RANGE_UNSPECIFIED) == AVCOL_RANGE_JPEG,
        .transfer = NAMED(color_trc, AVCOL_TRC_UNSPECIFIED),
        .primaries = NAMED(color_primaries, AVCOL_PRI_UNSPECIFIED),
    };
#undef NAMED
    if (!(out->frame = av_frame_alloc())) return AVERROR(ENOMEM);
    if (frame->format == AV_PIX_FMT_VAAPI) {
        out->frame->format = AV_PIX_FMT_DRM_PRIME;
        // Reading waits until the card is done with the frame.
        if (av_hwframe_map(out->frame, frame, AV_HWFRAME_MAP_READ | AV_HWFRAME_MAP_DIRECT) >= 0 &&
            describe(out->frame, out)) {
            av_frame_unref(frame);
            return 1;
        }
        out->planes = 0;
        av_frame_unref(out->frame);
    }
    av_frame_move_ref(out->frame, frame);
    if (out->frame->format == AV_PIX_FMT_DRM_PRIME && !describe(out->frame, out)) out->planes = 0;
    return 1;
}

static void keep(void *opaque, uint8_t *data) {}

/// Draws `frame` as 32-bit BGR at `width` by `height` into `pixels`. HDR keeps
/// its transfer function and primaries, unless `sdr`: then it is mapped to
/// sRGB.
int gallery_media_convert(GalleryMedia *media, const GalleryFrame *picture, uint8_t *pixels,
                          int stride, int width, int height, bool sdr) {
    AVFrame *source = av_frame_alloc(), *target = av_frame_alloc();
    int result = AVERROR(ENOMEM);
    if (!source || !target) goto done;
    if (picture->frame->hw_frames_ctx) {
        if ((result = av_hwframe_transfer_data(source, picture->frame, 0)) < 0) goto done;
    } else if (picture->frame->format == AV_PIX_FMT_DRM_PRIME) {
        result = AVERROR(ENOSYS);
        goto done;
    } else if ((result = av_frame_ref(source, picture->frame)) < 0) {
        goto done;
    }
    source->colorspace = picture->matrix;
    source->color_range = picture->full_range ? AVCOL_RANGE_JPEG : AVCOL_RANGE_MPEG;
    source->color_trc = picture->transfer;
    source->color_primaries = picture->primaries;
    // Decoders that leave the matrix open mean the size's usual one.
    if (source->colorspace == AVCOL_SPC_UNSPECIFIED)
        source->colorspace = source->height >= 720 ? AVCOL_SPC_BT709 : AVCOL_SPC_SMPTE170M;
    bool hdr = source->color_trc == AVCOL_TRC_SMPTE2084 || source->color_trc == AVCOL_TRC_ARIB_STD_B67;
    target->format = AV_PIX_FMT_BGR0;
    target->width = width;
    target->height = height;
    target->colorspace = AVCOL_SPC_RGB;
    target->color_range = AVCOL_RANGE_JPEG;
    target->color_trc = hdr && sdr ? AVCOL_TRC_IEC61966_2_1 : source->color_trc;
    target->color_primaries = hdr && sdr ? AVCOL_PRI_BT709 : source->color_primaries;
    target->data[0] = pixels;
    target->linesize[0] = stride;
    result = AVERROR(ENOMEM);
    if (!(target->buf[0] = av_buffer_create(pixels, (size_t)stride * height, keep, NULL, 0)))
        goto done;
    if (!media->scaler) {
        if (!(media->scaler = sws_alloc_context())) goto done;
        media->scaler->flags = SWS_BILINEAR;
        media->scaler->threads = 0;
    }
    result = sws_scale_frame(media->scaler, target, source);
done:
    av_frame_free(&source);
    av_frame_free(&target);
    return result < 0 ? result : 0;
}

/// The next piece of sound, as `decode` answers: stereo floats at 48 kHz that
/// stay valid until the next call.
int gallery_media_audio(GalleryMedia *media, const float **samples, int *count, int64_t *pts) {
    *count = 0;
    AVFrame *frame = media->audio_frame;
    int result = decode(media, media->audio_decoder, &media->audio_packets, &media->audio_drained,
                        frame);
    if (result != 1) return result;
    if (!media->resampler || media->resampled_format != frame->format ||
        media->resampled_rate != frame->sample_rate ||
        av_channel_layout_compare(&media->resampled_layout, &frame->ch_layout) != 0) {
        AVChannelLayout stereo = AV_CHANNEL_LAYOUT_STEREO;
        swr_free(&media->resampler);
        result = swr_alloc_set_opts2(&media->resampler, &stereo, AV_SAMPLE_FMT_FLT, AUDIO_RATE,
                                     &frame->ch_layout, frame->format, frame->sample_rate, 0, NULL);
        if (result < 0 || (result = swr_init(media->resampler)) < 0 ||
            (result = av_channel_layout_copy(&media->resampled_layout, &frame->ch_layout)) < 0) {
            swr_free(&media->resampler);
            return result;
        }
        media->resampled_format = frame->format;
        media->resampled_rate = frame->sample_rate;
    }
    int64_t waiting = swr_get_delay(media->resampler, AV_TIME_BASE);
    int room = swr_get_out_samples(media->resampler, frame->nb_samples);
    if (room > media->samples_capacity) {
        av_free(media->samples);
        media->samples = av_malloc_array((size_t)room, AUDIO_CHANNELS * sizeof(float));
        media->samples_capacity = media->samples ? room : 0;
        if (!media->samples) return AVERROR(ENOMEM);
    }
    uint8_t *out = (uint8_t *)media->samples;
    int made = swr_convert(media->resampler, &out, room, (const uint8_t **)frame->extended_data,
                           frame->nb_samples);
    if (made < 0) return made;
    *samples = media->samples;
    *count = made;
    *pts = frame->best_effort_timestamp == AV_NOPTS_VALUE
               ? INT64_MIN
               : microseconds(frame->best_effort_timestamp, media->audio) - media->start - waiting;
    return 1;
}

/// Goes to the last whole picture at or before `time`; what follows it up to
/// `time` is still decoded.
int gallery_media_seek(GalleryMedia *media, int64_t time) {
    int64_t target = time + media->start;
    int result = avformat_seek_file(media->format, -1, INT64_MIN, target, target, 0);
    if (result < 0) result = avformat_seek_file(media->format, -1, INT64_MIN, target, INT64_MAX, 0);
    if (result < 0) return result;
    empty(&media->video_packets);
    empty(&media->audio_packets);
    avcodec_flush_buffers(media->video_decoder);
    if (media->audio_decoder) avcodec_flush_buffers(media->audio_decoder);
    swr_free(&media->resampler);
    media->at_end = media->video_drained = media->audio_drained = false;
    media->errors = 0;
    return 0;
}

/// Goes on with the next kind of decoder, from the start of the file.
int gallery_media_next_decoder(GalleryMedia *media) {
    int next = media->decoder + 1;
    avcodec_free_context(&media->video_decoder);
    av_buffer_unref(&media->device);
    int result = open_first(media, next);
    return result < 0 ? result : gallery_media_seek(media, 0);
}

void gallery_media_error(int error, char *text, size_t size) { av_strerror(error, text, size); }
