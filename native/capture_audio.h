#pragma once

extern "C" {
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
}

namespace kidal {
struct Audio;
Audio *open_audio(AVFormatContext *out, int rate, int channels, int desktop_channels, bool separate, bool microphone, int &error);
int push_audio(Audio *audio, AVFormatContext *out, const float *interleaved, int frames);
void close_audio(Audio *audio);
}
