/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Claysong minimal NativeActivity entry point for test phone validation APK.
   - Loads Anka Turnip (libturnip.so) via Recompia's libadrenotools.so
   - Loads optional <files>/env.txt (KEY=VALUE lines) before starting the runtime
   - Hands ANativeWindow + ctl.txt path to host/posix/display_android.c
   - Runs claysong_main() on a dedicated native thread with 8 MB stack */
#include <android/native_activity.h>
#include <android/native_window.h>
#include <android/native_window_jni.h>
#include <android/input.h>
#include <android/looper.h>
#include <android/log.h>
#include <jni.h>
#include <dlfcn.h>
#include <math.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <dirent.h>
#include <errno.h>
#include <malloc.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define CLOG(...) __android_log_print(ANDROID_LOG_INFO, "Claysong", __VA_ARGS__)
#define CERR(...) __android_log_print(ANDROID_LOG_ERROR, "Claysong", __VA_ARGS__)

typedef void (*HosAndroidRumbleCb)(int pad_index, float low, float high, int duration_ms);

void hos_android_set_vulkan_handle(void *h);
void hos_android_set_window(void *native_window, int width, int height);
void hos_android_set_ctl_path(const char *path);
void hos_android_audio_set_paused(int paused);
void hos_android_submit_virtual_pad(uint64_t sw_buttons, int32_t lx, int32_t ly, int32_t rx, int32_t ry);
void hos_android_submit_gyro(float gx, float gy, float gz, float ax, float ay, float az, int64_t timestamp_ns);
void hos_android_set_rumble_cb(HosAndroidRumbleCb cb);
void hos_display_close(void);
int claysong_main(int argc, char **argv);
int rx_query_cache_key_info(char key_out[17], char *driver_out, size_t driver_cap,
                            char *engine_out, size_t engine_cap);

typedef void *(*PFN_adrenotools_open_libvulkan)(
    int dlopenMode, int featureFlags, const char *tmpLibDir, const char *hookLibDir,
    const char *customDriverDir, const char *customDriverName, const char *fileRedirectDir,
    void **userMappingHandle);

static char g_data_dir[512];
static char g_internal_dir[512];
static char g_native_lib_dir[512];
static int g_started = 0;
static int g_turnip_inited = 0;
static pthread_mutex_t g_mu = PTHREAD_MUTEX_INITIALIZER;

/* Rootless BatteryManager power/energy telemetry hook (queried by host/control.c) */
static pthread_mutex_t g_batt_mu = PTHREAD_MUTEX_INITIALIZER;
static JavaVM *g_batt_vm = NULL;
static jobject g_batt_ctx = NULL;
static jobject g_batt_mgr = NULL;
static jmethodID g_batt_get_int_prop = NULL;
static jmethodID g_ctx_reg_receiver = NULL;
static jclass g_intent_filter_cls = NULL;
static jmethodID g_intent_filter_ctor = NULL;
static jmethodID g_intent_get_int_extra = NULL;
static int g_batt_jni_inited = 0;

static void batt_jni_init_locked(JNIEnv *env) {
    if (g_batt_jni_inited || !env || !g_batt_ctx) return;
    g_batt_jni_inited = 1;

    jclass ctx_cls = (*env)->GetObjectClass(env, g_batt_ctx);
    if (!ctx_cls) goto fail;
    jmethodID get_svc = (*env)->GetMethodID(env, ctx_cls, "getSystemService",
                                            "(Ljava/lang/String;)Ljava/lang/Object;");
    g_ctx_reg_receiver = (*env)->GetMethodID(
        env, ctx_cls, "registerReceiver",
        "(Landroid/content/BroadcastReceiver;Landroid/content/IntentFilter;)Landroid/content/Intent;");
    if (get_svc) {
        jstring svc_name = (*env)->NewStringUTF(env, "battery");
        if (svc_name) {
            jobject bm = (*env)->CallObjectMethod(env, g_batt_ctx, get_svc, svc_name);
            (*env)->DeleteLocalRef(env, svc_name);
            if ((*env)->ExceptionCheck(env)) {
                (*env)->ExceptionClear(env);
                bm = NULL;
            }
            if (bm) {
                jclass bm_cls = (*env)->GetObjectClass(env, bm);
                if (bm_cls) {
                    g_batt_get_int_prop = (*env)->GetMethodID(env, bm_cls, "getIntProperty", "(I)I");
                    (*env)->DeleteLocalRef(env, bm_cls);
                }
                if (g_batt_get_int_prop) {
                    g_batt_mgr = (*env)->NewGlobalRef(env, bm);
                }
                (*env)->DeleteLocalRef(env, bm);
            }
        }
    }
    (*env)->DeleteLocalRef(env, ctx_cls);

    jclass if_cls = (*env)->FindClass(env, "android/content/IntentFilter");
    if (if_cls) {
        g_intent_filter_ctor = (*env)->GetMethodID(env, if_cls, "<init>", "(Ljava/lang/String;)V");
        if (g_intent_filter_ctor) {
            g_intent_filter_cls = (jclass)(*env)->NewGlobalRef(env, if_cls);
        }
        (*env)->DeleteLocalRef(env, if_cls);
    }

    jclass intent_cls = (*env)->FindClass(env, "android/content/Intent");
    if (intent_cls) {
        g_intent_get_int_extra = (*env)->GetMethodID(env, intent_cls, "getIntExtra", "(Ljava/lang/String;I)I");
        (*env)->DeleteLocalRef(env, intent_cls);
    }

fail:
    if ((*env)->ExceptionCheck(env)) (*env)->ExceptionClear(env);
}

__attribute__((visibility("default")))
int hos_android_get_battery_power(int64_t *out_current_ua, int32_t *out_voltage_mv,
                                  int32_t *out_status, double *out_power_mw) {
    pthread_mutex_lock(&g_batt_mu);
    if (!g_batt_vm || !g_batt_ctx) {
        pthread_mutex_unlock(&g_batt_mu);
        return 0;
    }
    JNIEnv *env = NULL;
    int attached = 0;
    jint st = (*g_batt_vm)->GetEnv(g_batt_vm, (void **)&env, JNI_VERSION_1_6);
    if (st == JNI_EDETACHED) {
        if ((*g_batt_vm)->AttachCurrentThread(g_batt_vm, &env, NULL) != JNI_OK || !env) {
            pthread_mutex_unlock(&g_batt_mu);
            return 0;
        }
        attached = 1;
    } else if (st != JNI_OK || !env) {
        pthread_mutex_unlock(&g_batt_mu);
        return 0;
    }

    if (!g_batt_jni_inited) batt_jni_init_locked(env);

    int ok = 0;
    int64_t current_ua = 0;
    int32_t voltage_mv = 0;
    int32_t batt_status = 0;

    /* BatteryManager.BATTERY_PROPERTY_CURRENT_NOW == 2 */
    if (g_batt_mgr && g_batt_get_int_prop) {
        jint cur = (*env)->CallIntMethod(env, g_batt_mgr, g_batt_get_int_prop, (jint)2);
        if ((*env)->ExceptionCheck(env)) {
            (*env)->ExceptionClear(env);
        } else if (cur != INT32_MIN) {
            current_ua = (int64_t)cur;
            ok = 1;
        }
    }

    /* Sticky ACTION_BATTERY_CHANGED intent for voltage (mV) and status */
    if (g_ctx_reg_receiver && g_intent_filter_cls && g_intent_filter_ctor && g_intent_get_int_extra) {
        jstring action = (*env)->NewStringUTF(env, "android.intent.action.BATTERY_CHANGED");
        if (action) {
            jobject filter = (*env)->NewObject(env, g_intent_filter_cls, g_intent_filter_ctor, action);
            (*env)->DeleteLocalRef(env, action);
            if (filter) {
                jobject intent = (*env)->CallObjectMethod(env, g_batt_ctx, g_ctx_reg_receiver, NULL, filter);
                (*env)->DeleteLocalRef(env, filter);
                if ((*env)->ExceptionCheck(env)) {
                    (*env)->ExceptionClear(env);
                    intent = NULL;
                }
                if (intent) {
                    jstring k_volt = (*env)->NewStringUTF(env, "voltage");
                    jstring k_stat = (*env)->NewStringUTF(env, "status");
                    if (k_volt) {
                        jint v = (*env)->CallIntMethod(env, intent, g_intent_get_int_extra, k_volt, (jint)0);
                        if (!(*env)->ExceptionCheck(env)) {
                            if (v > 100000) v /= 1000; /* normalize uV -> mV if HAL reports uV */
                            voltage_mv = (int32_t)v;
                        } else {
                            (*env)->ExceptionClear(env);
                        }
                        (*env)->DeleteLocalRef(env, k_volt);
                    }
                    if (k_stat) {
                        jint s = (*env)->CallIntMethod(env, intent, g_intent_get_int_extra, k_stat, (jint)0);
                        if (!(*env)->ExceptionCheck(env)) {
                            batt_status = (int32_t)s;
                        } else {
                            (*env)->ExceptionClear(env);
                        }
                        (*env)->DeleteLocalRef(env, k_stat);
                    }
                    (*env)->DeleteLocalRef(env, intent);
                    if (voltage_mv > 0) ok = 1;
                }
            }
        }
    }

    if ((*env)->ExceptionCheck(env)) (*env)->ExceptionClear(env);
    if (attached) (*g_batt_vm)->DetachCurrentThread(g_batt_vm);
    pthread_mutex_unlock(&g_batt_mu);

    if (!ok) return 0;
    double power_mw = (voltage_mv > 0) ? (fabs((double)current_ua) * (double)voltage_mv) / 1e6 : 0.0;
    if (out_current_ua) *out_current_ua = current_ua;
    if (out_voltage_mv) *out_voltage_mv = voltage_mv;
    if (out_status) *out_status = batt_status;
    if (out_power_mw) *out_power_mw = power_mw;
    return 1;
}

