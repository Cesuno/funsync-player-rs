#define _POSIX_C_SOURCE 200809L

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/avutil.h>
#include <libavutil/imgutils.h>
#include <libavutil/mathematics.h>
#include <libswscale/swscale.h>
#include <math.h>
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    uint8_t *rgba;
    uint32_t width;
    uint32_t height;
    double duration_secs;
} FunsyncThumbBuffer;

typedef struct {
    char *path;
    AVFormatContext *fmt_ctx;
    AVCodecContext *codec_ctx;
    struct SwsContext *sws_ctx;
    AVPacket *pkt;
    AVFrame *frame;
    int vidx;
    int sws_src_w;
    int sws_src_h;
    int sws_src_fmt;
    int sws_dst_w;
    int sws_dst_h;
    double last_decoded_pts;
    int has_last_pts;
} FunsyncTimelineSession;

static pthread_once_t g_log_once = PTHREAD_ONCE_INIT;

static void init_quiet_log(void) {
    av_log_set_level(AV_LOG_QUIET);
}

static void ensure_quiet_log(void) {
    pthread_once(&g_log_once, init_quiet_log);
}

void funsync_thumb_free_buffer(FunsyncThumbBuffer *buf) {
    if (!buf) {
        return;
    }
    free(buf->rgba);
    buf->rgba = NULL;
    buf->width = 0;
    buf->height = 0;
    buf->duration_secs = 0.0;
}

static double compute_duration_secs(const AVFormatContext *fmt_ctx, const AVStream *stream) {
    if (fmt_ctx && fmt_ctx->duration != AV_NOPTS_VALUE && fmt_ctx->duration > 0) {
        return (double)fmt_ctx->duration / (double)AV_TIME_BASE;
    }
    if (stream && stream->duration != AV_NOPTS_VALUE && stream->duration > 0) {
        return (double)stream->duration * av_q2d(stream->time_base);
    }
    return 0.0;
}

static double frame_pts_secs(const AVFrame *frame, const AVStream *stream) {
    int64_t ts = frame->best_effort_timestamp;
    if (ts == AV_NOPTS_VALUE) {
        ts = frame->pts;
    }
    if (ts == AV_NOPTS_VALUE) {
        return -1.0;
    }
    if (stream && stream->start_time != AV_NOPTS_VALUE) {
        ts -= stream->start_time;
    }
    return (double)ts * av_q2d(stream->time_base);
}

static int seek_stream_secs(AVFormatContext *fmt_ctx, AVCodecContext *codec_ctx, int vidx, double time_secs) {
    AVStream *st = fmt_ctx->streams[vidx];
    if (time_secs < 0.0) {
        time_secs = 0.0;
    }
    int64_t ts = av_rescale_q((int64_t)(time_secs * (double)AV_TIME_BASE), AV_TIME_BASE_Q, st->time_base);
    if (st->start_time != AV_NOPTS_VALUE) {
        ts += st->start_time;
    }
    int rc = av_seek_frame(fmt_ctx, vidx, ts, AVSEEK_FLAG_BACKWARD);
    avcodec_flush_buffers(codec_ctx);
    return rc;
}

