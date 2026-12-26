// The worker threads (vk_jobs.h). As many as a third of the hardware threads (2 to 4): the game itself runs six
// virtual cores, and the replay thread is one of the busiest.
#include <algorithm>
#include <atomic>
#include <exception>
#include <condition_variable>
#include <deque>
#include <mutex>
#include <thread>
#include <vector>
#ifdef __ANDROID__
#include <sched.h>
#include <sys/resource.h>
#include <unistd.h>
#endif

#include "vk_jobs.h"
#ifdef TRACY_ENABLE
#include "../../host/hos_tracy.h"   // (CLAYSONG_TRACY: the profiler's zones; nothing in any other build)
#endif
#include "claysong_env.h"
#include "vk_internal.h"
#include "vk_draw.h"   // (ub_thread_off)

namespace mkwvk {
namespace {

std::mutex mu;
std::condition_variable work_cv, done_cv;
struct Entry {
    std::function<void()> fn;
    const std::atomic<bool>* flag;   // (what the job sets when done, for jobs_wait to find it while queued)
};
std::deque<Entry> queue;
std::atomic<int> pending{0};
bool started = false;

// (a job that throws: an exception escaping a worker ends the game at once (KERNELBASE's RaiseException with no handler).
// Resource jobs publish failure before the exception is logged, so their waiters finish.)
void run_guarded(std::function<void()>& fn) {
    try {
        fn();
    } catch (const std::exception& e) {
        static std::atomic<int> logged;
        if (logged++ < 20) logf("vk: a background job failed: %s", e.what());
    } catch (...) {
        static std::atomic<int> logged;
        if (logged++ < 20) logf("vk: a background job failed (not a std::exception)");
    }
}

// Wrap before queueing: shared workers, the serial worker and jobs_wait's stolen jobs all run the same recovery.
// The resource owns its failure representation (failed program, null pipeline, completed compute state).
std::function<void()> with_failure(std::function<void()> fn, std::function<void()> on_failure) {
    if (!on_failure) return fn;
    return [fn = std::move(fn), on_failure = std::move(on_failure)] {
        try {
            fn();
        } catch (...) {
            on_failure();
            throw;   // run_guarded still logs the original exception
        }
    };
}

void worker() {
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    SetThreadDescription(GetCurrentThread(), L"mkw_vk worker");
#ifdef TRACY_ENABLE
    HT_THREAD_NAME("mkw_vk worker");
#endif
    ub_thread_off();
    bool idle_trimmed = false;
    for (;;) {
        std::function<void()> fn;
        {
            std::unique_lock lk(mu);
            if (mem_shader_reclaim_on() && !idle_trimmed) {
                if (!work_cv.wait_for(lk, std::chrono::seconds(2), [] { return !queue.empty(); })) {
                    lk.unlock();
                    shader_release_thread_spare_pools();
                    idle_trimmed = true;
                    continue;
                }
            } else {
                work_cv.wait(lk, [] { return !queue.empty(); });
            }
            idle_trimmed = false;
            fn = std::move(queue.front().fn);
            queue.pop_front();
        }
#ifdef TRACY_ENABLE
        HT_SCOPE("worker job");   // (shader translation, a pipeline's build)
#endif
        run_guarded(fn);
        pending--;
        jobs_notify();
    }
}

#ifdef __ANDROID__
long jobs_android_mem_avail_mb() {
    if (w85_async_pipe_shield_on()) {
        const int64_t cached = memory_cached_avail_mb();
        if (cached >= 0) return (long)cached;
    }
    FILE* f = fopen("/proc/meminfo", "r");
    if (!f) return -1;
    char line[128];
    long avail_mb = -1;
    while (fgets(line, sizeof line, f)) {
        long kb = 0;
        if (sscanf(line, "MemAvailable: %ld kB", &kb) == 1) {
            avail_mb = kb / 1024;
            break;
        }
    }
    fclose(f);
    return avail_mb;
}

void hurried_worker() {
    setpriority(PRIO_PROCESS, 0, 10);
    {
        const long ncpu = sysconf(_SC_NPROCESSORS_CONF);
        if (ncpu >= 8) {
            cpu_set_t set;
            CPU_ZERO(&set);
            for (long c = 0; c < ncpu - 1 && c < CPU_SETSIZE; c++) CPU_SET((int)c, &set);
            sched_setaffinity(0, sizeof(set), &set);
        }
    }
    SetThreadDescription(GetCurrentThread(), L"mkw_vk hurry");
#ifdef TRACY_ENABLE
    HT_THREAD_NAME("mkw_vk hurry");
#endif
    ub_thread_off();
    bool idle_trimmed = false;
    for (;;) {
        std::function<void()> fn;
        {
            std::unique_lock lk(mu);
            for (;;) {
                const auto ready_pred = [] {
                    return !queue.empty() && pending.load(std::memory_order_relaxed) >= 2;
                };
                if (!ready_pred()) {
                    if (mem_shader_reclaim_on() && !idle_trimmed) {
                        if (!work_cv.wait_for(lk, std::chrono::seconds(2), ready_pred)) {
                            lk.unlock();
                            shader_release_thread_spare_pools();
                            idle_trimmed = true;
                            lk.lock();
                            continue;
                        }
                    } else {
                        work_cv.wait(lk, ready_pred);
                    }
                }
                lk.unlock();
                const long avail_mb = jobs_android_mem_avail_mb();
                const long min_mb = w85_async_pipe_shield_on() ? 1050 : 1024;
                if (avail_mb >= 0 && avail_mb < min_mb) {
                    lk.lock();
                    work_cv.wait_for(lk, std::chrono::milliseconds(500));
                    continue;
                }
                lk.lock();
                if (!queue.empty() && pending.load(std::memory_order_relaxed) >= 2) {
                    idle_trimmed = false;
                    fn = std::move(queue.front().fn);
                    queue.pop_front();
                    break;
                }
            }
        }
#ifdef TRACY_ENABLE
        HT_SCOPE("hurried worker job");
#endif
        run_guarded(fn);
        pending--;
        jobs_notify();
    }
}
#endif

void start() {
    // (claysong: with 16 hardware threads or more, 6 workers, else a third of them, 2 to 4; background_workers=<n>: n, 1 to 16.
    // device_policy.h workers: the rule and the setting, read as the device is made, before any job)
    const unsigned n = dev.policy.workers;
    for (unsigned i = 0; i < n; i++) std::thread(worker).detach();
#ifdef __ANDROID__
    const long ncpu = sysconf(_SC_NPROCESSORS_ONLN);
    const bool spawn_hurry = w83_pan_shader_pipe_smooth_on() && ncpu >= 6;
    if (spawn_hurry) std::thread(hurried_worker).detach();
    started = true;
    logf("vk: %u background workers (shader translation, pipelines)%s", n,
         spawn_hurry ? " + 1 nice+10 non-X4 hurried worker (PAN-W83-1)" : "");
#else
    started = true;
    logf("vk: %u background workers (shader translation, pipelines)", n);
#endif
}

} // namespace

void jobs_push(std::function<void()> fn, bool urgent, const std::atomic<bool>* flag, std::function<void()> on_failure) {
    fn = with_failure(std::move(fn), std::move(on_failure));
    std::lock_guard lk(mu);
    if (!started) start();
    pending++;
    if (urgent) queue.push_front({std::move(fn), flag});
    else queue.push_back({std::move(fn), flag});
    if (pending.load(std::memory_order_relaxed) >= 2) work_cv.notify_all();
    else work_cv.notify_one();
}
// Intel's Windows driver: four of the game's big compute pipelines built at once by Intel's compiler (up to 58 s each) can
// freeze the whole PC. One thread builds them one at a time there, below normal priority, beside the shared workers.
// (claysong) Between two of its builds no compute build is under way: the moment Intel's pipeline cache fetch waits for
// (pipeline_cache_between_builds). first: the front lane, in order among its own
void jobs_push_serial(std::function<void()> fn, std::function<void()> on_failure, bool first) {
    fn = with_failure(std::move(fn), std::move(on_failure));
    static std::mutex smu;
    static std::condition_variable scv;
    static std::deque<std::function<void()>> sq, sq_first;
    static bool sstarted = false;
    std::lock_guard lk(smu);
    if (!sstarted) {
        sstarted = true;
        std::thread([] {
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            SetThreadDescription(GetCurrentThread(), L"mkw_vk serial builds");
#ifdef TRACY_ENABLE
            HT_THREAD_NAME("mkw_vk serial builds");
#endif
            ub_thread_off();
            for (;;) {
                std::function<void()> fn;
                {
                    std::unique_lock lk(smu);
                    scv.wait(lk, [] { return !sq.empty() || !sq_first.empty(); });
                    auto& q = sq_first.empty() ? sq : sq_first;
                    fn = std::move(q.front());
                    q.pop_front();
                }
#ifdef TRACY_ENABLE
                HT_SCOPE("serial build");
#endif
                run_guarded(fn);
                jobs_notify();
                std::function<void()> between = pipeline_cache_between_builds;
                run_guarded(between);
            }
        }).detach();
        logf("vk: compute pipelines are built one at a time (the game's dispatches before the mesh fallback's)");
    }
    (first ? sq_first : sq).push_back(std::move(fn));
    scv.notify_one();
}
void jobs_notify() {
    std::lock_guard lk(mu);
    done_cv.notify_all();
}
bool jobs_wait(const std::atomic<bool>& flag) {
    std::unique_lock lk(mu);
    // (still queued: run here, now. A draw that must wait for its pipeline waited for every job queued before it, and a new
    // area queues a hundred pipelines: with ten workers at 0.3-2 s a build, frames stopped for 6-12 s, the draw's own build
    // still in the queue; Mako's RX 6600 log, one draw 118 s behind 26 queued jobs. Taken out of the queue under the lock a
    // worker takes jobs under, so it runs once, here or on a worker, and nothing is left queued for it)
    bool ran = false;
    if (!flag.load(std::memory_order_acquire))
        for (auto it = queue.begin(); it != queue.end(); ++it)
            if (it->flag == &flag) {
                std::function<void()> fn = std::move(it->fn);
                queue.erase(it);
                lk.unlock();
                run_guarded(fn);
                pending--;
                jobs_notify();
                lk.lock();
                ran = true;
                break;
            }
    done_cv.wait(lk, [&] { return flag.load(std::memory_order_acquire); });
    return ran;
}
bool jobs_hurry(const std::atomic<bool>& flag) {
    std::lock_guard lk(mu);
    if (flag.load(std::memory_order_acquire)) return false;
    for (auto it = queue.begin(); it != queue.end(); ++it)
        if (it->flag == &flag) {
            if (it != queue.begin()) {
                Entry e = std::move(*it);
                queue.erase(it);
                queue.push_front(std::move(e));
            }
            work_cv.notify_all();
            return true;
        }
    return false;
}
bool jobs_wait_for(const std::atomic<bool>& flag, double ms) {
    if (flag.load(std::memory_order_acquire)) return true;
    if (ms <= 0) return false;
    std::unique_lock lk(mu);
    return done_cv.wait_for(lk, std::chrono::duration<double, std::milli>(ms),
                            [&] { return flag.load(std::memory_order_acquire); });
}
int jobs_pending() {
    return pending.load();
}

} // namespace mkwvk