/* E4: ONE unified env loader used identically by play (game_thread),
 * nativeRunHeadlessShaderPrecompile, and nativeQueryCacheKey. */
static void apply_base_run_defaults(const char *data_dir) {
    if (data_dir && data_dir[0]) {
        char cache_dir[512];
        snprintf(cache_dir, sizeof cache_dir, "%s/cache", data_dir);
        mkdir(cache_dir, 0755);
        setenv("CLAYSONG_SHADER_CACHE", cache_dir, 0);
    }
    setenv("HOS_LAZY_COMMIT", "1", 0);
    setenv("HOS_MEMORY_MB", "9809", 0);
    setenv("RX_VK_MESH_FALLBACK", "1", 0);
    setenv("RX_VK_PLACED_LATER_MB", "64", 0);
    setenv("RX_VK_PASS_TIMING", "2", 0);
    setenv("MESA_SHADER_CACHE_DISABLE", "false", 0);
    setenv("MESA_DISK_CACHE_SINGLE_FILE", "0", 0);
    setenv("MESA_DISK_CACHE_MULTI_FILE", "1", 0);
    setenv("MESA_SHADER_CACHE_MAX_SIZE", "4G", 0);
}

/* Test hook: CLAYSONG_TEST_RLIMIT_DATA_MB=N caps this process's private writable memory (RLIMIT_DATA, Linux 4.7+: Scudo's
 * primary and secondary regions count, the GPU's shared buffer mappings do not) at N MB, so that a large allocation fails at a
 * known size, as it does on a phone with little MemAvailable. The soft limit only. VmData before is logged: N is meant above it */
static void apply_test_rlimit_data(void) {
    const char *mb = getenv("CLAYSONG_TEST_RLIMIT_DATA_MB");
    unsigned long long n = mb && mb[0] ? strtoull(mb, NULL, 10) : 0;
    if (!n) return;
    if (n > (1ull << 24)) n = 1ull << 24;   /* (16 TB: n << 20 cannot overflow) */
    char vm_data[64] = "?";
    FILE *st = fopen("/proc/self/status", "r");
    if (st) {
        char line[256];
        while (fgets(line, sizeof line, st))
            if (!strncmp(line, "VmData:", 7)) {
                snprintf(vm_data, sizeof vm_data, "%s", line + 7 + strspn(line + 7, " \t"));
                vm_data[strcspn(vm_data, "\n")] = 0;
                break;
            }
        fclose(st);
    }
    struct rlimit rl;
    if (getrlimit(RLIMIT_DATA, &rl) != 0) rl.rlim_max = RLIM_INFINITY;
    rl.rlim_cur = (rlim_t)(n << 20);
    if (rl.rlim_max != RLIM_INFINITY && rl.rlim_cur > rl.rlim_max) rl.rlim_cur = rl.rlim_max;
    if (setrlimit(RLIMIT_DATA, &rl) == 0)
        CLOG("test: RLIMIT_DATA set to %llu MB (CLAYSONG_TEST_RLIMIT_DATA_MB), VmData was %s", n, vm_data);
    else
        CERR("test: RLIMIT_DATA %llu MB refused (%s), VmData %s", n, strerror(errno), vm_data);
}

/* The names the last env file set: a later load (the launcher's key queries run one after another in one process) first
 * takes them out, so a query's key never depends on an earlier query's file (2026-12-11) */
static char *g_env_loaded[1024];
static int g_env_loaded_n;

static void load_env_file_for_run(const char *env_path, const char *data_dir) {
    for (int i = 0; i < g_env_loaded_n; i++) {
        unsetenv(g_env_loaded[i]);
        free(g_env_loaded[i]);
    }
    g_env_loaded_n = 0;
    apply_base_run_defaults(data_dir);
    FILE *f = env_path && env_path[0] ? fopen(env_path, "r") : NULL;
    if (f) {
        char line[1024];
        while (fgets(line, sizeof line, f)) {
            size_t n = strlen(line);
            while (n > 0 && (line[n - 1] == '\n' || line[n - 1] == '\r')) line[--n] = 0;
            if (!n || line[0] == '#') continue;
            char *eq = strchr(line, '=');
            if (!eq || eq == line) continue;
            *eq = 0;
            setenv(line, eq + 1, 1);
            if (g_env_loaded_n < (int)(sizeof g_env_loaded / sizeof g_env_loaded[0])) {
                char *name = strdup(line);
                if (name) g_env_loaded[g_env_loaded_n++] = name;
            }
            CLOG("env: %s=%s", line, eq + 1);
        }
        fclose(f);
    }
    apply_test_rlimit_data();   /* (after the env file: it is where a run sets it) */
}

#ifdef CLAYSONG_LIFTED_PGO_GEN
extern void __llvm_profile_set_filename(const char *name) __attribute__((weak));
extern void __llvm_profile_reset_counters(void) __attribute__((weak));
extern int __llvm_profile_write_file(void) __attribute__((weak));

static void *lifted_pgo_poller(void *arg) {
    char *path = (char *)arg;
    char reset_path[600], dump_path[600];
    snprintf(reset_path, sizeof reset_path, "%s.reset", path);
    snprintf(dump_path, sizeof dump_path, "%s.dump", path);
    if (__llvm_profile_set_filename) {
        __llvm_profile_set_filename(path);
    }
    CLOG("lifted_pgo_poller started: file=%s", path);
    for (;;) {
        usleep(500000);
        if (access(reset_path, F_OK) == 0) {
            if (__llvm_profile_reset_counters) {
                __llvm_profile_reset_counters();
                CLOG("lifted_pgo_poller: counters reset");
            }
            unlink(reset_path);
        }
        if (access(dump_path, F_OK) == 0) {
            if (__llvm_profile_set_filename) __llvm_profile_set_filename(path);
            int rc = __llvm_profile_write_file ? __llvm_profile_write_file() : -1;
            CLOG("lifted_pgo_poller: write_file(%s) rc=%d", path, rc);
            unlink(dump_path);
        }
    }
    return NULL;
}
#endif

/* CLAYSONG_TURNIP_ONCE=1: a second init_turnip() in the same process (nativeQueryCacheKey, then game_thread) reuses the
   driver handle loaded by the first instead of a second adrenotools load (a second libturnip + libvulkan + hook copy, idle,
   ~1 MB anon+swap: Wave_304 smaps). Same driver name only; the env setup above the load still runs each call. Off = as before */
static pthread_mutex_t g_turnip_mu = PTHREAD_MUTEX_INITIALIZER;
static void *g_turnip_vk;
static char g_turnip_drv[256];
static void init_turnip_locked(void);
static void init_turnip(void) {
    pthread_mutex_lock(&g_turnip_mu);
    init_turnip_locked();
    pthread_mutex_unlock(&g_turnip_mu);
}

static void init_turnip_locked(void) {
    /* Resolve our own native lib dir from dladdr (adrenotools requires trailing '/') */
    Dl_info di;
    if (dladdr((void *)&init_turnip, &di) && di.dli_fname) {
        snprintf(g_native_lib_dir, sizeof g_native_lib_dir, "%s", di.dli_fname);
        char *slash = strrchr(g_native_lib_dir, '/');
        if (slash) slash[1] = 0;
    }
    char tmp_dir[512];
    snprintf(tmp_dir, sizeof tmp_dir, "%s/adrenotools_tmp/", g_internal_dir[0] ? g_internal_dir : g_data_dir);
    mkdir(tmp_dir, 0755);
    if (g_internal_dir[0]) {
        char mesa_dir[512];
        snprintf(mesa_dir, sizeof mesa_dir, "%s/mesa_cache", g_internal_dir);
        mkdir(mesa_dir, 0755);
        setenv("MESA_SHADER_CACHE_DIR", mesa_dir, 1);
        setenv("MESA_SHADER_CACHE_DISABLE", "false", 0);
        setenv("MESA_DISK_CACHE_SINGLE_FILE", "0", 0);
        setenv("MESA_DISK_CACHE_MULTI_FILE", "1", 0);
        setenv("MESA_SHADER_CACHE_MAX_SIZE", "4G", 0);
        CLOG("Mesa internal shader cache dir: %s", mesa_dir);
    }

    /* ADRENOTOOLS_DRIVER_CUSTOM = 1 << 0 */
    const char *drv = getenv("CLAYSONG_DRIVER");
    if (!drv || !*drv) drv = "libturnip.so";
    const char *once = getenv("CLAYSONG_TURNIP_ONCE");
    if (once && once[0] == '1' && g_turnip_vk && !strcmp(g_turnip_drv, drv)) {
        char hbuf[32];
        snprintf(hbuf, sizeof hbuf, "%llx", (unsigned long long)(uintptr_t)g_turnip_vk);
        setenv("CLAYSONG_VK_HANDLE", hbuf, 1);
        hos_android_set_vulkan_handle(g_turnip_vk);
        CLOG("turnip: reused the loaded driver %s (handle=0x%s, CLAYSONG_TURNIP_ONCE)", drv, hbuf);
        fprintf(stderr, "turnip: reused the loaded driver %s (handle=0x%s, CLAYSONG_TURNIP_ONCE)\n", drv, hbuf);
        return;
    }
    void *at = dlopen("libadrenotools.so", RTLD_NOW | RTLD_LOCAL);
    if (!at) {
        CERR("dlopen(libadrenotools.so) failed: %s", dlerror());
        return;
    }
    PFN_adrenotools_open_libvulkan open_vk =
        (PFN_adrenotools_open_libvulkan)dlsym(at, "adrenotools_open_libvulkan");
    if (!open_vk) {
        CERR("dlsym(adrenotools_open_libvulkan) failed");
        return;
    }
    void *vk = open_vk(RTLD_NOW, 1, tmp_dir, g_native_lib_dir, g_native_lib_dir, drv, NULL, NULL);
    if (vk) {
        g_turnip_inited = 1;
        g_turnip_vk = vk;
        snprintf(g_turnip_drv, sizeof g_turnip_drv, "%s", drv);
        char hbuf[32];
        snprintf(hbuf, sizeof hbuf, "%llx", (unsigned long long)(uintptr_t)vk);
        setenv("CLAYSONG_VK_HANDLE", hbuf, 1);
        CLOG("Loaded %s via libadrenotools (dir=%s, tmp=%s, handle=0x%s)", drv, g_native_lib_dir, tmp_dir, hbuf);
        hos_android_set_vulkan_handle(vk);
    } else {
        CERR("adrenotools_open_libvulkan failed (dir=%s, tmp=%s): %s", g_native_lib_dir, tmp_dir, dlerror());
    }
}