static int open_video_input(
    const char *path,
    int thread_count,
    int fast_probe,
    AVFormatContext **out_fmt,
    AVCodecContext **out_codec,
    int *out_vidx
) {
    ensure_quiet_log();
    *out_fmt = NULL;
    *out_codec = NULL;
    *out_vidx = -1;

    AVFormatContext *fmt_ctx = avformat_alloc_context();
    if (!fmt_ctx) {
        return -1;
    }
    if (fast_probe) {
        fmt_ctx->probesize = 262144;
        fmt_ctx->max_analyze_duration = 500000;
    }

    if (avformat_open_input(&fmt_ctx, path, NULL, NULL) < 0) {
        return -1;
    }
    if (avformat_find_stream_info(fmt_ctx, NULL) < 0) {
        avformat_close_input(&fmt_ctx);
        return -1;
    }

    const AVCodec *codec = NULL;
    int vidx = av_find_best_stream(fmt_ctx, AVMEDIA_TYPE_VIDEO, -1, -1, &codec, 0);
    if (vidx < 0 || !codec) {
        avformat_close_input(&fmt_ctx);
        return -1;
    }

    for (unsigned i = 0; i < fmt_ctx->nb_streams; i++) {
        if ((int)i != vidx) {
            fmt_ctx->streams[i]->discard = AVDISCARD_ALL;
        }
    }

    AVCodecContext *codec_ctx = avcodec_alloc_context3(codec);
    if (!codec_ctx) {
        avformat_close_input(&fmt_ctx);
        return -1;
    }
    if (avcodec_parameters_to_context(codec_ctx, fmt_ctx->streams[vidx]->codecpar) < 0) {
        avcodec_free_context(&codec_ctx);
        avformat_close_input(&fmt_ctx);
        return -1;
    }

    codec_ctx->thread_count = thread_count;
    codec_ctx->flags2 |= AV_CODEC_FLAG2_FAST;

    if (avcodec_open2(codec_ctx, codec, NULL) < 0) {
        avcodec_free_context(&codec_ctx);
        avformat_close_input(&fmt_ctx);
        return -1;
    }

    *out_fmt = fmt_ctx;
    *out_codec = codec_ctx;
    *out_vidx = vidx;
    return 0;
}

static int decode_next_frame(
    AVFormatContext *fmt_ctx,
    AVCodecContext *codec_ctx,
    int vidx,
    AVPacket *pkt,
    AVFrame *frame,
    int max_packets
) {
    int packets_seen = 0;
    while (packets_seen < max_packets) {
        int r = av_read_frame(fmt_ctx, pkt);
        if (r < 0) {
            break;
        }
        if (pkt->stream_index != vidx) {
            av_packet_unref(pkt);
            continue;
        }
        packets_seen++;
        int send_rc = avcodec_send_packet(codec_ctx, pkt);
        av_packet_unref(pkt);
        if (send_rc < 0 && send_rc != AVERROR(EAGAIN)) {
            continue;
        }
        if (avcodec_receive_frame(codec_ctx, frame) == 0) {
            return 0;
        }
    }

    /* Flush any buffered frame when hitting EOF */
    if (avcodec_send_packet(codec_ctx, NULL) == 0) {
        if (avcodec_receive_frame(codec_ctx, frame) == 0) {
            return 0;
        }
    }
    return -1;
}

static int decode_frame_at_target(
    AVFormatContext *fmt_ctx,
    AVCodecContext *codec_ctx,
    int vidx,
    AVPacket *pkt,
    AVFrame *out_frame,
    double target_secs,
    int max_packets,
    double *out_pts_secs
) {
    AVStream *st = fmt_ctx->streams[vidx];
    AVFrame *tmp = av_frame_alloc();
    AVFrame *best = av_frame_alloc();
    if (!tmp || !best) {
        av_frame_free(&tmp);
        av_frame_free(&best);
        return -1;
    }

    int have_best = 0;
    double best_pts = -1.0;
    int packets_seen = 0;

    while (packets_seen < max_packets) {
        int r = av_read_frame(fmt_ctx, pkt);
        if (r < 0) {
            break;
        }
        if (pkt->stream_index != vidx) {
            av_packet_unref(pkt);
            continue;
        }
        packets_seen++;
        int send_rc = avcodec_send_packet(codec_ctx, pkt);
        av_packet_unref(pkt);
        if (send_rc < 0 && send_rc != AVERROR(EAGAIN)) {
            continue;
        }
        while (avcodec_receive_frame(codec_ctx, tmp) == 0) {
            double pts = frame_pts_secs(tmp, st);
            if (pts < 0.0 || pts >= target_secs - 0.02) {
                av_frame_unref(out_frame);
                av_frame_move_ref(out_frame, tmp);
                if (out_pts_secs) {
                    *out_pts_secs = pts;
                }
                av_frame_free(&tmp);
                av_frame_free(&best);
                return 0;
            }
            av_frame_unref(best);
            av_frame_move_ref(best, tmp);
            have_best = 1;
            best_pts = pts;
        }
    }

    if (avcodec_send_packet(codec_ctx, NULL) == 0) {
        while (avcodec_receive_frame(codec_ctx, tmp) == 0) {
            double pts = frame_pts_secs(tmp, st);
            if (pts < 0.0 || pts >= target_secs - 0.02) {
                av_frame_unref(out_frame);
                av_frame_move_ref(out_frame, tmp);
                if (out_pts_secs) {
                    *out_pts_secs = pts;
                }
                av_frame_free(&tmp);
                av_frame_free(&best);
                avcodec_flush_buffers(codec_ctx);
                return 0;
            }
            av_frame_unref(best);
            av_frame_move_ref(best, tmp);
            have_best = 1;
            best_pts = pts;
        }
        avcodec_flush_buffers(codec_ctx);
    }

    av_frame_free(&tmp);
    if (have_best) {
        av_frame_unref(out_frame);
        av_frame_move_ref(out_frame, best);
        if (out_pts_secs) {
            *out_pts_secs = best_pts;
        }
        av_frame_free(&best);
        return 0;
    }

    av_frame_free(&best);
    return -1;
}

