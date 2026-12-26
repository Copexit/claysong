/* Claysong native Android AAudio output backend.
   Provides hos_sdl_audio_* on Android using low-latency 48 kHz stereo AAudio streams. */
#include <aaudio/AAudio.h>
#include <android/log.h>
#include <limits.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#define CLOG(...) __android_log_print(ANDROID_LOG_INFO, "Claysong", __VA_ARGS__)
#define CERR(...) __android_log_print(ANDROID_LOG_ERROR, "Claysong", __VA_ARGS__)

struct AndroidAudio {
    AAudioStream *stream;
    void (*pull)(void *, uint8_t *, int);
    void *user;
    int frame_bytes;
    volatile int alive;
};

static volatile int g_audio_paused = 0;

void hos_android_audio_set_paused(int paused) {
    __atomic_store_n(&g_audio_paused, paused ? 1 : 0, __ATOMIC_RELEASE);
}

static aaudio_data_callback_result_t aaudio_data_cb(AAudioStream *stream,
                                                    void *userData,
                                                    void *audioData,
                                                    int32_t numFrames) {
    (void)stream;
    struct AndroidAudio *a = (struct AndroidAudio *)userData;
    if (!a || !audioData || numFrames <= 0) return AAUDIO_CALLBACK_RESULT_CONTINUE;
    int bytes = numFrames * a->frame_bytes;
    a->pull(a->user, (uint8_t *)audioData, bytes);
    if (__atomic_load_n(&g_audio_paused, __ATOMIC_ACQUIRE)) {
        memset(audioData, 0, (size_t)bytes);
    }
    return AAUDIO_CALLBACK_RESULT_CONTINUE;
}

static void aaudio_error_cb(AAudioStream *stream,
                            void *userData,
                            aaudio_result_t error) {
    (void)stream;
    struct AndroidAudio *a = (struct AndroidAudio *)userData;
    if (a) __atomic_store_n(&a->alive, 0, __ATOMIC_RELEASE);
    CLOG("AAudio error callback: %s (%d)", AAudio_convertResultToText(error), (int)error);
}

void *hos_sdl_audio_open(unsigned device, int freq, int channels, int s16, int frames,
                         void (*pull)(void *, uint8_t *, int), void *user) {
    (void)frames;
    if (device != UINT_MAX || !pull || freq <= 0 || channels <= 0) return NULL;

    struct AndroidAudio *a = (struct AndroidAudio *)calloc(1, sizeof *a);
    if (!a) return NULL;
    a->pull = pull;
    a->user = user;
    a->frame_bytes = channels * (s16 ? 2 : 4);
    __atomic_store_n(&a->alive, 1, __ATOMIC_RELEASE);

    AAudioStreamBuilder *builder = NULL;
    aaudio_result_t r = AAudio_createStreamBuilder(&builder);
    if (r != AAUDIO_OK || !builder) {
        CERR("AAudio_createStreamBuilder failed: %s (%d)", AAudio_convertResultToText(r), (int)r);
        free(a);
        return NULL;
    }

    AAudioStreamBuilder_setDirection(builder, AAUDIO_DIRECTION_OUTPUT);
    AAudioStreamBuilder_setSampleRate(builder, freq);
    AAudioStreamBuilder_setChannelCount(builder, channels);
    AAudioStreamBuilder_setFormat(builder, s16 ? AAUDIO_FORMAT_PCM_I16 : AAUDIO_FORMAT_PCM_FLOAT);
    AAudioStreamBuilder_setSharingMode(builder, AAUDIO_SHARING_MODE_SHARED);
    AAudioStreamBuilder_setPerformanceMode(builder, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
    AAudioStreamBuilder_setUsage(builder, AAUDIO_USAGE_GAME);
    AAudioStreamBuilder_setDataCallback(builder, aaudio_data_cb, a);
    AAudioStreamBuilder_setErrorCallback(builder, aaudio_error_cb, a);

    AAudioStream *stream = NULL;
    r = AAudioStreamBuilder_openStream(builder, &stream);
    AAudioStreamBuilder_delete(builder);
    if (r != AAUDIO_OK || !stream) {
        CERR("AAudioStreamBuilder_openStream failed: %s (%d)", AAudio_convertResultToText(r), (int)r);
        free(a);
        return NULL;
    }

    int32_t burst = AAudioStream_getFramesPerBurst(stream);
    int32_t capacity = AAudioStream_getBufferCapacityInFrames(stream);
    if (burst > 0 && capacity > 0) {
        int32_t target = burst * 2;
        if (target > capacity) target = capacity;
        AAudioStream_setBufferSizeInFrames(stream, target);
    }

    a->stream = stream;
    r = AAudioStream_requestStart(stream);
    if (r != AAUDIO_OK) {
        CERR("AAudioStream_requestStart failed: %s (%d)", AAudio_convertResultToText(r), (int)r);
        AAudioStream_close(stream);
        free(a);
        return NULL;
    }

    CLOG("AAudio stream opened: rate=%d ch=%d fmt=%s burst=%d buf=%d cap=%d",
         AAudioStream_getSampleRate(stream),
         AAudioStream_getChannelCount(stream),
         s16 ? "i16" : "f32",
         burst,
         AAudioStream_getBufferSizeInFrames(stream),
         capacity);
    return a;
}

void hos_sdl_audio_close(void *audio) {
    struct AndroidAudio *a = (struct AndroidAudio *)audio;
    if (!a) return;
    __atomic_store_n(&a->alive, 0, __ATOMIC_RELEASE);
    if (a->stream) {
        AAudioStream_requestStop(a->stream);
        AAudioStream_close(a->stream);
    }
    free(a);
}

int hos_sdl_audio_alive(void *audio) {
    struct AndroidAudio *a = (struct AndroidAudio *)audio;
    return a && __atomic_load_n(&a->alive, __ATOMIC_ACQUIRE) != 0;
}

int hos_sdl_audio_channels(void) {
    return 2;
}