static void copy_tree(const char *src, const char *dst) {
    DIR *d = opendir(src);
    if (!d) return;
    mkdir(dst, 0755);
    struct dirent *e;
    while ((e = readdir(d))) {
        if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
        char sp[1024], dp[1024];
        snprintf(sp, sizeof sp, "%s/%s", src, e->d_name);
        snprintf(dp, sizeof dp, "%s/%s", dst, e->d_name);
        struct stat st;
        if (stat(sp, &st) != 0) continue;
        if (S_ISDIR(st.st_mode)) {
            copy_tree(sp, dp);
        } else if (S_ISREG(st.st_mode)) {
            FILE *in = fopen(sp, "rb");
            FILE *out = fopen(dp, "wb");
            if (in && out) {
                char buf[32768];
                size_t n;
                while ((n = fread(buf, 1, sizeof buf, in)) > 0) fwrite(buf, 1, n, out);
            }
            if (in) fclose(in);
            if (out) fclose(out);
        }
    }
    closedir(d);
}

static void seed_owner_save(const char *user_dir) {
    char save_root[600], dst[700], probe[800], src1[700];
    snprintf(save_root, sizeof save_root, "%s/save", user_dir);
    mkdir(save_root, 0755);
    snprintf(dst, sizeof dst, "%s/5a3c9e1f0b7d24680000000000000001", save_root);
    snprintf(probe, sizeof probe, "%s/slot_00", dst);
    struct stat st;
    if (stat(probe, &st) == 0) return;
    snprintf(src1, sizeof src1, "%s/0400486024DEC000", save_root);
    if (stat(src1, &st) == 0 && S_ISDIR(st.st_mode)) {
        CLOG("Seeding save from %s -> %s", src1, dst);
        copy_tree(src1, dst);
    } else if (stat("/sdcard/Switch2/saves-upstream/0400486024DEC000", &st) == 0 && S_ISDIR(st.st_mode)) {
        CLOG("Seeding save from /sdcard/Switch2/saves-upstream/0400486024DEC000 -> %s", dst);
        copy_tree("/sdcard/Switch2/saves-upstream/0400486024DEC000", dst);
    }
}

static void *game_thread(void *arg) {
    (void)arg;
#ifdef M_DECAY_TIME
    mallopt(M_DECAY_TIME, 1);
#endif
    chdir(g_data_dir);

    /* Redirect stdout/stderr to claysong.log for ADB inspection */
    char log_path[512];
    snprintf(log_path, sizeof log_path, "%s/claysong.log", g_data_dir);
    { FILE *t = fopen(log_path, "w"); if (t) fclose(t); else CLOG("log %s not opened: %s", log_path, strerror(errno)); }   /* truncate once, then both in append: a "w" stdout kept its own offset and overwrote stderr's lines from the top */
    if (!freopen(log_path, "a", stdout)) CLOG("stdout to %s: %s", log_path, strerror(errno));
    freopen(log_path, "a", stderr);
    setvbuf(stdout, NULL, _IOLBF, 0);
    setvbuf(stderr, NULL, _IONBF, 0);

    /* Unified env loading (identical between play, prepare, and cache-key query) */
    char env_path[512];
    snprintf(env_path, sizeof env_path, "%s/env.txt", g_data_dir);
    load_env_file_for_run(env_path, g_data_dir);

#ifdef CLAYSONG_LIFTED_PGO_GEN
    {
        const char *lifted_pgo = getenv("CLAYSONG_LIFTED_PGO_FILE");
        if (lifted_pgo && lifted_pgo[0]) {
            pthread_t pgo_th;
            if (pthread_create(&pgo_th, NULL, lifted_pgo_poller, strdup(lifted_pgo)) == 0) {
                pthread_detach(pgo_th);
            }
        }
    }
#endif

    char ctl_path[512];
    snprintf(ctl_path, sizeof ctl_path, "%s/ctl.txt", g_data_dir);
    hos_android_set_ctl_path(ctl_path);

    init_turnip();

    char image_path[512], user_dir[512];
    snprintf(image_path, sizeof image_path, "%s/image.bin", g_data_dir);
    snprintf(user_dir, sizeof user_dir, "%s/user", g_data_dir);
    mkdir(user_dir, 0755);
    seed_owner_save(user_dir);
    const char *prep = getenv("CLAYSONG_PREPARE_ONLY");
    if (!prep || !prep[0]) prep = getenv("LONGSHOT_PREPARE_ONLY");
    if (prep && prep[0] == '1') {
        char *pargv[] = { "claysong", "--prepare-shaders", "--compile-shaders", "all", "--user", user_dir, NULL };
        setvbuf(stdout, NULL, _IOLBF, 0);
        setvbuf(stderr, NULL, _IONBF, 0);
        CLOG("Starting claysong_main (--prepare-shaders --compile-shaders all): user=%s", user_dir);
        int rc = claysong_main(6, pargv);
        CLOG("claysong_main (--prepare-shaders) exited with %d", rc);
        fflush(stdout);
        fflush(stderr);
        _exit(rc);
    }
    char *argv[] = { "claysong", image_path, "--user", user_dir, NULL };
    CLOG("Starting claysong_main: image=%s user=%s", image_path, user_dir);
    int rc = claysong_main(4, argv);
    CLOG("claysong_main exited with %d", rc);
    return NULL;
}

static void on_window_created(ANativeActivity *activity, ANativeWindow *window) {
    (void)activity;
    int w = ANativeWindow_getWidth(window);
    int h = ANativeWindow_getHeight(window);
    if (w > 0 && h > 0 && h > w) { int t = w; w = h; h = t; }
    CLOG("onNativeWindowCreated: %p (%dx%d)", (void *)window, w, h);
    hos_android_set_window(window, w, h);

    pthread_mutex_lock(&g_mu);
    if (!g_started) {
        g_started = 1;
        pthread_t th;
        pthread_attr_t attr;
        pthread_attr_init(&attr);
        pthread_attr_setstacksize(&attr, 8 * 1024 * 1024);
        pthread_create(&th, &attr, game_thread, NULL);
        pthread_detach(th);
        pthread_attr_destroy(&attr);
    }
    pthread_mutex_unlock(&g_mu);
}

static void on_window_resized(ANativeActivity *activity, ANativeWindow *window) {
    (void)activity;
    int w = ANativeWindow_getWidth(window);
    int h = ANativeWindow_getHeight(window);
    if (w > 0 && h > 0 && h > w) { int t = w; w = h; h = t; }
    CLOG("onNativeWindowResized: %p (%dx%d)", (void *)window, w, h);
    hos_android_set_window(window, w, h);
}

static void on_window_destroyed(ANativeActivity *activity, ANativeWindow *window) {
    (void)activity; (void)window;
    CLOG("onNativeWindowDestroyed");
    hos_android_set_window(NULL, 0, 0);
}

static void apply_immersive_fullscreen(ANativeActivity *activity) {
    if (!activity || !activity->env || !activity->clazz) return;
    /* FLAG_FULLSCREEN (0x400) | FLAG_KEEP_SCREEN_ON (0x80) | FLAG_LAYOUT_IN_SCREEN (0x100) | FLAG_LAYOUT_NO_LIMITS (0x200) */
    ANativeActivity_setWindowFlags(activity, 0x00000400 | 0x00000080 | 0x00000100 | 0x00000200, 0);
    JNIEnv *env = activity->env;
    jclass act_cls = (*env)->GetObjectClass(env, activity->clazz);
    if (!act_cls) return;
    jmethodID get_win = (*env)->GetMethodID(env, act_cls, "getWindow", "()Landroid/view/Window;");
    jobject win = get_win ? (*env)->CallObjectMethod(env, activity->clazz, get_win) : NULL;
    if (win) {
        jclass win_cls = (*env)->GetObjectClass(env, win);
        /* Set layoutInDisplayCutoutMode = LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS (3) */
        jmethodID get_attrs = (*env)->GetMethodID(env, win_cls, "getAttributes", "()Landroid/view/WindowManager$LayoutParams;");
        jmethodID set_attrs = (*env)->GetMethodID(env, win_cls, "setAttributes", "(Landroid/view/WindowManager$LayoutParams;)V");
        if (get_attrs && set_attrs) {
            jobject lp = (*env)->CallObjectMethod(env, win, get_attrs);
            if (lp) {
                jclass lp_cls = (*env)->GetObjectClass(env, lp);
                jfieldID cutout_f = (*env)->GetFieldID(env, lp_cls, "layoutInDisplayCutoutMode", "I");
                if (cutout_f) {
                    (*env)->SetIntField(env, lp, cutout_f, 3); /* ALWAYS */
                    (*env)->CallVoidMethod(env, win, set_attrs, lp);
                }
                (*env)->DeleteLocalRef(env, lp_cls);
                (*env)->DeleteLocalRef(env, lp);
            }
        }
        /* Hide status & navigation bars with IMMERSIVE_STICKY */
        jmethodID get_decor = (*env)->GetMethodID(env, win_cls, "getDecorView", "()Landroid/view/View;");
        jobject decor = get_decor ? (*env)->CallObjectMethod(env, win, get_decor) : NULL;
        if (decor) {
            jclass view_cls = (*env)->GetObjectClass(env, decor);
            jmethodID set_vis = (*env)->GetMethodID(env, view_cls, "setSystemUiVisibility", "(I)V");
            if (set_vis) {
                /* SYSTEM_UI_FLAG_IMMERSIVE_STICKY(0x1000) | FULLSCREEN(0x4) | HIDE_NAVIGATION(0x2) |
                   LAYOUT_FULLSCREEN(0x400) | LAYOUT_HIDE_NAVIGATION(0x200) | LAYOUT_STABLE(0x100) */
                (*env)->CallVoidMethod(env, decor, set_vis, 0x1706);
            }
            (*env)->DeleteLocalRef(env, view_cls);
            (*env)->DeleteLocalRef(env, decor);
        }
        (*env)->DeleteLocalRef(env, win_cls);
        (*env)->DeleteLocalRef(env, win);
    }
    (*env)->DeleteLocalRef(env, act_cls);
    if ((*env)->ExceptionCheck(env)) (*env)->ExceptionClear(env);
}