static void compute_scaled_dims(int src_w, int src_h, int dst_w, int *out_w, int *out_h) {
    if (src_w <= 0 || src_h <= 0) {
        *out_w = dst_w;
        *out_h = 180;
        return;
    }
    int h = (int)llround((double)src_h * (double)dst_w / (double)src_w);
    h = (h + 1) & ~1;
    if (h < 2) {
        h = 2;
    }
    *out_w = dst_w;
    *out_h = h;
}

static void compute_fit_tile_dims(
    int src_w,
    int src_h,
    int tile_w,
    int tile_h,
    int *fit_w,
    int *fit_h,
    int *pad_x,
    int *pad_y
) {
    if (src_w <= 0 || src_h <= 0) {
        *fit_w = tile_w;
        *fit_h = tile_h;
        *pad_x = 0;
        *pad_y = 0;
        return;
    }
    double scale_w = (double)tile_w / (double)src_w;
    double scale_h = (double)tile_h / (double)src_h;
    double s = scale_w < scale_h ? scale_w : scale_h;
    int fw = (int)llround((double)src_w * s);
    int fh = (int)llround((double)src_h * s);
    if (fw < 1) fw = 1;
    if (fh < 1) fh = 1;
    if (fw > tile_w) fw = tile_w;
    if (fh > tile_h) fh = tile_h;
    *fit_w = fw;
    *fit_h = fh;
    *pad_x = (tile_w - fw) / 2;
    *pad_y = (tile_h - fh) / 2;
}

static int scale_frame_to_new_rgba(
    const AVFrame *frame,
    int dst_w,
    int dst_h,
    struct SwsContext **cached_sws,
    int *cached_sw,
    int *cached_sh,
    int *cached_fmt,
    int *cached_dw,
    int *cached_dh,
    uint8_t **out_rgba
) {
    if (!frame || frame->width <= 0 || frame->height <= 0 || frame->format == AV_PIX_FMT_NONE) {
        return -1;
    }

    struct SwsContext *local_sws = NULL;
    struct SwsContext **sws_ptr = cached_sws ? cached_sws : &local_sws;

    if (!*sws_ptr || !cached_sw || *cached_sw != frame->width || *cached_sh != frame->height ||
        *cached_fmt != frame->format || *cached_dw != dst_w || *cached_dh != dst_h) {
        *sws_ptr = sws_getCachedContext(
            *sws_ptr,
            frame->width,
            frame->height,
            (enum AVPixelFormat)frame->format,
            dst_w,
            dst_h,
            AV_PIX_FMT_RGBA,
            SWS_FAST_BILINEAR,
            NULL,
            NULL,
            NULL
        );
        if (!*sws_ptr) {
            return -1;
        }
        if (cached_sw) {
            *cached_sw = frame->width;
            *cached_sh = frame->height;
            *cached_fmt = frame->format;
            *cached_dw = dst_w;
            *cached_dh = dst_h;
        }
    }

    size_t buf_size = (size_t)dst_w * (size_t)dst_h * 4;
    uint8_t *rgba = (uint8_t *)malloc(buf_size);
    if (!rgba) {
        if (local_sws) sws_freeContext(local_sws);
        return -1;
    }

    uint8_t *dst_slices[4] = { rgba, NULL, NULL, NULL };
    int dst_linesizes[4] = { dst_w * 4, 0, 0, 0 };
    sws_scale(
        *sws_ptr,
        (const uint8_t * const *)frame->data,
        frame->linesize,
        0,
        frame->height,
        dst_slices,
        dst_linesizes
    );

    if (local_sws) {
        sws_freeContext(local_sws);
    }
    *out_rgba = rgba;
    return 0;
}

