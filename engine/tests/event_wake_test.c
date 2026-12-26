/* tests/test_event_wake.py's fixture: the real event_peek / event_signal / wait_until / event_wait (host/nn_os_sync.c) and
   the real Linux condition variable (host/posix/win32_posix.c), cut out into event_wake.inc, with stand-ins for the rest.
   Stress cases, each run with HOS_EVENT_WAKE_AFTER_UNLOCK off and on (argv[2]); a lost wake-up hangs, and the watchdog
   (alarm) ends the process with a failure:
   - pingpong: two threads hand two auto-clear events back and forth (every wait of one is the other's signal);
   - token: one producer, four consumers on one auto-clear event, each signal consumed exactly once (one waiter: wake one);
   - broadcast: a manual-reset event set and cleared each round under six waiters (several waiters: wake all);
   - queue: one sender, five receivers on one message queue (queue_put / queue_get_impl, wake all), every value received
     exactly once.
   argv[2] is a mask: 1 HOS_EVENT_WAKE_AFTER_UNLOCK, 2 HOS_WAKE_CHECK_FIRST (hos_cv_sleep_ready from host/hos_thread.c, with
   a stand-in virtual core that is always given up and taken back: a wake-up that finds nothing sleeps again). */
#include <windows.h>
#include <limits.h>
#include <linux/futex.h>
#include <signal.h>
#include <sys/syscall.h>

static __thread DWORD last_error;
typedef struct Obj {
    uint64_t key;
    SRWLOCK lk;
    CONDITION_VARIABLE cv;
    int mwait, signaled, autoclear;
    int64_t sig_ns;
    uint64_t *q;
    int qcap, qhead, qlen;
    unsigned life;
} Obj;
enum { HOS_CHAIN_WAIT = 1, HOS_CHAIN_WOKE, HOS_CHAIN_SIGNAL };
static int hos_chain_on;
static void hos_chain_note(int kind, uint64_t key, int x) { (void)kind, (void)key, (void)x; }
#define HOS_CHAIN(kind, key) ((void)(kind), (void)(key))
static int wake_lat_on(void) { return 0; }
static void wake_lat_note(int how, int64_t ns) { (void)how, (void)ns; }
static int64_t hos_now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000LL + ts.tv_nsec;
}
static void spin_until_set(Obj *o, volatile int *flag) { (void)o, (void)flag; }
static void poke_multiwait(Obj *o) { (void)o; }
enum { HOS_LIVE_PRIO_NOLOCK, HOS_LIVE_EVENT_WAKE_AFTER_UNLOCK, HOS_LIVE_NVN_COPY_POLL_UNLOCKED, HOS_LIVE_WAKE_CHECK_FIRST };
static int mode;
static long engaged, skipped, went_on;
static int hos_live_switch(int i) {
    return (i == HOS_LIVE_EVENT_WAKE_AFTER_UNLOCK && (mode & 1)) || (i == HOS_LIVE_WAKE_CHECK_FIRST && (mode & 2));
}
static void hos_switch_engaged(int i) { if (i == HOS_LIVE_EVENT_WAKE_AFTER_UNLOCK) __atomic_add_fetch(&engaged, 1, __ATOMIC_RELAXED); }
BOOL SleepConditionVariableSRW(CONDITION_VARIABLE *cv, SRWLOCK *l, DWORD ms, ULONG flags);
static int hos_cv_sleep(void *cv, void *lk, unsigned ms) { return SleepConditionVariableSRW(cv, lk, ms, 0); }
static int hos_vcore_away(void) { return 1; }
static void hos_vcore_back(void) {}
static void wake_check_note(int skip) { __atomic_add_fetch(skip ? &skipped : &went_on, 1, __ATOMIC_RELAXED); }
static void queue_trace(Obj *q, uint64_t v, const char *what) { (void)q, (void)v, (void)what; }
static void nvn_detached_present_wait(const int *length, SRWLOCK *queue_lock, const unsigned *life) { (void)length, (void)queue_lock, (void)life; }
static void nvn_detached_present_received(SRWLOCK *queue_lock, unsigned instance) { (void)queue_lock, (void)instance; }
#include "event_wake.inc"