static void on_window_focus_changed(ANativeActivity *activity, int hasFocus) {
    if (hasFocus) apply_immersive_fullscreen(activity);
}

static int on_input_event(int fd, int events, void *data) {
    (void)fd; (void)events;
    AInputQueue *queue = (AInputQueue *)data;
    AInputEvent *ev = NULL;
    while (AInputQueue_getEvent(queue, &ev) >= 0) {
        AInputQueue_finishEvent(queue, ev, 0);
    }
    return 1; /* keep callback registered */
}

static void on_input_queue_created(ANativeActivity *activity, AInputQueue *queue) {
    (void)activity;
    ALooper *looper = ALooper_forThread();
    CLOG("onInputQueueCreated: queue=%p looper=%p", (void*)queue, (void*)looper);
    if (queue) {
        AInputEvent *ev = NULL;
        while (AInputQueue_getEvent(queue, &ev) >= 0) {
            AInputQueue_finishEvent(queue, ev, 0);
        }
        if (looper) AInputQueue_attachLooper(queue, looper, ALOOPER_POLL_CALLBACK, on_input_event, queue);
    }
}

static void on_input_queue_destroyed(ANativeActivity *activity, AInputQueue *queue) {
    (void)activity;
    if (queue) AInputQueue_detachLooper(queue);
}

static void on_pause(ANativeActivity *activity) {
    (void)activity;
    CLOG("onPause");
    hos_android_audio_set_paused(1);
}

static void on_resume(ANativeActivity *activity) {
    (void)activity;
    CLOG("onResume");
    hos_android_audio_set_paused(0);
}

static void on_destroy(ANativeActivity *activity) {
    (void)activity;
    CLOG("onDestroy");
    pthread_mutex_lock(&g_batt_mu);
    if (g_batt_vm && activity && activity->env) {
        JNIEnv *env = activity->env;
        if (g_batt_mgr) { (*env)->DeleteGlobalRef(env, g_batt_mgr); g_batt_mgr = NULL; }
        if (g_intent_filter_cls) { (*env)->DeleteGlobalRef(env, g_intent_filter_cls); g_intent_filter_cls = NULL; }
        if (g_batt_ctx) { (*env)->DeleteGlobalRef(env, g_batt_ctx); g_batt_ctx = NULL; }
        g_batt_jni_inited = 0;
    }
    g_batt_vm = NULL;
    pthread_mutex_unlock(&g_batt_mu);
    hos_display_close();
}

__attribute__((visibility("default")))
void ANativeActivity_onCreate(ANativeActivity *activity, void *savedState, size_t savedStateSize) {
    (void)savedState; (void)savedStateSize;
    pthread_mutex_lock(&g_batt_mu);
    if (activity && activity->vm && activity->env && activity->clazz) {
        g_batt_vm = activity->vm;
        if (g_batt_ctx) (*activity->env)->DeleteGlobalRef(activity->env, g_batt_ctx);
        g_batt_ctx = (*activity->env)->NewGlobalRef(activity->env, activity->clazz);
        g_batt_jni_inited = 0;
    }
    pthread_mutex_unlock(&g_batt_mu);
    const char *dir = activity->externalDataPath ? activity->externalDataPath : activity->internalDataPath;
    snprintf(g_data_dir, sizeof g_data_dir, "%s", dir ? dir : "/sdcard/Android/data/io.claysong.bench/files");
    if (activity->internalDataPath) snprintf(g_internal_dir, sizeof g_internal_dir, "%s", activity->internalDataPath);
    mkdir(g_data_dir, 0755);
    if (g_internal_dir[0]) mkdir(g_internal_dir, 0755);
    CLOG("ANativeActivity_onCreate: data_dir=%s", g_data_dir);
    apply_immersive_fullscreen(activity);
    activity->callbacks->onNativeWindowCreated = on_window_created;
    activity->callbacks->onNativeWindowResized = on_window_resized;
    activity->callbacks->onNativeWindowDestroyed = on_window_destroyed;
    activity->callbacks->onWindowFocusChanged = on_window_focus_changed;
    activity->callbacks->onInputQueueCreated = on_input_queue_created;
    activity->callbacks->onInputQueueDestroyed = on_input_queue_destroyed;
    activity->callbacks->onPause = on_pause;
    activity->callbacks->onResume = on_resume;
    activity->callbacks->onDestroy = on_destroy;
}

/* ============================================================================
 * EngineApiBridge JNI Hooks (io.github.claysong.android.EngineApiBridge)
 * ============================================================================ */

/* Exact bit positions from TouchControllerModel.kt (buttonsMask) */
#define CLAYSONG_BTN_A          (1 << 0)   /* 0x00001 */
#define CLAYSONG_BTN_B          (1 << 1)   /* 0x00002 */
#define CLAYSONG_BTN_X          (1 << 2)   /* 0x00004 */
#define CLAYSONG_BTN_Y          (1 << 3)   /* 0x00008 */
#define CLAYSONG_BTN_L          (1 << 4)   /* 0x00010 */
#define CLAYSONG_BTN_R          (1 << 5)   /* 0x00020 */
#define CLAYSONG_BTN_ZL         (1 << 6)   /* 0x00040 */
#define CLAYSONG_BTN_ZR         (1 << 7)   /* 0x00080 */
#define CLAYSONG_BTN_PLUS       (1 << 8)   /* 0x00100 */
#define CLAYSONG_BTN_MINUS      (1 << 9)   /* 0x00200 */
#define CLAYSONG_BTN_L3         (1 << 10)  /* 0x00400 */
#define CLAYSONG_BTN_R3         (1 << 11)  /* 0x00800 */
#define CLAYSONG_BTN_DPAD_UP    (1 << 12)  /* 0x01000 */
#define CLAYSONG_BTN_DPAD_DOWN  (1 << 13)  /* 0x02000 */
#define CLAYSONG_BTN_DPAD_LEFT  (1 << 14)  /* 0x04000 */
#define CLAYSONG_BTN_DPAD_RIGHT (1 << 15)  /* 0x08000 */
#define CLAYSONG_BTN_C_UP       (1 << 16)  /* 0x10000 */
#define CLAYSONG_BTN_C_DOWN     (1 << 17)  /* 0x20000 */
#define CLAYSONG_BTN_C_LEFT     (1 << 18)  /* 0x40000 */
#define CLAYSONG_BTN_C_RIGHT    (1 << 19)  /* 0x80000 */

/* Switch HidNpadButton bit positions (matching nn_hid.c enum B_*) */
#define SW_BIT_A     (1ULL << 0)
#define SW_BIT_B     (1ULL << 1)
#define SW_BIT_X     (1ULL << 2)
#define SW_BIT_Y     (1ULL << 3)
#define SW_BIT_LS    (1ULL << 4)
#define SW_BIT_RS    (1ULL << 5)
#define SW_BIT_L     (1ULL << 6)
#define SW_BIT_R     (1ULL << 7)
#define SW_BIT_ZL    (1ULL << 8)
#define SW_BIT_ZR    (1ULL << 9)
#define SW_BIT_PLUS  (1ULL << 10)
#define SW_BIT_MINUS (1ULL << 11)
#define SW_BIT_LEFT  (1ULL << 12)
#define SW_BIT_UP    (1ULL << 13)
#define SW_BIT_RIGHT (1ULL << 14)
#define SW_BIT_DOWN  (1ULL << 15)

static int32_t clamp_stick_axis(float v) {
    if (!(v == v)) return 0; /* NaN guard */
    if (v > 1.0f) v = 1.0f;
    if (v < -1.0f) v = -1.0f;
    int32_t s = (int32_t)lroundf(v * 32767.0f);
    if (s > 32767) s = 32767;
    if (s < -32767) s = -32767;
    return s;
}

static uint64_t monotonic_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)(ts.tv_nsec / 1000000L);
}

static JavaVM *g_jvm = NULL;
static pthread_mutex_t g_cb_mu = PTHREAD_MUTEX_INITIALIZER;
static jobject g_rumble_listener = NULL;
static jmethodID g_rumble_mid = NULL;
static jobject g_led_listener = NULL;
static uint64_t g_last_rumble_ms = 0;
static int g_last_rumble_nonzero = 0;

static volatile int g_emulation_paused = 0;
static volatile int g_perf_hud_level = 0;
static volatile int g_hdr_mode = 0;
static volatile int g_fps_vote_enabled = 0;
static volatile int g_fps_vote_target = 0;
static volatile int g_precompile_paused = 0;