int funsync_thumb_extract_frame(
    const char *path,
    double time_secs,
    int accurate,
    int dst_width,
    int thread_count,
    FunsyncThumbBuffer *out
) {
    if (!path || !out || dst_width <= 0) {
        return -1;
    }
    memset(out, 0, sizeof(*out));

    AVFormatContext *fmt_ctx = NULL;
    AVCodecContext *codec_ctx = NULL;
    int vidx = -1;
    if (open_video_input(path, thread_count > 0 ? thread_count : 1, !accurate, &fmt_ctx, &codec_ctx, &vidx) < 0) {
        return -1;
    }

    AVStream *st = fmt_ctx->streams[vidx];
    double dur = compute_duration_secs(fmt_ctx, st);
    out->duration_secs = dur;

    double target = time_secs;
    if (target < 0.0) {
        double d = dur > 0.0 ? dur : 30.0;
        target = fmin(15.0, fmax(1.0, d * 0.15));
    }

    AVPacket *pkt = av_packet_alloc();
    AVFrame *frame = av_frame_alloc();
    if (!pkt || !frame) {
        av_packet_free(&pkt);
        av_frame_free(&frame);
        avcodec_free_context(&codec_ctx);
        avformat_close_input(&fmt_ctx);
        return -1;
    }

    int got_frame = 0;
    if (!accurate) {
        codec_ctx->skip_frame = AVDISCARD_NONKEY;
        seek_stream_secs(fmt_ctx, codec_ctx, vidx, target);
        if (decode_next_frame(fmt_ctx, codec_ctx, vidx, pkt, frame, 512) == 0) {
            got_frame = 1;
        } else {
            /* Fallback: retry from start with normal frame decoding in case stream has sparse/unflagged keyframes */
            codec_ctx->skip_frame = AVDISCARD_DEFAULT;
            seek_stream_secs(fmt_ctx, codec_ctx, vidx, 0.0);
            if (decode_next_frame(fmt_ctx, codec_ctx, vidx, pkt, frame, 512) == 0) {
                got_frame = 1;
            }
        }
    } else {
        codec_ctx->skip_frame = AVDISCARD_DEFAULT;
        seek_stream_secs(fmt_ctx, codec_ctx, vidx, target);
        if (decode_frame_at_target(fmt_ctx, codec_ctx, vidx, pkt, frame, target, 8192, NULL) == 0) {
            got_frame = 1;
        }
    }

    int rc = -1;
    if (got_frame) {
        int out_w = 0, out_h = 0;
        compute_scaled_dims(frame->width, frame->height, dst_width, &out_w, &out_h);
        if (scale_frame_to_new_rgba(frame, out_w, out_h, NULL, NULL, NULL, NULL, NULL, NULL, &out->rgba) == 0) {
            out->width = (uint32_t)out_w;
            out->height = (uint32_t)out_h;
            rc = 0;
        }
    }

    av_packet_free(&pkt);
    av_frame_free(&frame);
    avcodec_free_context(&codec_ctx);
    avformat_close_input(&fmt_ctx);
    return rc;
}

