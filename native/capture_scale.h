#pragma once

#include <d3d11.h>
#include <wrl/client.h>
#include <cerrno>

extern "C" {
#include <libavutil/hwcontext_d3d11va.h>
}

namespace kidal {

class VideoScaler {
    Microsoft::WRL::ComPtr<ID3D11VideoProcessorEnumerator> formats;
    Microsoft::WRL::ComPtr<ID3D11VideoProcessor> processor;
    AVD3D11VADeviceContext *device = nullptr;

public:
    int setup(AVCodecContext *encoder, AVBufferRef *source, int height) {
        auto *input = reinterpret_cast<AVHWFramesContext *>(source->data);
        device = static_cast<AVD3D11VADeviceContext *>(input->device_ctx->hwctx);
        if (!device->video_device || !device->video_context)
            return AVERROR(ENOSYS);
        const int width = static_cast<int>(av_rescale(encoder->width, height, 2 * encoder->height)) * 2;
        if (width <= 0)
            return AVERROR(EINVAL);
        D3D11_VIDEO_PROCESSOR_CONTENT_DESC desc = {};
        desc.InputFrameFormat = D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE;
        desc.InputFrameRate = {static_cast<UINT>(encoder->framerate.num), 1};
        desc.InputWidth = encoder->width;
        desc.InputHeight = encoder->height;
        desc.OutputFrameRate = desc.InputFrameRate;
        desc.OutputWidth = width;
        desc.OutputHeight = height;
        desc.Usage = D3D11_VIDEO_USAGE_PLAYBACK_NORMAL;
        if (FAILED(device->video_device->CreateVideoProcessorEnumerator(&desc, &formats)) ||
            FAILED(device->video_device->CreateVideoProcessor(formats.Get(), 0, &processor)))
            return AVERROR(ENOSYS);
        device->video_context->VideoProcessorSetStreamAutoProcessingMode(processor.Get(), 0, FALSE);
        encoder->hw_frames_ctx = av_hwframe_ctx_alloc(input->device_ref);
        if (!encoder->hw_frames_ctx)
            return AVERROR(ENOMEM);
        auto *output = reinterpret_cast<AVHWFramesContext *>(encoder->hw_frames_ctx->data);
        output->format = input->format;
        output->sw_format = input->sw_format;
        output->width = encoder->width = width;
        output->height = encoder->height = height;
        static_cast<AVD3D11VAFramesContext *>(output->hwctx)->BindFlags = D3D11_BIND_RENDER_TARGET;
        return av_hwframe_ctx_init(encoder->hw_frames_ctx);
    }

    int convert(const AVCodecContext *encoder, AVFrame *source, AVFrame *target) {
        if (!processor) {
            av_frame_move_ref(target, source);
            return 0;
        }
        int result = av_hwframe_get_buffer(encoder->hw_frames_ctx, target, 0);
        if (result < 0)
            return result;
        D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC input = {};
        input.ViewDimension = D3D11_VPIV_DIMENSION_TEXTURE2D;
        input.Texture2D.ArraySlice = static_cast<UINT>(reinterpret_cast<uintptr_t>(source->data[1]));
        D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC output = {};
        output.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D;
        Microsoft::WRL::ComPtr<ID3D11VideoProcessorInputView> in;
        Microsoft::WRL::ComPtr<ID3D11VideoProcessorOutputView> out;
        if (FAILED(device->video_device->CreateVideoProcessorInputView(
                reinterpret_cast<ID3D11Texture2D *>(source->data[0]), formats.Get(), &input, &in)) ||
            FAILED(device->video_device->CreateVideoProcessorOutputView(
                reinterpret_cast<ID3D11Texture2D *>(target->data[0]), formats.Get(), &output, &out)))
            return AVERROR(ENOSYS);
        D3D11_VIDEO_PROCESSOR_STREAM stream = {};
        stream.Enable = TRUE;
        stream.pInputSurface = in.Get();
        device->lock(device->lock_ctx);
        HRESULT status = device->video_context->VideoProcessorBlt(processor.Get(), out.Get(), 0, 1, &stream);
        device->unlock(device->lock_ctx);
        return FAILED(status) ? AVERROR(EIO) : 0;
    }
};

}