static void android_rumble_dispatch(int pad_index, float low, float high, int duration_ms) {
    const int nonzero = (low > 0.001f || high > 0.001f);
    const uint64_t now = monotonic_ms();

    pthread_mutex_lock(&g_cb_mu);
    JavaVM *vm = g_jvm;
    jobject listener = g_rumble_listener;
    jmethodID mid = g_rumble_mid;
    if (!vm || !listener || !mid) {
        pthread_mutex_unlock(&g_cb_mu);
        return;
    }
    /* Drop repeated idle-zero callbacks before the 30 ms timer to avoid 33 Hz JNI overhead. */
    if (!nonzero && !g_last_rumble_nonzero) {
        pthread_mutex_unlock(&g_cb_mu);
        return;
    }
    /* Rate-limit steady rumble updates to ~33 Hz, always allowing start/stop transitions. */
    if (nonzero == g_last_rumble_nonzero && (now - g_last_rumble_ms) < 30ULL) {
        pthread_mutex_unlock(&g_cb_mu);
        return;
    }
    g_last_rumble_ms = now;
    g_last_rumble_nonzero = nonzero;

    JNIEnv *env = NULL;
    jint res = (*vm)->GetEnv(vm, (void **)&env, JNI_VERSION_1_6);
    if (res == JNI_EDETACHED) {
        if ((*vm)->AttachCurrentThreadAsDaemon(vm, &env, NULL) != JNI_OK) {
            env = NULL;
        }
    } else if (res != JNI_OK) {
        env = NULL;
    }
    if (env) {
        (*env)->CallVoidMethod(env, listener, mid, (jint)pad_index, (jfloat)low, (jfloat)high, (jint)duration_ms);
        if ((*env)->ExceptionCheck(env)) (*env)->ExceptionClear(env);
    }
    pthread_mutex_unlock(&g_cb_mu);
}

/* Priority #1 (REQ-09): Virtual touch + USB/Bluetooth controller input */
__attribute__((visibility("default")))
JNIEXPORT void JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeSubmitVirtualPadState(
    JNIEnv *env, jobject thiz,
    jint buttonsMask,
    jfloat lx, jfloat ly,
    jfloat rx, jfloat ry,
    jfloat lt, jfloat rt) {
    (void)env; (void)thiz;
    uint64_t sw = 0;
    const uint32_t m = (uint32_t)buttonsMask;
    if (m & CLAYSONG_BTN_A)          sw |= SW_BIT_A;
    if (m & CLAYSONG_BTN_B)          sw |= SW_BIT_B;
    if (m & CLAYSONG_BTN_X)          sw |= SW_BIT_X;
    if (m & CLAYSONG_BTN_Y)          sw |= SW_BIT_Y;
    if (m & CLAYSONG_BTN_L)          sw |= SW_BIT_L;
    if (m & CLAYSONG_BTN_R)          sw |= SW_BIT_R;
    if (m & CLAYSONG_BTN_ZL)         sw |= SW_BIT_ZL;
    if (m & CLAYSONG_BTN_ZR)         sw |= SW_BIT_ZR;
    if (m & CLAYSONG_BTN_PLUS)       sw |= SW_BIT_PLUS;
    if (m & CLAYSONG_BTN_MINUS)      sw |= SW_BIT_MINUS;
    if (m & CLAYSONG_BTN_L3)         sw |= SW_BIT_LS;
    if (m & CLAYSONG_BTN_R3)         sw |= SW_BIT_RS;
    if (m & CLAYSONG_BTN_DPAD_UP)    sw |= SW_BIT_UP;
    if (m & CLAYSONG_BTN_DPAD_DOWN)  sw |= SW_BIT_DOWN;
    if (m & CLAYSONG_BTN_DPAD_LEFT)  sw |= SW_BIT_LEFT;
    if (m & CLAYSONG_BTN_DPAD_RIGHT) sw |= SW_BIT_RIGHT;
    /* 5-note flute overlay C-buttons map to the Switch note buttons (L/Y/X/R + A). */
    if (m & CLAYSONG_BTN_C_UP)       sw |= SW_BIT_L;
    if (m & CLAYSONG_BTN_C_DOWN)     sw |= SW_BIT_Y;
    if (m & CLAYSONG_BTN_C_LEFT)     sw |= SW_BIT_X;
    if (m & CLAYSONG_BTN_C_RIGHT)    sw |= SW_BIT_R;
    if (lt > 0.25f)                  sw |= SW_BIT_ZL;
    if (rt > 0.25f)                  sw |= SW_BIT_ZR;

    /* Android/touch sticks have +Y down; Switch nn::hid has +Y up -> negate ly and ry. */
    const int32_t slx = clamp_stick_axis(lx);
    const int32_t sly = clamp_stick_axis(-ly);
    const int32_t srx = clamp_stick_axis(rx);
    const int32_t sry = clamp_stick_axis(-ry);
    hos_android_submit_virtual_pad(sw, slx, sly, srx, sry);
}

/* REQ-08: Gyro aiming sample (rad/s + m/s^2, monotonic ns timestamp) */
__attribute__((visibility("default")))
JNIEXPORT void JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeSubmitGyroSample(
    JNIEnv *env, jobject thiz,
    jfloat gx, jfloat gy, jfloat gz,
    jfloat ax, jfloat ay, jfloat az,
    jlong timestampNs) {
    (void)env; (void)thiz;
    hos_android_submit_gyro(gx, gy, gz, ax, ay, az, (int64_t)timestampNs);
}

/* REQ-07: Rumble callback registration */
__attribute__((visibility("default")))
JNIEXPORT void JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeRegisterRumbleCallback(
    JNIEnv *env, jobject thiz, jobject listener) {
    (void)thiz;
    if (!env) return;
    pthread_mutex_lock(&g_cb_mu);
    if (!g_jvm) (*env)->GetJavaVM(env, &g_jvm);
    if (g_rumble_listener) {
        (*env)->DeleteGlobalRef(env, g_rumble_listener);
        g_rumble_listener = NULL;
        g_rumble_mid = NULL;
    }
    if (listener) {
        jclass cls = (*env)->GetObjectClass(env, listener);
        jmethodID mid = cls ? (*env)->GetMethodID(env, cls, "onRumble", "(IFFI)V") : NULL;
        if (cls) (*env)->DeleteLocalRef(env, cls);
        if ((*env)->ExceptionCheck(env)) {
            (*env)->ExceptionClear(env);
            mid = NULL;
        }
        if (mid) {
            g_rumble_listener = (*env)->NewGlobalRef(env, listener);
            g_rumble_mid = mid;
        }
    }
    g_last_rumble_nonzero = 0;
    g_last_rumble_ms = 0;
    const int has_cb = (g_rumble_listener != NULL && g_rumble_mid != NULL);
    pthread_mutex_unlock(&g_cb_mu);
    hos_android_set_rumble_cb(has_cb ? android_rumble_dispatch : NULL);
}

/* REQ-08: DualSense/DualShock LED callback registration (safe storage) */
__attribute__((visibility("default")))
JNIEXPORT void JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeRegisterLedCallback(
    JNIEnv *env, jobject thiz, jobject listener) {
    (void)thiz;
    if (!env) return;
    pthread_mutex_lock(&g_cb_mu);
    if (!g_jvm) (*env)->GetJavaVM(env, &g_jvm);
    if (g_led_listener) {
        (*env)->DeleteGlobalRef(env, g_led_listener);
        g_led_listener = NULL;
    }
    if (listener) {
        g_led_listener = (*env)->NewGlobalRef(env, listener);
    }
    pthread_mutex_unlock(&g_cb_mu);
}

/* REQ-04: Frame-rate vote */
__attribute__((visibility("default")))
JNIEXPORT void JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeSetFrameRateVote(
    JNIEnv *env, jobject thiz, jboolean enabled, jint targetFps) {
    (void)env; (void)thiz;
    __atomic_store_n(&g_fps_vote_enabled, enabled ? 1 : 0, __ATOMIC_RELEASE);
    __atomic_store_n(&g_fps_vote_target, (int)targetFps, __ATOMIC_RELEASE);
    CLOG("JNI: setFrameRateVote(enabled=%d, targetFps=%d)", enabled ? 1 : 0, (int)targetFps);
}

/* REQ-05: Perf HUD level (0=Off, 1=Compact, 2=Full) */
__attribute__((visibility("default")))
JNIEXPORT void JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeSetPerfHudLevel(
    JNIEnv *env, jobject thiz, jint level) {
    (void)env; (void)thiz;
    int clamped = (int)level;
    if (clamped < 0) clamped = 0;
    if (clamped > 2) clamped = 2;
    __atomic_store_n(&g_perf_hud_level, clamped, __ATOMIC_RELEASE);
    char buf[4];
    snprintf(buf, sizeof buf, "%d", clamped);
    setenv("RX_VK_PERF_HUD", buf, 1);
    CLOG("JNI: setPerfHudLevel(%d)", clamped);
}

/* REQ-10: Clean emulation pause/resume when in-game panel opens */
__attribute__((visibility("default")))
JNIEXPORT void JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeSetEmulationPaused(
    JNIEnv *env, jobject thiz, jboolean paused) {
    (void)env; (void)thiz;
    const int p = paused ? 1 : 0;
    __atomic_store_n(&g_emulation_paused, p, __ATOMIC_RELEASE);
    hos_android_audio_set_paused(p);
    CLOG("JNI: setEmulationPaused(%d)", p);
}

/* REQ-11: Foldable Cover <-> Inner live screen preset */
__attribute__((visibility("default")))
JNIEXPORT void JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeApplyScreenPreset(
    JNIEnv *env, jobject thiz, jint scalePct, jint nativeHud, jint aspectMode) {
    (void)env; (void)thiz;
    CLOG("JNI: applyScreenPreset(scalePct=%d, nativeHud=%d, aspectMode=%d)",
         (int)scalePct, (int)nativeHud, (int)aspectMode);
}