int funsync_thumb_extract_timeline_sheet(
    const char *path,
    double dur_hint,
    int cols,
    int rows,
    int tile_w,
    int tile_h,
    FunsyncThumbBuffer *out
) {
    if (!path || !out || cols <= 0 || rows <= 0 || tile_w <= 0 || tile_h <= 0) {
        return -1;
    }
    memset(out, 0, sizeof(*out));

    AVFormatContext *fmt_ctx = NULL;
    AVCodecContext *codec_ctx = NULL;
    int vidx = -1;
    if (open_video_input(path, 2, 1, &fmt_ctx, &codec_ctx, &vidx) < 0) {
        return -1;
    }

    AVStream *st = fmt_ctx->streams[vidx];
    double dur = compute_duration_secs(fmt_ctx, st);
    if (dur <= 0.0) {
        dur = dur_hint > 0.0 ? dur_hint : 30.0;
    }
    out->duration_secs = dur;

    codec_ctx->skip_frame = AVDISCARD_NONKEY;

    int total_tiles = cols * rows;
    int sheet_w = cols * tile_w;
    int sheet_h = rows * tile_h;
    int sheet_stride = sheet_w * 4;
    uint8_t *sheet = (uint8_t *)calloc((size_t)sheet_h, (size_t)sheet_stride);
    if (!sheet) {
        avcodec_free_context(&codec_ctx);
        avformat_close_input(&fmt_ctx);
        return -1;
    }

    AVPacket *pkt = av_packet_alloc();
    AVFrame *frame = av_frame_alloc();
    if (!pkt || !frame) {
        free(sheet);
        av_packet_free(&pkt);
        av_frame_free(&frame);
        avcodec_free_context(&codec_ctx);
        avformat_close_input(&fmt_ctx);
        return -1;
    }

    struct SwsContext *sws = NULL;
    int sws_sw = 0, sws_sh = 0, sws_fmt = AV_PIX_FMT_NONE;
    int fit_w = tile_w, fit_h = tile_h, pad_x = 0, pad_y = 0;
    int any_tile = 0;
    int last_good_idx = -1;

    for (int i = 0; i < total_tiles; i++) {
        double denom = (double)(total_tiles > 1 ? total_tiles - 1 : 1);
        double pct = 0.02 + ((double)i / denom) * 0.96;
        double ts = dur * pct;
        if (ts < 0.05) ts = 0.05;

        seek_stream_secs(fmt_ctx, codec_ctx, vidx, ts);
        int got = (decode_next_frame(fmt_ctx, codec_ctx, vidx, pkt, frame, 256) == 0);
        if (!got && i == 0) {
            /* If keyframe-only decode yielded nothing at all, retry from 0 with full decode */
            codec_ctx->skip_frame = AVDISCARD_DEFAULT;
            seek_stream_secs(fmt_ctx, codec_ctx, vidx, 0.0);
            got = (decode_next_frame(fmt_ctx, codec_ctx, vidx, pkt, frame, 256) == 0);
        }

        int col = i % cols;
        int row = i / cols;

        if (got && frame->width > 0 && frame->height > 0 && frame->format != AV_PIX_FMT_NONE) {
            if (!sws || sws_sw != frame->width || sws_sh != frame->height || sws_fmt != frame->format) {
                compute_fit_tile_dims(frame->width, frame->height, tile_w, tile_h, &fit_w, &fit_h, &pad_x, &pad_y);
                sws = sws_getCachedContext(
                    sws,
                    frame->width,
                    frame->height,
                    (enum AVPixelFormat)frame->format,
                    fit_w,
                    fit_h,
                    AV_PIX_FMT_RGBA,
                    SWS_FAST_BILINEAR,
                    NULL,
                    NULL,
                    NULL
                );
                if (!sws) {
                    continue;
                }
                sws_sw = frame->width;
                sws_sh = frame->height;
                sws_fmt = frame->format;
            }

            int dst_x = col * tile_w + pad_x;
            int dst_y = row * tile_h + pad_y;
            uint8_t *dst_ptr = sheet + ((size_t)dst_y * (size_t)sheet_stride) + ((size_t)dst_x * 4);
            uint8_t *dst_slices[4] = { dst_ptr, NULL, NULL, NULL };
            int dst_linesizes[4] = { sheet_stride, 0, 0, 0 };
            sws_scale(
                sws,
                (const uint8_t * const *)frame->data,
                frame->linesize,
                0,
                frame->height,
                dst_slices,
                dst_linesizes
            );
            av_frame_unref(frame);
            any_tile = 1;
            last_good_idx = i;
        } else if (last_good_idx >= 0) {
            /* Copy previous valid tile near EOF instead of leaving black tail tile */
            int prev_col = last_good_idx % cols;
            int prev_row = last_good_idx / cols;
            for (int y = 0; y < tile_h; y++) {
                const uint8_t *src_row = sheet +
                    ((size_t)(prev_row * tile_h + y) * (size_t)sheet_stride) +
                    ((size_t)(prev_col * tile_w) * 4);
                uint8_t *dst_row = sheet +
                    ((size_t)(row * tile_h + y) * (size_t)sheet_stride) +
                    ((size_t)(col * tile_w) * 4);
                memcpy(dst_row, src_row, (size_t)tile_w * 4);
            }
        }
    }

    if (sws) {
        sws_freeContext(sws);
    }
    av_packet_free(&pkt);
    av_frame_free(&frame);
    avcodec_free_context(&codec_ctx);
    avformat_close_input(&fmt_ctx);

    if (!any_tile) {
        free(sheet);
        return -1;
    }

    out->rgba = sheet;
    out->width = (uint32_t)sheet_w;
    out->height = (uint32_t)sheet_h;
    return 0;
}

