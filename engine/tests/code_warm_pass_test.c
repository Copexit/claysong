/* Exercise the actual Linux pass without the game. */
#define _GNU_SOURCE
#include "../host/code_warm.c"
#include <fcntl.h>
#include <stdarg.h>

void hos_log(const char *fmt, ...) { (void)fmt; }

#define CHECK(c) do { if (!(c)) { fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #c); return 1; } } while (0)

static int present(int fd, void *p, long page) {
    uint64_t entry = 0;
    off_t offset = (off_t)((uintptr_t)p / (uintptr_t)page * sizeof entry);
    if (pread(fd, &entry, sizeof entry, offset) != sizeof entry) return -1;
    return (int)(entry >> 63);
}

typedef struct { void *address; size_t size; } Mapping;
static void *unload(void *arg) {
    Mapping *m = (Mapping *)arg;
    for (int i = 0; i < 10000; i++) {
        munmap(m->address, m->size);
        mmap(m->address, m->size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    }
    return NULL;
}

int main(void) {
    long page = sysconf(_SC_PAGESIZE);
    CHECK(page > 0);
    int file = memfd_create("code-warm-test", 0);
    CHECK(file >= 0 && !ftruncate(file, page * 2));
    CHECK(pwrite(file, "x", 1, 0) == 1); /* first page cached; second is not */
    char *map = mmap(NULL, (size_t)page * 2, PROT_READ, MAP_SHARED, file, 0);
    CHECK(map != MAP_FAILED);
    int pagemap = open("/proc/self/pagemap", O_RDONLY);
    CHECK(pagemap >= 0);
    unsigned char vec[2];
    CHECK(!mincore(map, (size_t)page * 2, vec));
    CHECK((vec[0] & 1) && !(vec[1] & 1));
    CHECK(present(pagemap, map, page) == 0 && present(pagemap, map + page, page) == 0);
    CHECK(warm_range((uintptr_t)map, (uintptr_t)map + (uint64_t)page * 2, page, vec, -1) == 1);
    CHECK(present(pagemap, map, page) == 1 && present(pagemap, map + page, page) == 0);
    close(pagemap);
    munmap(map, (size_t)page * 2);
    close(file);

    Mapping m = {mmap(NULL, (size_t)page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0), (size_t)page};
    CHECK(m.address != MAP_FAILED);
    *(volatile char *)m.address = 1;
    pthread_t thread;
    CHECK(!pthread_create(&thread, NULL, unload, &m));
    for (int i = 0; i < 10000; i++) warm_range((uintptr_t)m.address, (uintptr_t)m.address + m.size, page, vec, -1);
    CHECK(!pthread_join(thread, NULL));
    munmap(m.address, m.size);
    return 0;
}
