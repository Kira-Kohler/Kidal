#include "capture_audio.h"

extern "C" {
#include <libavfilter/avfilter.h>
#include <libavfilter/buffersink.h>
#include <libavfilter/buffersrc.h>
}

#include <algorithm>
#include <cerrno>
#include <climits>
#include <memory>
#include <new>
#include <string>

namespace kidal {

struct AudioTrack {
    AVCodecContext *encoder = nullptr;
    AVStream *stream = nullptr;
    AVFrame *frame = nullptr;
    AVFilterContext *sink = nullptr;
    int64_t samples = 0;

    ~AudioTrack() {
        av_frame_free(&frame);
        avcodec_free_context(&encoder);
    }

    int open(AVFormatContext *out, const AVCodec *codec, int rate, bool direct) {
        encoder = avcodec_alloc_context3(codec);
        frame = av_frame_alloc();
        if (!encoder || !frame)
            return AVERROR(ENOMEM);
        encoder->bit_rate = 160000;
        encoder->sample_rate = rate;
        encoder->sample_fmt = AV_SAMPLE_FMT_FLTP;
        encoder->time_base = {1, rate};
        encoder->thread_count = 1;
        av_channel_layout_default(&encoder->ch_layout, 2);
        if (out->oformat->flags & AVFMT_GLOBALHEADER)
            encoder->flags |= AV_CODEC_FLAG_GLOBAL_HEADER;
        int result = avcodec_open2(encoder, codec, nullptr);
        if (result < 0)
            return result;
        if (encoder->frame_size <= 0)
            return AVERROR(EINVAL);
        stream = avformat_new_stream(out, nullptr);
        if (!stream)
            return AVERROR(ENOMEM);
        stream->time_base = encoder->time_base;
        result = avcodec_parameters_from_context(stream->codecpar, encoder);
        if (result < 0 || !direct)
            return result;
        frame->format = encoder->sample_fmt;
        frame->sample_rate = rate;
        frame->nb_samples = encoder->frame_size;
        av_channel_layout_default(&frame->ch_layout, 2);
        return av_frame_get_buffer(frame, 0);
    }

    int encode(AVFormatContext *out, AVPacket *packet, AVFrame *input) {
        if (input) {
            input->pts = samples;
            samples += input->nb_samples;
        }
        int result = avcodec_send_frame(encoder, input);
        if (result < 0)
            return result;
        while ((result = avcodec_receive_packet(encoder, packet)) >= 0) {
            av_packet_rescale_ts(packet, encoder->time_base, stream->time_base);
            packet->stream_index = stream->index;
            result = av_interleaved_write_frame(out, packet);
            if (result < 0)
                return result;
        }
        return result == AVERROR(EAGAIN) || result == AVERROR_EOF ? 0 : result;
    }
};

struct Audio {
    std::unique_ptr<AudioTrack[]> tracks;
    AVPacket *packet = nullptr;
    AVFilterGraph *graph = nullptr;
    AVFilterContext *source = nullptr;
    AVFrame *input = nullptr;
    int channels = 0;
    int track_count = 0;
    int filled = 0;
    int64_t input_samples = 0;
    bool flushed = false;

    ~Audio() {
        avfilter_graph_free(&graph);
        av_frame_free(&input);
        av_packet_free(&packet);
    }

    int open_filters(int rate, int desktop_channels, bool mix) {
        graph = avfilter_graph_alloc();
        input = av_frame_alloc();
        if (!graph || !input)
            return AVERROR(ENOMEM);
        graph->nb_threads = 1;
        const auto layout = std::to_string(channels) + (mix || track_count > 1 ? "C" : "c");
        input->format = AV_SAMPLE_FMT_FLT;
        input->sample_rate = rate;
        int result = av_channel_layout_from_string(&input->ch_layout, layout.c_str());
        if (result < 0)
            return result;
        std::string filters = "abuffer@input=time_base=1/" + std::to_string(rate)
            + ":sample_rate=" + std::to_string(rate) + ":sample_fmt=flt:channel_layout=" + layout + ",";
        if (mix) {
            filters += "asplit=2[system][mic];[system]pan=" + std::to_string(desktop_channels) + "c";
            for (int i = 0; i < desktop_channels; ++i)
                filters += "|c" + std::to_string(i) + "=c" + std::to_string(i);
            filters += ",aformat=channel_layouts=stereo[pc];[mic]pan=stereo|c0=c"
                + std::to_string(desktop_channels) + "|c1=c" + std::to_string(desktop_channels + 1)
                + "[voice];[pc][voice]amix=inputs=2:normalize=0,alimiter=limit=0.98:level=0:latency=1,";
        } else if (track_count > 1) {
            filters += "asplit=" + std::to_string(track_count);
            for (int i = 0; i < track_count; ++i)
                filters += "[pair" + std::to_string(i) + "]";
        }
        for (int i = 0; i < track_count; ++i) {
            if (track_count > 1)
                filters += ";[pair" + std::to_string(i) + "]pan=stereo|c0=c" + std::to_string(2 * i)
                    + "|c1=c" + std::to_string(2 * i + 1) + ",";
            filters += "aformat=sample_fmts=fltp:sample_rates=" + std::to_string(tracks[i].encoder->sample_rate)
                + ":channel_layouts=stereo,abuffersink@out" + std::to_string(i);
        }
        result = avfilter_graph_parse_ptr(graph, filters.c_str(), nullptr, nullptr, nullptr);
        if (result < 0)
            return result;
        result = avfilter_graph_config(graph, nullptr);
        if (result < 0)
            return result;
        source = avfilter_graph_get_filter(graph, "abuffer@input");
        if (!source)
            return AVERROR_FILTER_NOT_FOUND;
        for (int i = 0; i < track_count; ++i) {
            tracks[i].sink = avfilter_graph_get_filter(graph, ("abuffersink@out" + std::to_string(i)).c_str());
            if (!tracks[i].sink)
                return AVERROR_FILTER_NOT_FOUND;
        }
        return 0;
    }