int funsync_thumb_extract_hover_clip(
    const char *path,
    double dur_hint,
    int cols,
    int rows,
    int tile_w,
    int tile_h,
    int fps,
    int max_frames,
    int thread_count,
    FunsyncThumbBuffer *out,
    int *out_valid_frames
) {
    if (!path || !out || !out_valid_frames || cols <= 0 || rows <= 0 || tile_w <= 0 || tile_h <= 0 || fps <= 0) {
        return -1;
    }
    memset(out, 0, sizeof(*out));
    *out_valid_frames = 0;

    AVFormatContext *fmt_ctx = NULL;
    AVCodecContext *codec_ctx = NULL;
    int vidx = -1;
    if (open_video_input(path, thread_count > 0 ? thread_count : 4, 1, &fmt_ctx, &codec_ctx, &vidx) < 0) {
        return -1;
    }

    AVStream *st = fmt_ctx->streams[vidx];
    double dur = compute_duration_secs(fmt_ctx, st);
    if (dur <= 0.0) {
        dur = dur_hint > 0.0 ? dur_hint : 30.0;
    }
    out->duration_secs = dur;

    double start_secs = (dur > 14.0) ? fmin(dur * 0.15, fmax(0.0, dur - 10.5)) : 0.0;
    double clip_dur = dur - start_secs;
    if (clip_dur < 0.5) clip_dur = 0.5;
    if (clip_dur > 10.0) clip_dur = 10.0;

    int sheet_w = cols * tile_w;
    int sheet_h = rows * tile_h;
    int sheet_stride = sheet_w * 4;
    uint8_t *sheet = (uint8_t *)calloc((size_t)sheet_h, (size_t)sheet_stride);
    if (!sheet) {
        avcodec_free_context(&codec_ctx);
        avformat_close_input(&fmt_ctx);
        return -1;
    }

    AVPacket *pkt = av_packet_alloc();
    AVFrame *frame = av_frame_alloc();
    if (!pkt || !frame) {
        free(sheet);
        av_packet_free(&pkt);
        av_frame_free(&frame);
        avcodec_free_context(&codec_ctx);
        avformat_close_input(&fmt_ctx);
        return -1;
    }

    seek_stream_secs(fmt_ctx, codec_ctx, vidx, start_secs);

    int cap = cols * rows;
    if (max_frames > 0 && max_frames < cap) {
        cap = max_frames;
    }

    struct SwsContext *sws = NULL;
    int sws_sw = 0, sws_sh = 0, sws_fmt = AV_PIX_FMT_NONE;
    int fit_w = tile_w, fit_h = tile_h, pad_x = 0, pad_y = 0;

    double step = 1.0 / (double)fps;
    double base_pts = -1.0;
    double next_target_pts = 0.0;
    int frame_counter = 0;
    int count = 0;
    int done = 0;

    double guessed_fps = av_q2d(st->avg_frame_rate);
    if (guessed_fps <= 1.0 || guessed_fps > 240.0) {
        guessed_fps = 30.0;
    }

    while (!done && count < cap) {
        int r = av_read_frame(fmt_ctx, pkt);
        int flushing = (r < 0);
        if (!flushing) {
            if (pkt->stream_index != vidx) {
                av_packet_unref(pkt);
                continue;
            }
            int send_rc = avcodec_send_packet(codec_ctx, pkt);
            av_packet_unref(pkt);
            if (send_rc < 0 && send_rc != AVERROR(EAGAIN)) {
                continue;
            }
        } else {
            if (avcodec_send_packet(codec_ctx, NULL) < 0) {
                break;
            }
        }

        while (count < cap && avcodec_receive_frame(codec_ctx, frame) == 0) {
            double pts = frame_pts_secs(frame, st);
            if (pts < 0.0) {
                pts = (double)frame_counter / guessed_fps;
            }
            frame_counter++;

            if (base_pts < 0.0) {
                base_pts = pts;
                next_target_pts = pts;
            }

            if (pts - base_pts > clip_dur + 0.05) {
                av_frame_unref(frame);
                done = 1;
                break;
            }

            if (pts >= next_target_pts - 0.005) {
                if (frame->width > 0 && frame->height > 0 && frame->format != AV_PIX_FMT_NONE) {
                    if (!sws || sws_sw != frame->width || sws_sh != frame->height || sws_fmt != frame->format) {
                        compute_fit_tile_dims(frame->width, frame->height, tile_w, tile_h, &fit_w, &fit_h, &pad_x, &pad_y);
                        sws = sws_getCachedContext(
                            sws,
                            frame->width,
                            frame->height,
                            (enum AVPixelFormat)frame->format,
                            fit_w,
                            fit_h,
                            AV_PIX_FMT_RGBA,
                            SWS_FAST_BILINEAR,
                            NULL,
                            NULL,
                            NULL
                        );
                        if (!sws) {
                            av_frame_unref(frame);
                            continue;
                        }
                        sws_sw = frame->width;
                        sws_sh = frame->height;
                        sws_fmt = frame->format;
                    }

                    int reps = 0;
                    const uint8_t *first_tile_ptr = NULL;
                    size_t row_bytes = (size_t)fit_w * 4;
                    while (count < cap && pts >= next_target_pts - 0.005 && reps < fps) {
                        int col = count % cols;
                        int row = count / cols;
                        int dst_x = col * tile_w + pad_x;
                        int dst_y = row * tile_h + pad_y;
                        uint8_t *dst_ptr = sheet + ((size_t)dst_y * (size_t)sheet_stride) + ((size_t)dst_x * 4);
                        if (!first_tile_ptr) {
                            uint8_t *dst_slices[4] = { dst_ptr, NULL, NULL, NULL };
                            int dst_linesizes[4] = { sheet_stride, 0, 0, 0 };
                            sws_scale(
                                sws,
                                (const uint8_t * const *)frame->data,
                                frame->linesize,
                                0,
                                frame->height,
                                dst_slices,
                                dst_linesizes
                            );
                            first_tile_ptr = dst_ptr;
                        } else {
                            for (int ry = 0; ry < fit_h; ry++) {
                                memcpy(
                                    dst_ptr + ((size_t)ry * (size_t)sheet_stride),
                                    first_tile_ptr + ((size_t)ry * (size_t)sheet_stride),
                                    row_bytes
                                );
                            }
                        }
                        count++;
                        next_target_pts += step;
                        reps++;
                        if (next_target_pts - base_pts > clip_dur + 0.05) {
                            break;
                        }
                    }
                    if (reps == fps && next_target_pts <= pts) {
                        next_target_pts = pts + step;
                    }
                }
            }
            av_frame_unref(frame);
        }

        if (flushing) {
            break;
        }
    }

    if (sws) {
        sws_freeContext(sws);
    }
    av_packet_free(&pkt);
    av_frame_free(&frame);
    avcodec_free_context(&codec_ctx);
    avformat_close_input(&fmt_ctx);

    if (count <= 0) {
        free(sheet);
        return -1;
    }

    out->rgba = sheet;
    out->width = (uint32_t)sheet_w;
    out->height = (uint32_t)sheet_h;
    *out_valid_frames = count;
    return 0;
}

