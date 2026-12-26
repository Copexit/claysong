/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Claysong game launcher shim. NativeActivity can only load a library bundled in the APK, but the public build does not
 * bundle the game library: the player imports it as a pack into <internalDataPath>/pack/libclaysong.so. This shim is the
 * bundled library NativeActivity loads; it loads the player's game library from the pack (or, in a local build, the bundled
 * libclaysong.so) and hands the activity over to its ANativeActivity_onCreate. */
#include <android/log.h>
#include <android/native_activity.h>
#include <dlfcn.h>
#include <stdio.h>
#include <unistd.h>

#define TAG "Claysong"
typedef void (*OnCreate)(ANativeActivity *, void *, size_t);

/* <internalDataPath>/claysong_launch_error.txt: why the game library could not be taken (a pack of another version, a
 * damaged or missing file). Home reads it and offers to build the game again (GameLaunchError); a start that hands over
 * removes it. Best effort: a full disk leaves only the log line. */
static void note_launch_error(ANativeActivity *activity, const char *why) {
    char path[1024];
    if (!activity || !activity->internalDataPath) return;
    snprintf(path, sizeof path, "%s/claysong_launch_error.txt", activity->internalDataPath);
    if (!why) {
        unlink(path);
        return;
    }
    FILE *f = fopen(path, "w");
    if (!f) return;
    fprintf(f, "%s\n", why);
    fclose(f);
}

__attribute__((visibility("default"))) void ANativeActivity_onCreate(ANativeActivity *activity, void *saved, size_t saved_size) {
    char path[1024], pack_error[512] = "";
    void *lib = NULL;
    if (activity && activity->internalDataPath) {
        snprintf(path, sizeof path, "%s/pack/libclaysong.so", activity->internalDataPath);
        lib = dlopen(path, RTLD_NOW | RTLD_GLOBAL);
        if (!lib) {
            const char *why = dlerror();
            snprintf(pack_error, sizeof pack_error, "%s", why ? why : "?");   /* (the pack's reason: the one worth saying) */
            __android_log_print(ANDROID_LOG_WARN, TAG, "shim: pack library not loaded (%s): %s", path, pack_error);
        }
    }
    if (!lib) lib = dlopen("libclaysong.so", RTLD_NOW | RTLD_GLOBAL);   /* (a local build bundles it) */
    if (!lib) {
        const char *why = dlerror();
        __android_log_print(ANDROID_LOG_ERROR, TAG, "shim: no game library: %s", why ? why : "?");
        note_launch_error(activity, pack_error[0] ? pack_error : why ? why : "no game library");
        ANativeActivity_finish(activity);   /* (back to Home, which shows the missing-library state; never a crash) */
        return;
    }
    OnCreate create = (OnCreate)dlsym(lib, "ANativeActivity_onCreate");
    if (!create) {
        __android_log_print(ANDROID_LOG_ERROR, TAG, "shim: the game library has no ANativeActivity_onCreate: %s", dlerror());
        note_launch_error(activity, "the game library has no ANativeActivity_onCreate");
        ANativeActivity_finish(activity);
        return;
    }
    __android_log_print(ANDROID_LOG_INFO, TAG, "shim: game library loaded, handing over");
    note_launch_error(activity, NULL);
    create(activity, saved, saved_size);
}
