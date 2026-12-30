#include "capture_video.h"

#include <cerrno>
#include <cstdio>
#include <memory>
#include <new>

extern "C" {
#include <libavfilter/avfilter.h>
#include <libavfilter/buffersink.h>
#include <libavutil/hwcontext.h>
#include <libavutil/opt.h>
#include <libavutil/time.h>
}

#include "capture_scale.h"

namespace kidal {

struct Video {
    AVFilterGraph *graph = avfilter_graph_alloc();
    AVFilterContext *sink = nullptr;
    AVCodecContext *encoder = nullptr;
    AVStream *stream = nullptr;
    AVFrame *frame = av_frame_alloc();
    AVFrame *previous = av_frame_alloc();
    AVBufferRef *last_input = nullptr;
    bool waited_for_change = false;
    AVPacket *packet = av_packet_alloc();
    int64_t next_pts = 0;
    VideoScaler scaler;

    ~Video() {
        av_buffer_unref(&last_input);
        av_packet_free(&packet);
        av_frame_free(&frame);
        av_frame_free(&previous);
        avcodec_free_context(&encoder);
        avfilter_graph_free(&graph);
    }

    int append(const char *name, const char *args = nullptr) {
        const AVFilter *filter = avfilter_get_by_name(name);
        if (!filter)
            return AVERROR_FILTER_NOT_FOUND;
        AVFilterContext *node = avfilter_graph_alloc_filter(graph, filter, nullptr);
        if (!node)
            return AVERROR(ENOMEM);
        int result = avfilter_init_str(node, args);
        if (result < 0)
            return result;
        if (sink) {
            result = avfilter_link(sink, 0, node, 0);
            if (result < 0)
                return result;
        }
        sink = node;
        return 0;
    }

    int configure_source(int display, int fps) {
        char args[128];
        graph->nb_threads = 1;
        avfilter_graph_set_auto_convert(graph, static_cast<unsigned>(AVFILTER_AUTO_CONVERT_NONE));
        std::snprintf(args, sizeof(args), "output_idx=%d:framerate=%d:draw_mouse=1:output_fmt=bgra:dup_frames=1", display, fps * 2);
        int result = append("ddagrab", args);
        if (result < 0)
            return result;
        if ((result = append("buffersink")) < 0)
            return result;
        return avfilter_graph_config(graph, nullptr);
    }

    int configure_encoder(AVFormatContext *out, int target_height, int fps, int bitrate_mbps, int peak_mbps) {
        AVBufferRef *frames = av_buffersink_get_hw_frames_ctx(sink);
        int width = av_buffersink_get_w(sink);
        int height = av_buffersink_get_h(sink);
        if (!frames || av_buffersink_get_format(sink) != AV_PIX_FMT_D3D11 ||
            reinterpret_cast<AVHWFramesContext *>(frames->data)->sw_format != AV_PIX_FMT_BGRA ||
            width <= 0 || height <= 0 || width % 2 || height % 2)
            return AVERROR(ENOSYS);
        const AVCodec *codec = avcodec_find_encoder_by_name("h264_nvenc");
        if (!codec)
            return AVERROR_ENCODER_NOT_FOUND;
        encoder = avcodec_alloc_context3(codec);
        if (!encoder)
            return AVERROR(ENOMEM);
        encoder->width = width;
        encoder->height = height;
        encoder->pix_fmt = AV_PIX_FMT_D3D11;
        encoder->time_base = {1, fps};
        encoder->framerate = {fps, 1};
        if (target_height > 0 && target_height < height) {
            int result = scaler.setup(encoder, frames, target_height);
            if (result < 0)
                return result;
        } else {
            encoder->hw_frames_ctx = av_buffer_ref(frames);
            if (!encoder->hw_frames_ctx)
                return AVERROR(ENOMEM);
        }
        encoder->sample_aspect_ratio = {1, 1};
        encoder->bit_rate = bitrate_mbps * 1000000LL;
        encoder->rc_max_rate = peak_mbps * 1000000LL;
        encoder->rc_buffer_size = bitrate_mbps * 2000000;
        encoder->gop_size = fps;
        encoder->max_b_frames = 0;
        if (out->oformat->flags & AVFMT_GLOBALHEADER)
            encoder->flags |= AV_CODEC_FLAG_GLOBAL_HEADER;
        const char *options[][2] = {
            {"preset", "p5"}, {"tune", "hq"}, {"rc", "vbr"}, {"forced-idr", "1"},
            {"spatial-aq", "1"}, {"aq-strength", "4"}, {"zerolatency", "1"}, {"delay", "3"}
        };
        for (auto &option : options) {
            int result = av_opt_set(encoder->priv_data, option[0], option[1], 0);
            if (result < 0)
                return result;
        }
        int result = avcodec_open2(encoder, codec, nullptr);
        if (result < 0)
            return result;
        stream = avformat_new_stream(out, nullptr);
        if (!stream)
            return AVERROR(ENOMEM);
        stream->time_base = encoder->time_base;
        stream->avg_frame_rate = stream->r_frame_rate = encoder->framerate;
        return avcodec_parameters_from_context(stream->codecpar, encoder);
    }