static void timeline_session_reset(FunsyncTimelineSession *sess) {
    if (!sess) return;
    free(sess->path);
    sess->path = NULL;
    if (sess->sws_ctx) {
        sws_freeContext(sess->sws_ctx);
        sess->sws_ctx = NULL;
    }
    avcodec_free_context(&sess->codec_ctx);
    avformat_close_input(&sess->fmt_ctx);
    sess->vidx = -1;
    sess->sws_src_w = 0;
    sess->sws_src_h = 0;
    sess->sws_src_fmt = AV_PIX_FMT_NONE;
    sess->sws_dst_w = 0;
    sess->sws_dst_h = 0;
    sess->last_decoded_pts = 0.0;
    sess->has_last_pts = 0;
}

FunsyncTimelineSession *funsync_timeline_session_new(void) {
    ensure_quiet_log();
    FunsyncTimelineSession *sess = (FunsyncTimelineSession *)calloc(1, sizeof(FunsyncTimelineSession));
    if (sess) {
        sess->vidx = -1;
        sess->sws_src_fmt = AV_PIX_FMT_NONE;
        sess->pkt = av_packet_alloc();
        sess->frame = av_frame_alloc();
    }
    return sess;
}

void funsync_timeline_session_free(FunsyncTimelineSession *sess) {
    if (!sess) return;
    timeline_session_reset(sess);
    av_packet_free(&sess->pkt);
    av_frame_free(&sess->frame);
    free(sess);
}