/* REQ-12: Transactional save flush before suspend */
__attribute__((visibility("default")))
JNIEXPORT void JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeRequestSaveFlushAndSuspend(
    JNIEnv *env, jobject thiz) {
    (void)env; (void)thiz;
    hos_android_audio_set_paused(1);
    CLOG("JNI: requestSaveFlushAndSuspend()");
}

/* REQ-02: Pipeline precompile pause/resume */
__attribute__((visibility("default")))
int hos_android_is_precompile_paused(void) {
    return __atomic_load_n(&g_precompile_paused, __ATOMIC_ACQUIRE);
}

__attribute__((visibility("default")))
JNIEXPORT void JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeSetPrecompilePaused(
    JNIEnv *env, jobject thiz, jboolean paused) {
    (void)env; (void)thiz;
    __atomic_store_n(&g_precompile_paused, paused ? 1 : 0, __ATOMIC_RELEASE);
    CLOG("JNI: setPrecompilePaused(%d)", paused ? 1 : 0);
}

/* Wave 45+: Live upscaler hot-switch (1=SGSR, 2=SGSR2, 0=Bilinear) */
__attribute__((visibility("default")))
JNIEXPORT void JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeSetUpscalerMode(
    JNIEnv *env, jobject thiz, jint mode) {
    (void)env; (void)thiz;
    int m = (int)mode;
    if (m < 0 || m > 2) m = 1;
    typedef void (*set_sgsr_fn)(int);
    set_sgsr_fn fn = (set_sgsr_fn)dlsym(RTLD_DEFAULT, "mkwvk_set_sgsr_mode");
    if (!fn) {
        void *h = dlopen("libclaysong_vk.so", RTLD_NOLOAD | RTLD_NOW);
        if (h) {
            fn = (set_sgsr_fn)dlsym(h, "mkwvk_set_sgsr_mode");
            dlclose(h);
        }
    }
    if (fn) {
        fn(m);
        CLOG("JNI: setUpscalerMode(%d) -> applied", m);
    } else {
        CLOG("JNI: setUpscalerMode(%d) -> mkwvk_set_sgsr_mode not loaded yet", m);
    }
}

/* Wave 45+: Live HDR hot-switch (0=Auto, 1=On, 2=Off) */
__attribute__((visibility("default")))
JNIEXPORT void JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeSetHdrMode(
    JNIEnv *env, jobject thiz, jint mode) {
    (void)env; (void)thiz;
    int m = (int)mode;
    if (m < 0 || m > 2) m = 0;
    __atomic_store_n(&g_hdr_mode, m, __ATOMIC_RELEASE);
    CLOG("JNI: setHdrMode(%d)", m);
}

/* Simple, safe JSON helpers for REQ-14 headless shader precompile request */
static const char *json_skip_ws(const char *p) {
    while (p && (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n')) p++;
    return p;
}

static const char *json_parse_string(const char *p, char *out, size_t out_cap) {
    if (!p || *p != '"') return NULL;
    p++;
    size_t n = 0;
    while (*p && *p != '"') {
        char c = *p++;
        if (c == '\\') {
            if (!*p) return NULL;
            char esc = *p++;
            switch (esc) {
                case '"':  c = '"';  break;
                case '\\': c = '\\'; break;
                case '/':  c = '/';  break;
                case 'n':  c = '\n'; break;
                case 'r':  c = '\r'; break;
                case 't':  c = '\t'; break;
                default:   c = esc;  break;
            }
        }
        if (out && out_cap > 1 && n + 1 < out_cap) {
            out[n++] = c;
        }
    }
    if (*p != '"') return NULL;
    if (out && out_cap > 0) out[n] = '\0';
    return p + 1;
}

static const char *json_skip_value(const char *p) {
    p = json_skip_ws(p);
    if (!p || !*p) return NULL;
    if (*p == '"') return json_parse_string(p, NULL, 0);
    if (*p == '{' || *p == '[') {
        char open = *p, close = (open == '{') ? '}' : ']';
        int depth = 0;
        while (*p) {
            if (*p == '"') {
                p = json_parse_string(p, NULL, 0);
                if (!p) return NULL;
                continue;
            }
            if (*p == open) depth++;
            else if (*p == close) {
                depth--;
                if (depth == 0) return p + 1;
            }
            p++;
        }
        return NULL;
    }
    while (*p && *p != ',' && *p != '}' && *p != ']' &&
           *p != ' ' && *p != '\t' && *p != '\r' && *p != '\n') {
        p++;
    }
    return p;
}

static const char *json_parse_scalar(const char *p, char *out, size_t out_cap) {
    p = json_skip_ws(p);
    if (!p || !*p) return NULL;
    if (*p == '"') return json_parse_string(p, out, out_cap);
    size_t n = 0;
    while (*p && *p != ',' && *p != '}' && *p != ']' &&
           *p != ' ' && *p != '\t' && *p != '\r' && *p != '\n') {
        if (out && out_cap > 1 && n + 1 < out_cap) out[n++] = *p;
        p++;
    }
    if (out && out_cap > 0) out[n] = '\0';
    return p;
}

static uint64_t wall_epoch_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)(ts.tv_nsec / 1000000L);
}

static void json_escape_copy(const char *src, char *dst, size_t cap) {
    if (!dst || cap == 0) return;
    size_t j = 0;
    if (src) {
        for (const unsigned char *p = (const unsigned char *)src; *p && j + 2 < cap; ++p) {
            if (*p == '"' || *p == '\\') {
                if (j + 2 >= cap) break;
                dst[j++] = '\\';
                dst[j++] = (char)*p;
            } else if (*p >= 0x20) {
                dst[j++] = (char)*p;
            }
        }
    }
    dst[j] = '\0';
}

static void write_precompile_status_fallback(const char *status_path, int rc, const char *err_msg) {
    if (!status_path || !status_path[0]) return;
    char key_hex[17] = {0};
    char drv_id[256] = {0};
    char esc_drv[512] = {0};
    char esc_err[512] = {0};
    rx_query_cache_key_info(key_hex, drv_id, sizeof drv_id, NULL, 0);
    json_escape_copy(drv_id, esc_drv, sizeof esc_drv);
    json_escape_copy(err_msg ? err_msg : "", esc_err, sizeof esc_err);
    const char *phase = (rc == 0) ? "done" : (rc == 2) ? "cancelled" : "error";
    char tmp_path[600];
    snprintf(tmp_path, sizeof tmp_path, "%s.tmp", status_path);
    FILE *sf = fopen(tmp_path, "wb");
    if (!sf) return;
    fprintf(sf,
            "{\n"
            "  \"schema\": 1,\n"
            "  \"phase\": \"%s\",\n"
            "  \"done\": 0,\n"
            "  \"total\": 0,\n"
            "  \"cache_key\": \"%s\",\n"
            "  \"driver_build_id\": \"%s\",\n"
            "  \"programs_count\": 0,\n"
            "  \"pipeline_states_count\": 0,\n"
            "  \"gfx_built\": 0,\n"
            "  \"cs_built\": 0,\n"
            "  \"failed_count\": 0,\n"
            "  \"rc\": %d,\n"
            "  \"error\": \"%s\",\n"
            "  \"updated_ms\": %llu\n"
            "}\n",
            phase, key_hex, esc_drv, rc, esc_err, (unsigned long long)wall_epoch_ms());
    fflush(sf);
    fsync(fileno(sf));
    fclose(sf);
    rename(tmp_path, status_path);
}

/* E2: Query canonical cache_key + driver_build_id + engine_build_id using the EXACT same env loader as play. */
__attribute__((visibility("default")))
JNIEXPORT jstring JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeQueryCacheKey(
    JNIEnv *env, jobject thiz, jstring envPath) {
    (void)thiz;
    if (!env) return NULL;
    char env_path_buf[512] = {0};
    if (envPath) {
        const char *ep = (*env)->GetStringUTFChars(env, envPath, NULL);
        if (ep) {
            snprintf(env_path_buf, sizeof env_path_buf, "%s", ep);
            (*env)->ReleaseStringUTFChars(env, envPath, ep);
        }
    }
    char data_dir_buf[512] = {0};
    if (env_path_buf[0]) {
        snprintf(data_dir_buf, sizeof data_dir_buf, "%s", env_path_buf);
        char *slash = strrchr(data_dir_buf, '/');
        if (slash) *slash = '\0';
    } else if (g_data_dir[0]) {
        snprintf(data_dir_buf, sizeof data_dir_buf, "%s", g_data_dir);
    }
    if (!g_data_dir[0] && data_dir_buf[0]) {
        snprintf(g_data_dir, sizeof g_data_dir, "%s", data_dir_buf);
    }
    load_env_file_for_run(env_path_buf[0] ? env_path_buf : NULL, data_dir_buf[0] ? data_dir_buf : NULL);
    if (!g_turnip_inited) {
        init_turnip();
    }
    char key_hex[17] = {0};
    char drv_id[256] = {0};
    char eng_id[128] = {0};
    char esc_drv[512] = {0};
    char esc_eng[256] = {0};
    rx_query_cache_key_info(key_hex, drv_id, sizeof drv_id, eng_id, sizeof eng_id);
    json_escape_copy(drv_id, esc_drv, sizeof esc_drv);
    json_escape_copy(eng_id, esc_eng, sizeof esc_eng);
    char out_json[1024];
    snprintf(out_json, sizeof out_json,
             "{\"schema\":1,\"cache_key\":\"%s\",\"driver_build_id\":\"%s\",\"engine_build_id\":\"%s\"}",
             key_hex, esc_drv, esc_eng);
    CLOG("JNI: nativeQueryCacheKey(%s) -> %s", env_path_buf[0] ? env_path_buf : "(null)", out_json);
    return (*env)->NewStringUTF(env, out_json);
}