static Obj ev[3];
static void ev_init(Obj *e, int autoclear) {
    memset(e, 0, sizeof *e);
    pthread_rwlock_init(&e->lk, NULL);
    e->autoclear = autoclear;
}
#define N 300000
static void *pong(void *unused) {
    (void)unused;
    for (int i = 0; i < N; i++) event_wait(&ev[0], 0, 0), event_signal(&ev[1]);
    return NULL;
}
static volatile int stop;
static long consumed;
static void *consumer(void *unused) {
    (void)unused;
    for (;;) {
        event_wait(&ev[0], 0, 0);
        if (__atomic_load_n(&stop, __ATOMIC_SEQ_CST)) { event_signal(&ev[1]); return NULL; }
        __atomic_add_fetch(&consumed, 1, __ATOMIC_RELAXED);
        event_signal(&ev[1]);
    }
}
#define WAITERS 6
#define ROUNDS 40000
static pthread_barrier_t bar;
static void *bwaiter(void *unused) {
    (void)unused;
    for (int r = 0; r < ROUNDS; r++) {
        pthread_barrier_wait(&bar);
        event_wait(&ev[0], 0, 0);
        pthread_barrier_wait(&bar);
        pthread_barrier_wait(&bar);
    }
    return NULL;
}

#define QN 200000
#define RECEIVERS 5
static long qsum, qgot;
static void *receiver(void *unused) {
    (void)unused;
    for (;;) {
        uint64_t v;
        queue_get_impl(&ev[2], &v, 1, -1, 0);
        if (!v) return NULL;
        __atomic_add_fetch(&qsum, (long)v, __ATOMIC_RELAXED);
        __atomic_add_fetch(&qgot, 1, __ATOMIC_RELAXED);
    }
}

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    mode = atoi(argv[2]);
    alarm(60);   /* (a lost wake-up: SIGALRM ends the run, a failure) */
    pthread_t th[WAITERS];
    if (!strcmp(argv[1], "pingpong")) {
        ev_init(&ev[0], 1), ev_init(&ev[1], 1);
        pthread_create(&th[0], NULL, pong, NULL);
        for (int i = 0; i < N; i++) event_signal(&ev[0]), event_wait(&ev[1], 0, 0);
        pthread_join(th[0], NULL);
    } else if (!strcmp(argv[1], "token")) {
        ev_init(&ev[0], 1), ev_init(&ev[1], 1);
        for (int k = 0; k < 4; k++) pthread_create(&th[k], NULL, consumer, NULL);
        for (int i = 0; i < N; i++) event_signal(&ev[0]), event_wait(&ev[1], 0, 0);
        __atomic_store_n(&stop, 1, __ATOMIC_SEQ_CST);
        for (int k = 0; k < 4; k++) event_signal(&ev[0]), event_wait(&ev[1], 0, 0);
        for (int k = 0; k < 4; k++) pthread_join(th[k], NULL);
        if (consumed != N) { printf("token: %ld consumed of %d\n", consumed, N); return 1; }
    } else if (!strcmp(argv[1], "broadcast")) {
        ev_init(&ev[0], 0);
        pthread_barrier_init(&bar, NULL, WAITERS + 1);
        for (int k = 0; k < WAITERS; k++) pthread_create(&th[k], NULL, bwaiter, NULL);
        for (int r = 0; r < ROUNDS; r++) {
            pthread_barrier_wait(&bar);
            event_signal(&ev[0]);
            pthread_barrier_wait(&bar);   /* (every waiter out of its wait) */
            __atomic_store_n(&ev[0].signaled, 0, __ATOMIC_SEQ_CST);   /* (event_clear) */
            pthread_barrier_wait(&bar);
        }
        for (int k = 0; k < WAITERS; k++) pthread_join(th[k], NULL);
    } else if (!strcmp(argv[1], "queue")) {
        memset(&ev[2], 0, sizeof ev[2]);
        pthread_rwlock_init(&ev[2].lk, NULL);
        ev[2].qcap = 8;
        ev[2].q = calloc(ev[2].qcap, 8);
        for (int k = 0; k < RECEIVERS; k++) pthread_create(&th[k], NULL, receiver, NULL);
        for (long i = 1; i <= QN; i++) queue_put(&ev[2], (uint64_t)i, 0, 0);
        for (int k = 0; k < RECEIVERS; k++) queue_put(&ev[2], 0, 0, 0);   /* (a 0 ends a receiver) */
        for (int k = 0; k < RECEIVERS; k++) pthread_join(th[k], NULL);
        if (qgot != QN || qsum != (long)QN * (QN + 1) / 2) { printf("queue: %ld received (sum %ld)\n", qgot, qsum); return 1; }
    } else {
        return 2;
    }
    if ((mode & 2) && !went_on) { printf("%s: HOS_WAKE_CHECK_FIRST never ran\n", argv[1]); return 1; }
    if ((mode & 1) && strcmp(argv[1], "queue") && !engaged) { printf("%s: the switch never engaged\n", argv[1]); return 1; }
    printf("%s mode %d: ok (%ld wakes after the unlock; wake check: %ld slept again without a core, %ld went on)\n", argv[1],
           mode, engaged, skipped, went_on);
    return 0;
}