    int convert(AVFormatContext *out, const float *data, int frames) {
        input->pts = input_samples;
        input->nb_samples = frames;
        input->data[0] = reinterpret_cast<uint8_t *>(const_cast<float *>(data));
        input->linesize[0] = frames * channels * static_cast<int>(sizeof(float));
        int result = av_buffersrc_write_frame(source, data ? input : nullptr);
        input->data[0] = nullptr;
        if (result < 0)
            return result;
        input_samples += frames;
        for (int i = 0; i < track_count; ++i) {
            auto &track = tracks[i];
            for (;;) {
                result = av_buffersink_get_samples(track.sink, track.frame, track.encoder->frame_size);
                if (result == AVERROR(EAGAIN) || result == AVERROR_EOF)
                    break;
                if (result < 0)
                    return result;
                result = track.encode(out, packet, track.frame);
                av_frame_unref(track.frame);
                if (result < 0)
                    return result;
            }
        }
        return 0;
    }

    int split(AVFormatContext *out, const float *data, int frames) {
        const int frame_size = tracks[0].encoder->frame_size;
        while (frames > 0) {
            const int count = (std::min)(frames, frame_size - filled);
            for (int i = 0; i < track_count; ++i) {
                auto &track = tracks[i];
                if (!filled) {
                    int result = av_frame_make_writable(track.frame);
                    if (result < 0)
                        return result;
                }
                auto *left = reinterpret_cast<float *>(track.frame->data[0]) + filled;
                auto *right = reinterpret_cast<float *>(track.frame->data[1]) + filled;
                const float *pair = data + 2 * i;
                for (int n = 0; n < count; ++n) {
                    left[n] = pair[n * channels];
                    right[n] = pair[n * channels + 1];
                }
                if (filled + count == frame_size) {
                    int result = track.encode(out, packet, track.frame);
                    if (result < 0)
                        return result;
                }
            }
            filled += count;
            if (filled == frame_size)
                filled = 0;
            frames -= count;
            data += count * channels;
        }
        return 0;
    }
};

Audio *open_audio(AVFormatContext *out, int rate, int channels, int desktop_channels,
                  bool separate, bool microphone, int &error) try {
    error = 0;
    if (!channels && !desktop_channels && !microphone)
        return nullptr;
    if (!out || !out->oformat || rate <= 0 || channels <= 0 || channels > 64 ||
        desktop_channels < 0 || desktop_channels != channels - (microphone ? 2 : 0) ||
        (separate && channels % 2)) {
        error = AVERROR(EINVAL);
        return nullptr;
    }
    const AVCodec *codec = avcodec_find_encoder(AV_CODEC_ID_AAC);
    if (!codec) {
        error = AVERROR_ENCODER_NOT_FOUND;
        return nullptr;
    }
    const void *supported = nullptr;
    int count = 0;
    error = avcodec_get_supported_config(nullptr, codec, AV_CODEC_CONFIG_SAMPLE_RATE, 0, &supported, &count);
    if (error < 0)
        return nullptr;
    const auto *rates = static_cast<const int *>(supported);
    const int output_rate = rates && std::find(rates, rates + count, rate) == rates + count ? 48000 : rate;
    const bool direct = output_rate == rate && (separate || channels == 2);
    auto audio = std::make_unique<Audio>();
    audio->channels = channels;
    audio->track_count = separate ? channels / 2 : 1;
    audio->tracks = std::make_unique<AudioTrack[]>(audio->track_count);
    audio->packet = av_packet_alloc();
    if (!audio->packet) {
        error = AVERROR(ENOMEM);
        return nullptr;
    }
    for (int i = 0; i < audio->track_count; ++i) {
        error = audio->tracks[i].open(out, codec, output_rate, direct);
        if (error < 0)
            return nullptr;
    }
    if (!direct) {
        error = audio->open_filters(rate, desktop_channels, !separate && microphone && desktop_channels > 0);
        if (error < 0)
            return nullptr;
    }
    return audio.release();
} catch (const std::bad_alloc &) {
    error = AVERROR(ENOMEM);
    return nullptr;
} catch (...) {
    error = AVERROR_EXTERNAL;
    return nullptr;
}

int push_audio(Audio *audio, AVFormatContext *out, const float *interleaved, int frames) {
    if (!audio || !out || frames < 0 || frames > INT_MAX / audio->channels / static_cast<int>(sizeof(float)) ||
        (!interleaved && frames))
        return AVERROR(EINVAL);
    if (audio->flushed)
        return interleaved ? AVERROR_EOF : 0;
    if (interleaved && !frames)
        return 0;
    int result = audio->graph ? audio->convert(out, interleaved, frames)
                              : audio->split(out, interleaved, frames);
    if (result < 0 || interleaved)
        return result;
    audio->flushed = true;
    for (int i = 0; i < audio->track_count; ++i) {
        auto &track = audio->tracks[i];
        if (audio->filled) {
            track.frame->nb_samples = audio->filled;
            result = track.encode(out, audio->packet, track.frame);
            if (result < 0)
                return result;
        }
        result = track.encode(out, audio->packet, nullptr);
        if (result < 0)
            return result;
    }
    return 0;
}

void close_audio(Audio *audio) {
    delete audio;
}

}