typedef struct PrepareRequest {
    char chdir_dir[512];
    char user_dir[512];
    char cache_dir[512];
    char mesa_cache_dir[512];
    char env_path[512];
    char driver[256];
    char workers[32];
    char mode[32];
    char status_path[512];
    char pause_flag_path[512];
    char cancel_flag_path[512];
    char tour_progress_path[512];
    char pan_secs[16];
    char mem_guard_mb[16];
    char recycle_zones[16];
    char *json_buf;
    const char *env_obj_start;
} PrepareRequest;

static int load_prepare_request(const char *path, PrepareRequest *req) {
    memset(req, 0, sizeof *req);
    FILE *f = fopen(path, "rb");
    if (!f) {
        CERR("JNI: prepare request: cannot open %s: %s", path, strerror(errno));
        return -2;
    }
    if (fseek(f, 0, SEEK_END) != 0) {
        fclose(f);
        return -2;
    }
    long fsz = ftell(f);
    if (fsz <= 0 || fsz > 1024 * 1024) {
        CERR("JNI: prepare request: invalid file size %ld for %s", fsz, path);
        fclose(f);
        return -2;
    }
    rewind(f);
    req->json_buf = (char *)malloc((size_t)fsz + 1);
    if (!req->json_buf) {
        fclose(f);
        return -3;
    }
    size_t nread = fread(req->json_buf, 1, (size_t)fsz, f);
    fclose(f);
    req->json_buf[nread] = '\0';
    CLOG("JNI: prepare request: loaded %zu bytes from %s", nread, path);

    const char *p = json_skip_ws(req->json_buf);
    if (!p || *p != '{') {
        CERR("JNI: prepare request: malformed JSON root");
        free(req->json_buf);
        req->json_buf = NULL;
        return -4;
    }
    p++;
    while (p && *p) {
        p = json_skip_ws(p);
        if (!p || *p == '}') break;
        if (*p == ',') { p++; continue; }
        char key[128] = {0};
        p = json_parse_string(p, key, sizeof key);
        if (!p) break;
        p = json_skip_ws(p);
        if (!p || *p != ':') break;
        p = json_skip_ws(p + 1);
        if (!p) break;

        if (strcmp(key, "chdir_dir") == 0) {
            p = json_parse_scalar(p, req->chdir_dir, sizeof req->chdir_dir);
        } else if (strcmp(key, "user_dir") == 0) {
            p = json_parse_scalar(p, req->user_dir, sizeof req->user_dir);
        } else if (strcmp(key, "cache_dir") == 0) {
            p = json_parse_scalar(p, req->cache_dir, sizeof req->cache_dir);
        } else if (strcmp(key, "mesa_cache_dir") == 0) {
            p = json_parse_scalar(p, req->mesa_cache_dir, sizeof req->mesa_cache_dir);
        } else if (strcmp(key, "env_path") == 0) {
            p = json_parse_scalar(p, req->env_path, sizeof req->env_path);
        } else if (strcmp(key, "driver") == 0) {
            p = json_parse_scalar(p, req->driver, sizeof req->driver);
        } else if (strcmp(key, "workers") == 0) {
            p = json_parse_scalar(p, req->workers, sizeof req->workers);
        } else if (strcmp(key, "mode") == 0) {
            p = json_parse_scalar(p, req->mode, sizeof req->mode);
        } else if (strcmp(key, "status_path") == 0) {
            p = json_parse_scalar(p, req->status_path, sizeof req->status_path);
        } else if (strcmp(key, "pause_flag_path") == 0) {
            p = json_parse_scalar(p, req->pause_flag_path, sizeof req->pause_flag_path);
        } else if (strcmp(key, "cancel_flag_path") == 0) {
            p = json_parse_scalar(p, req->cancel_flag_path, sizeof req->cancel_flag_path);
        } else if (strcmp(key, "tour_progress_path") == 0) {
            p = json_parse_scalar(p, req->tour_progress_path, sizeof req->tour_progress_path);
        } else if (strcmp(key, "pan_secs") == 0) {
            p = json_parse_scalar(p, req->pan_secs, sizeof req->pan_secs);
        } else if (strcmp(key, "mem_guard_mb") == 0) {
            p = json_parse_scalar(p, req->mem_guard_mb, sizeof req->mem_guard_mb);
        } else if (strcmp(key, "recycle_zones") == 0) {
            p = json_parse_scalar(p, req->recycle_zones, sizeof req->recycle_zones);
        } else if (strcmp(key, "env") == 0 && *p == '{') {
            req->env_obj_start = p;
            p = json_skip_value(p);
        } else {
            p = json_skip_value(p);
        }
    }
    return 0;
}

static void apply_prepare_request_env(const PrepareRequest *req) {
    /* Unified env loading (lowest -> highest precedence):
     *   1. Shared base run defaults + env_path (fallback: <chdir_dir>/env.txt) - IDENTICAL to play!
     *   2. Request JSON top-level fields
     *   3. Request JSON "env" object overrides */
    char effective_env_path[600];
    if (req->env_path[0]) {
        snprintf(effective_env_path, sizeof effective_env_path, "%s", req->env_path);
    } else {
        snprintf(effective_env_path, sizeof effective_env_path, "%s/env.txt", req->chdir_dir);
    }
    load_env_file_for_run(effective_env_path, req->chdir_dir);

    if (req->mesa_cache_dir[0]) {
        mkdir(req->mesa_cache_dir, 0755);
        setenv("MESA_SHADER_CACHE_DIR", req->mesa_cache_dir, 1);
    }
    if (req->cache_dir[0]) {
        mkdir(req->cache_dir, 0755);
        setenv("XDG_CACHE_HOME", req->cache_dir, 1);
        setenv("CLAYSONG_SHADER_CACHE", req->cache_dir, 1);
    }
    if (req->driver[0]) setenv("CLAYSONG_DRIVER", req->driver, 1);
    if (req->workers[0]) setenv("RX_VK_PREPARE_WORKERS", req->workers, 1);
    if (req->status_path[0]) setenv("CLAYSONG_PRECOMPILE_STATUS_PATH", req->status_path, 1);
    if (req->pause_flag_path[0]) setenv("CLAYSONG_PRECOMPILE_PAUSE_FILE", req->pause_flag_path, 1);
    if (req->cancel_flag_path[0]) setenv("CLAYSONG_PRECOMPILE_CANCEL_FILE", req->cancel_flag_path, 1);
    if (req->tour_progress_path[0]) setenv("CLAYSONG_TOUR_PROGRESS_PATH", req->tour_progress_path, 1);
    if (req->pan_secs[0]) setenv("CLAYSONG_TOUR_PAN_SECS", req->pan_secs, 1);
    if (req->mem_guard_mb[0]) setenv("CLAYSONG_TOUR_MEM_GUARD_MB", req->mem_guard_mb, 1);
    if (req->recycle_zones[0]) setenv("CLAYSONG_TOUR_RECYCLE_ZONES", req->recycle_zones, 1);

    if (req->env_obj_start && *req->env_obj_start == '{') {
        const char *ep = req->env_obj_start + 1;
        while (ep && *ep) {
            ep = json_skip_ws(ep);
            if (!ep || *ep == '}') break;
            if (*ep == ',') { ep++; continue; }
            char ekey[256] = {0};
            char eval[1024] = {0};
            ep = json_parse_string(ep, ekey, sizeof ekey);
            if (!ep) break;
            ep = json_skip_ws(ep);
            if (!ep || *ep != ':') break;
            ep = json_skip_ws(ep + 1);
            if (!ep) break;
            ep = json_parse_scalar(ep, eval, sizeof eval);
            if (ekey[0]) {
                setenv(ekey, eval, 1);
                CLOG("JNI: prepare env %s=%s", ekey, eval);
            }
        }
    }
}