int funsync_timeline_session_extract(
    FunsyncTimelineSession *sess,
    const char *path,
    double time_secs,
    int dst_width,
    int thread_count,
    FunsyncThumbBuffer *out
) {
    if (!sess || !path || !out || dst_width <= 0) {
        return -1;
    }
    memset(out, 0, sizeof(*out));

    if (!sess->pkt) {
        sess->pkt = av_packet_alloc();
    }
    if (!sess->frame) {
        sess->frame = av_frame_alloc();
    }
    if (!sess->pkt || !sess->frame) {
        return -1;
    }

    if (!sess->path || strcmp(sess->path, path) != 0 || !sess->fmt_ctx || !sess->codec_ctx) {
        timeline_session_reset(sess);
        if (open_video_input(path, thread_count > 0 ? thread_count : 2, 0, &sess->fmt_ctx, &sess->codec_ctx, &sess->vidx) < 0) {
            return -1;
        }
        sess->path = strdup(path);
        if (!sess->path) {
            timeline_session_reset(sess);
            return -1;
        }
    }

    AVStream *st = sess->fmt_ctx->streams[sess->vidx];
    out->duration_secs = compute_duration_secs(sess->fmt_ctx, st);

    AVPacket *pkt = sess->pkt;
    AVFrame *frame = sess->frame;
    av_packet_unref(pkt);
    av_frame_unref(frame);

    double target = time_secs < 0.0 ? 0.0 : time_secs;
    int can_advance_inline = sess->has_last_pts &&
        target > sess->last_decoded_pts + 0.02 &&
        (target - sess->last_decoded_pts) <= 2.0;

    if (!can_advance_inline) {
        seek_stream_secs(sess->fmt_ctx, sess->codec_ctx, sess->vidx, target);
    }

    double decoded_pts = -1.0;
    int rc = decode_frame_at_target(
        sess->fmt_ctx,
        sess->codec_ctx,
        sess->vidx,
        pkt,
        frame,
        target,
        8192,
        &decoded_pts
    );

    if (rc < 0 && can_advance_inline) {
        /* If inline advance hit EOF or stale state, retry with a clean seek */
        seek_stream_secs(sess->fmt_ctx, sess->codec_ctx, sess->vidx, target);
        rc = decode_frame_at_target(
            sess->fmt_ctx,
            sess->codec_ctx,
            sess->vidx,
            pkt,
            frame,
            target,
            8192,
            &decoded_pts
        );
    }

    int final_rc = -1;
    if (rc == 0) {
        if (decoded_pts >= 0.0) {
            sess->last_decoded_pts = decoded_pts;
            sess->has_last_pts = 1;
        } else {
            sess->has_last_pts = 0;
        }

        int out_w = 0, out_h = 0;
        compute_scaled_dims(frame->width, frame->height, dst_width, &out_w, &out_h);
        if (scale_frame_to_new_rgba(
                frame,
                out_w,
                out_h,
                &sess->sws_ctx,
                &sess->sws_src_w,
                &sess->sws_src_h,
                &sess->sws_src_fmt,
                &sess->sws_dst_w,
                &sess->sws_dst_h,
                &out->rgba
            ) == 0) {
            out->width = (uint32_t)out_w;
            out->height = (uint32_t)out_h;
            final_rc = 0;
        }
    } else {
        /* Reset session state if stream entered unrecoverable EOF/error */
        timeline_session_reset(sess);
    }

    av_packet_unref(pkt);
    av_frame_unref(frame);
    return final_rc;
}