    int encode(AVFormatContext *out, AVFrame *picture) {
        if (picture) {
            picture->pts = next_pts;
            picture->time_base = encoder->time_base;
            picture->duration = 1;
            picture->pict_type = next_pts % encoder->gop_size == 0 ? AV_PICTURE_TYPE_I : AV_PICTURE_TYPE_NONE;
        }
        int result = avcodec_send_frame(encoder, picture);
        if (result < 0)
            return result;
        if (picture)
            ++next_pts;
        while ((result = avcodec_receive_packet(encoder, packet)) >= 0) {
            packet->stream_index = stream->index;
            if (packet->duration <= 0)
                packet->duration = 1;
            av_packet_rescale_ts(packet, encoder->time_base, stream->time_base);
            result = av_interleaved_write_frame(out, packet);
            if (result < 0)
                return result;
        }
        return result == AVERROR(EAGAIN) || (!picture && result == AVERROR_EOF) ? 0 : result;
    }
};

Video *open_video(AVFormatContext *out, int display, int height, int fps, int bitrate_mbps, int peak_mbps, int &error) {
    if (!out || !out->oformat || display < 0 || height < 0 || height % 2 || fps < 1 || fps > 240 ||
        bitrate_mbps < 1 || bitrate_mbps > 1000 || peak_mbps < bitrate_mbps) {
        error = AVERROR(EINVAL);
        return nullptr;
    }
    std::unique_ptr<Video> video(new (std::nothrow) Video);
    if (!video || !video->graph || !video->frame || !video->previous || !video->packet) {
        error = AVERROR(ENOMEM);
        return nullptr;
    }
    error = video->configure_source(display, fps);
    if (error < 0)
        return nullptr;
    error = video->configure_encoder(out, height, fps, bitrate_mbps, peak_mbps);
    return error < 0 ? nullptr : video.release();
}

int next_video(Video *video, AVFormatContext *out, int64_t &start_us) {
    if (!video || !out)
        return AVERROR(EINVAL);
    AVFrame *frame = video->frame;
    const int64_t deadline = av_gettime_relative() + 2000000;
    int result;
    while ((result = av_buffersink_get_frame(video->sink, frame)) == AVERROR(EAGAIN)) {
        if (av_gettime_relative() >= deadline)
            return AVERROR(ETIMEDOUT);
        av_usleep(1000);
    }
    if (result < 0)
        return result;
    const int64_t now = av_gettime_relative();
    if (!start_us)
        start_us = now;
    const int fps = video->encoder->framerate.num;
    const int64_t elapsed = now - start_us;
    const int64_t tick = (elapsed * fps + 250000) / 1000000;
    const int64_t behind = tick - video->next_pts;
    if (behind >= 2LL * fps) {
        av_frame_unref(frame);
        return AVERROR(ETIMEDOUT);
    }
    const bool repeated = video->last_input && frame->buf[0] &&
        video->last_input->buffer == frame->buf[0]->buffer;
    if (behind < 0 || (repeated && (!video->waited_for_change ||
        elapsed * fps < video->next_pts * 1000000 + 500000))) {
        video->waited_for_change = repeated;
        av_frame_unref(frame);
        return 0;
    }
    video->waited_for_change = false;
    if (video->previous->buf[0]) {
        while (video->next_pts + 2 < tick) {
            result = video->encode(out, video->previous);
            if (result < 0) {
                av_frame_unref(frame);
                return result;
            }
        }
        if (repeated) {
            av_frame_unref(frame);
            return video->encode(out, video->previous);
        }
    }
    result = av_buffer_replace(&video->last_input, frame->buf[0]);
    if (result < 0) {
        av_frame_unref(frame);
        return result;
    }
    av_frame_unref(video->previous);
    result = video->scaler.convert(video->encoder, frame, video->previous);
    av_frame_unref(frame);
    if (result < 0)
        return result;
    return video->encode(out, video->previous);
}

void flush_video(Video *video, AVFormatContext *out) {
    video->encode(out, nullptr);
}

void close_video(Video *video) {
    delete video;
}

}