static jint run_recording_tour_impl(PrepareRequest *req, ANativeWindow *win) {
    apply_prepare_request_env(req);
    free(req->json_buf);
    req->json_buf = NULL;

    /* Recording tour flags: run full game engine offscreen, record HKSTATE2 states, no blocking precompile */
    setenv("CLAYSONG_RECORD_TOUR", "1", 1);
    setenv("RX_VK_NO_STATE_LIST", "0", 1);
    setenv("HOS_INVINCIBLE", "1", 1);
    setenv("CLAYSONG_PREPARE_ONLY", "0", 1);
    setenv("LONGSHOT_PREPARE_ONLY", "0", 1);
    setenv("RX_VK_PRECOMPILE", "0", 1);
    setenv("RX_VK_PASS_TIMING", "0", 1);

    const char *effective_status_path = getenv("CLAYSONG_PRECOMPILE_STATUS_PATH");
    if (!g_data_dir[0]) {
        snprintf(g_data_dir, sizeof g_data_dir, "%s", req->chdir_dir);
    }
    if (chdir(req->chdir_dir) != 0) {
        CERR("JNI: nativeRunRecordingTour: chdir(%s) failed: %s", req->chdir_dir, strerror(errno));
        if (effective_status_path && effective_status_path[0]) {
            write_precompile_status_fallback(effective_status_path, -6, "chdir failed");
        }
        if (win) ANativeWindow_release(win);
        return -6;
    }

    char log_path[512];
    snprintf(log_path, sizeof log_path, "%s/claysong.log", req->chdir_dir);
    { FILE *t = fopen(log_path, "w"); if (t) fclose(t); else CLOG("log %s not opened: %s", log_path, strerror(errno)); }   /* truncate once, then both in append: a "w" stdout kept its own offset and overwrote stderr's lines from the top */
    if (!freopen(log_path, "a", stdout)) CLOG("stdout to %s: %s", log_path, strerror(errno));
    freopen(log_path, "a", stderr);
    setvbuf(stdout, NULL, _IOLBF, 0);
    setvbuf(stderr, NULL, _IONBF, 0);

    if (win) {
        int w = ANativeWindow_getWidth(win);
        int h = ANativeWindow_getHeight(win);
        if (w <= 0 || h <= 0) { w = 1280; h = 720; }
        CLOG("JNI: nativeRunRecordingTour: using offscreen ANativeWindow %p (%dx%d)", (void *)win, w, h);
        hos_android_set_window(win, w, h);
    } else {
        CLOG("JNI: nativeRunRecordingTour: no surface supplied; using native vk_main offscreen mode");
        setenv("HOS_HEADLESS", "1", 1);
        hos_android_set_window(NULL, 1280, 720);
    }

    if (!g_turnip_inited) {
        init_turnip();
    }
    if (req->mesa_cache_dir[0]) {
        setenv("MESA_SHADER_CACHE_DIR", req->mesa_cache_dir, 1);
    }

    mkdir(req->user_dir, 0755);
    char image_path[600];
    snprintf(image_path, sizeof image_path, "%s/image.bin", req->chdir_dir);
    char *argv[] = { "claysong", image_path, "--user", req->user_dir, NULL };
    CLOG("JNI: nativeRunRecordingTour: chdir=%s image=%s user=%s status=%s progress=%s",
         req->chdir_dir, image_path, req->user_dir,
         (effective_status_path && effective_status_path[0]) ? effective_status_path : "(default)",
         getenv("CLAYSONG_TOUR_PROGRESS_PATH") ? getenv("CLAYSONG_TOUR_PROGRESS_PATH") : "(default)");
    int rc = claysong_main(4, argv);
    if (win) ANativeWindow_release(win);
    fflush(stdout);
    fflush(stderr);
    _exit(rc);
}

/* Section 12: Automated on-device 21-zone recording tour (runs in :prepare with optional offscreen Surface) */
__attribute__((visibility("default")))
JNIEXPORT jint JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeRunRecordingTour(
    JNIEnv *env, jobject thiz, jstring requestJsonPath, jobject offscreenSurface) {
    (void)thiz;
    if (!env || !requestJsonPath) {
        CERR("JNI: nativeRunRecordingTour: null requestJsonPath");
        return -1;
    }
    const char *path = (*env)->GetStringUTFChars(env, requestJsonPath, NULL);
    if (!path) {
        CERR("JNI: nativeRunRecordingTour: GetStringUTFChars failed");
        return -1;
    }
    PrepareRequest req;
    int load_rc = load_prepare_request(path, &req);
    (*env)->ReleaseStringUTFChars(env, requestJsonPath, path);
    if (load_rc != 0) return load_rc;

    if (!req.chdir_dir[0] || !req.user_dir[0]) {
        CERR("JNI: nativeRunRecordingTour: missing chdir_dir='%s' or user_dir='%s'",
             req.chdir_dir, req.user_dir);
        free(req.json_buf);
        if (req.status_path[0]) write_precompile_status_fallback(req.status_path, -5, "missing chdir_dir or user_dir");
        return -5;
    }

    ANativeWindow *win = NULL;
    if (offscreenSurface) {
        win = ANativeWindow_fromSurface(env, offscreenSurface);
        if (!win) {
            CERR("JNI: nativeRunRecordingTour: ANativeWindow_fromSurface returned NULL; falling back to offscreen");
        }
    }
    return run_recording_tour_impl(&req, win);
}

/* REQ-14: Headless shader precompile runner */
__attribute__((visibility("default")))
JNIEXPORT jint JNICALL
Java_io_github_claysong_android_EngineApiBridge_nativeRunHeadlessShaderPrecompile(
    JNIEnv *env, jobject thiz, jstring requestJsonPath) {
    (void)thiz;
    if (!env || !requestJsonPath) {
        CERR("JNI: nativeRunHeadlessShaderPrecompile: null requestJsonPath");
        return -1;
    }

    const char *path = (*env)->GetStringUTFChars(env, requestJsonPath, NULL);
    if (!path) {
        CERR("JNI: nativeRunHeadlessShaderPrecompile: GetStringUTFChars failed");
        return -1;
    }
    PrepareRequest req;
    int load_rc = load_prepare_request(path, &req);
    (*env)->ReleaseStringUTFChars(env, requestJsonPath, path);
    if (load_rc != 0) return load_rc;

    if (!req.chdir_dir[0] || !req.user_dir[0]) {
        CERR("JNI: nativeRunHeadlessShaderPrecompile: missing chdir_dir='%s' or user_dir='%s'",
             req.chdir_dir, req.user_dir);
        free(req.json_buf);
        if (req.status_path[0]) write_precompile_status_fallback(req.status_path, -5, "missing chdir_dir or user_dir");
        return -5;
    }

    /* Mode dispatch: mode="record_tour" runs the offscreen 21-zone recording tour */
    if (strcmp(req.mode, "record_tour") == 0) {
        return run_recording_tour_impl(&req, NULL);
    }

    apply_prepare_request_env(&req);
    free(req.json_buf);
    req.json_buf = NULL;

    /* Always enforce prepare-only flags */
    setenv("RX_VK_PRECOMPILE", "1", 1);
    setenv("RX_VK_NO_STATE_LIST", "0", 1);
    setenv("CLAYSONG_PREPARE_ONLY", "1", 1);
    setenv("LONGSHOT_PREPARE_ONLY", "1", 1);

    /* Every mode translates the whole seed (prepare_run), then the state list when one is there. States-only (the recorded
     * states alone, no seed) is an explicit opt-in: CLAYSONG_PREPARE_STATES_ONLY=1. It used to follow mode "most"/"precompile",
     * from the time the full translation crashed (fixed in 123a79c): with no list shipped, the app's prepare then translated
     * nothing (0 programs, "done") and play translated every shader. */
    const char *so = getenv("CLAYSONG_PREPARE_STATES_ONLY");
    const int states_only = so && so[0] == '1';
    fprintf(stderr, "claysong: prepare mode '%s': %s\n", req.mode[0] ? req.mode : "(none)",
            states_only ? "states only (CLAYSONG_PREPARE_STATES_ONLY=1)" : "whole seed + state list");
    if (states_only) {
        setenv("RX_VK_PRECOMPILE_STATES_ONLY", "1", 1);
    } else {
        unsetenv("RX_VK_PRECOMPILE_STATES_ONLY");
    }

    const char *effective_status_path = getenv("CLAYSONG_PRECOMPILE_STATUS_PATH");
    if (effective_status_path && effective_status_path[0]) {
        unlink(effective_status_path);
    }

    if (!g_data_dir[0]) {
        snprintf(g_data_dir, sizeof g_data_dir, "%s", req.chdir_dir);
    }

    if (chdir(req.chdir_dir) != 0) {
        CERR("JNI: nativeRunHeadlessShaderPrecompile: chdir(%s) failed: %s", req.chdir_dir, strerror(errno));
        if (effective_status_path && effective_status_path[0]) {
            write_precompile_status_fallback(effective_status_path, -6, "chdir failed");
        }
        return -6;
    }

    /* Redirect stdout/stderr to <chdir_dir>/claysong.log with line/unbuffered I/O so
     * PrepareJobService can observe live @@STEP, @@PROGRESS, @@PAUSED, @@RESUMED, @@DONE, and @@ERROR lines. */
    char log_path[512];
    snprintf(log_path, sizeof log_path, "%s/claysong.log", req.chdir_dir);
    { FILE *t = fopen(log_path, "w"); if (t) fclose(t); else CLOG("log %s not opened: %s", log_path, strerror(errno)); }   /* truncate once, then both in append: a "w" stdout kept its own offset and overwrote stderr's lines from the top */
    if (!freopen(log_path, "a", stdout)) CLOG("stdout to %s: %s", log_path, strerror(errno));
    freopen(log_path, "a", stderr);
    setvbuf(stdout, NULL, _IOLBF, 0);
    setvbuf(stderr, NULL, _IONBF, 0);

    if (!g_turnip_inited) {
        init_turnip();
    }
    /* Re-apply explicit mesa_cache_dir in case init_turnip() overrode it from g_internal_dir */
    if (req.mesa_cache_dir[0]) {
        setenv("MESA_SHADER_CACHE_DIR", req.mesa_cache_dir, 1);
    }

    mkdir(req.user_dir, 0755);
    const char *compile_mode = "most";   /* (the seed is translated in every mode; "all" adds the predicted pipelines, the path that ran out of memory) */
    char *argv[] = {
        "claysong",
        "--prepare-shaders",
        "--compile-shaders",
        (char *)compile_mode,
        "--user",
        req.user_dir,
        NULL
    };
    CLOG("JNI: nativeRunHeadlessShaderPrecompile: chdir=%s user=%s mode=%s (compile=%s states_only=%d) driver=%s workers=%s status=%s",
         req.chdir_dir, req.user_dir, req.mode[0] ? req.mode : "(default)", compile_mode, states_only,
         req.driver[0] ? req.driver : "(default)", req.workers[0] ? req.workers : "(default)",
         (effective_status_path && effective_status_path[0]) ? effective_status_path : "(none)");
    int rc = claysong_main(6, argv);
    fflush(stdout);
    fflush(stderr);
    if (effective_status_path && effective_status_path[0] && access(effective_status_path, F_OK) != 0) {
        write_precompile_status_fallback(effective_status_path, rc, rc == 0 ? "" : (rc == 2 ? "" : "prepare failed"));
    }
    CLOG("JNI: nativeRunHeadlessShaderPrecompile: claysong_main exited with %d (calling _exit)", rc);
    fflush(stdout);
    fflush(stderr);
    _exit(rc);
}
