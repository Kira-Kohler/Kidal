#include "capture_audio.h"
#include "capture_video.h"
#include <cerrno>
#include <memory>

extern "C" {
#include <libavutil/time.h>
}

namespace {
struct Capture {
    AVFormatContext *out = nullptr;
    kidal::Audio *audio = nullptr;
    kidal::Video *video = nullptr;
    int64_t start_us = 0;
    int channels = 0;
    bool started = false;

    ~Capture() {
        if (started) {
            kidal::flush_video(video, out);
            if (audio) {
                kidal::push_audio(audio, out, nullptr, 0);
            }
            av_write_trailer(out);
        }
        kidal::close_audio(audio);
        kidal::close_video(video);
        if (out) {
            avformat_free_context(out);
        }
    }
};

struct Config {
    int display;
    int fps;
    int bitrate;
    int peak;
    int sample_rate;
    int channels;
    int desktop_channels;
    int separate;
    int microphone;
    int reserved;
};

int start_mux(AVFormatContext *out) {
    AVDictionary *options = nullptr;
    int result = av_dict_set(&options, "segment_time", "1", 0);
    if (result >= 0) result = av_dict_set(&options, "reset_timestamps", "0", 0);
    if (result >= 0) result = av_dict_set(&options, "segment_format", "mpegts", 0);
    if (result >= 0) result = av_dict_set(&options, "segment_format_options", "mpegts_flags=+initial_discontinuity", 0);
    if (result >= 0) result = avformat_write_header(out, &options);
    av_dict_free(&options);
    return result;
}
}

extern "C" __declspec(dllexport) int kidal_capture_open_v2(
    const Config *config, const char *path, Capture **handle, int height) noexcept {
    if (!config || !path || !handle) return AVERROR(EINVAL);
    *handle = nullptr;
    if (config->reserved != 0) return AVERROR(EINVAL);
    try {
        av_log_set_level(AV_LOG_ERROR);
        auto capture = std::make_unique<Capture>();
        int error = avformat_alloc_output_context2(&capture->out, nullptr, "segment", path);
        if (error < 0) return error;
        capture->video = kidal::open_video(capture->out, config->display, height, config->fps,
            config->bitrate, config->peak, error);
        if (!capture->video) return error < 0 ? error : AVERROR(EINVAL);
        capture->channels = config->channels;
        if (config->channels > 0) {
            capture->audio = kidal::open_audio(capture->out, config->sample_rate, config->channels,
                config->desktop_channels, config->separate != 0, config->microphone != 0, error);
            if (!capture->audio) return error < 0 ? error : AVERROR(EINVAL);
        }
        error = start_mux(capture->out);
        if (error < 0) return error;
        capture->started = true;
        *handle = capture.release();
        return 0;
    } catch (...) {
        return AVERROR(ENOMEM);
    }
}

extern "C" __declspec(dllexport) int kidal_capture_open_v1(
    const Config *config, const char *path, Capture **handle) noexcept {
    return kidal_capture_open_v2(config, path, handle, 0);
}

extern "C" __declspec(dllexport) int kidal_capture_frame_v1(Capture *capture, int64_t *elapsed_us) noexcept {
    try {
        int result = kidal::next_video(capture->video, capture->out, capture->start_us);
        if (result >= 0 && elapsed_us) {
            *elapsed_us = capture->start_us ? av_gettime_relative() - capture->start_us : 0;
        }
        return result;
    } catch (...) {
        return AVERROR(ENOMEM);
    }
}

extern "C" __declspec(dllexport) int kidal_capture_audio_v1(
    Capture *capture, const float *samples, int count) noexcept {
    if (!capture->audio || !samples || count <= 0 || count % capture->channels) return AVERROR(EINVAL);
    try {
        return kidal::push_audio(capture->audio, capture->out, samples, count / capture->channels);
    } catch (...) {
        return AVERROR(ENOMEM);
    }
}

extern "C" __declspec(dllexport) void kidal_capture_close_v1(Capture *capture) noexcept {
    delete capture;
}
