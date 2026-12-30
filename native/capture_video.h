#pragma once

extern "C" {
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
}

namespace kidal {
struct Video;
Video *open_video(AVFormatContext *out, int display, int height, int fps, int bitrate_mbps, int peak_mbps, int &error);
int next_video(Video *video, AVFormatContext *out, int64_t &start_us);
void flush_video(Video *video, AVFormatContext *out);
void close_video(Video *video);
}
