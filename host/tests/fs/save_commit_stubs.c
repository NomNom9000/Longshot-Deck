/* What host/nn_fs.c and hos_close.c's hos_close_finish call from the rest of the runtime, for save_commit.cpp; failure
   injection at the Win32 boundary (linked with --wrap) and a count of save_lock's takes. */
#include "hos.h"
#include <windows.h>
#include <errno.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

unsigned char test_guest[2 * 1024 * 1024];
char test_logs[1024 * 1024];
int hos_trace, hos_hle_stats, test_fail_renames, test_crash_apply, test_apply_count;
int test_fail_journal_move, test_fail_journal_delete, test_committed_deletes, test_save_locks;
/* save_lock's events in order: one counter for every event; the first ask (a take called) and the first get (the take
   returned) since the check zeroed them, and test_save_lock_event() for the check's own (its release) */
int test_save_lock_seq, test_save_lock_asked, test_save_lock_got;
int test_save_lock_event(void) { return __atomic_add_fetch(&test_save_lock_seq, 1, __ATOMIC_SEQ_CST); }
static void first(int *at) {
    int zero = 0;
    const int now = test_save_lock_event();
    __atomic_compare_exchange_n(at, &zero, now, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
}
void hos_hle_counted(HleCount *h, void (*fn)(Ctx *c), Ctx *c) { (void)h, fn(c); }

static pthread_mutex_t save_test_gate = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t save_test_changed = PTHREAD_COND_INITIALIZER;
static int save_test_paused;
static _Thread_local int pause_save_lock;
void test_pause_next_save_lock(void) { pause_save_lock = 1; }
static void save_test_pause(void) {
    pthread_mutex_lock(&save_test_gate);
    save_test_paused = 1;
    pthread_cond_broadcast(&save_test_changed);
    while (save_test_paused) pthread_cond_wait(&save_test_changed, &save_test_gate);
    pthread_mutex_unlock(&save_test_gate);
}
void test_wait_for_save_pause(void) {
    pthread_mutex_lock(&save_test_gate);
    while (!save_test_paused) pthread_cond_wait(&save_test_changed, &save_test_gate);
    pthread_mutex_unlock(&save_test_gate);
}
void test_resume_save(void) {
    pthread_mutex_lock(&save_test_gate);
    save_test_paused = 0;
    pthread_cond_broadcast(&save_test_changed);
    pthread_mutex_unlock(&save_test_gate);
}

static pthread_rwlock_t *test_save_lock;
int __real_pthread_rwlock_wrlock(pthread_rwlock_t *lock);
int __real_pthread_rwlock_rdlock(pthread_rwlock_t *lock);
int __wrap_pthread_rwlock_wrlock(pthread_rwlock_t *lock) {
    if (!test_save_lock) test_save_lock = lock;   /* (the first mount takes save_lock first) */
    if (lock != test_save_lock) return __real_pthread_rwlock_wrlock(lock);
    if (pause_save_lock) {
        pause_save_lock = 0;
        save_test_pause();
    }
    __atomic_fetch_add(&test_save_locks, 1, __ATOMIC_SEQ_CST);
    first(&test_save_lock_asked);
    const int r = __real_pthread_rwlock_wrlock(lock);
    first(&test_save_lock_got);
    return r;
}
int __wrap_pthread_rwlock_rdlock(pthread_rwlock_t *lock) {
    if (lock != test_save_lock) return __real_pthread_rwlock_rdlock(lock);
    __atomic_fetch_add(&test_save_locks, 1, __ATOMIC_SEQ_CST);
    first(&test_save_lock_asked);
    const int r = __real_pthread_rwlock_rdlock(lock);
    first(&test_save_lock_got);
    return r;
}
void test_hold_save_lock(void) { __real_pthread_rwlock_wrlock(test_save_lock); }
void test_release_save_lock(void) { pthread_rwlock_unlock(test_save_lock); }
/* 1 when no thread holds save_lock, read or write (a refused hos_fs_save_root must leave it so) */
int test_save_lock_free(void) {
    if (pthread_rwlock_trywrlock(test_save_lock)) return 0;
    pthread_rwlock_unlock(test_save_lock);
    return 1;
}

/* (the builder's hello: TEST_SAID_<key> in the environment) */
int game_builder_said(const char *key, char *out, size_t cap) {
    char name[64];
    snprintf(name, sizeof name, "TEST_SAID_%s", key);
    const char *v = getenv(name);
    if (!v) return -1;
    const size_t n = strlen(v);
    if (n + 1 > cap) return -2;
    memcpy(out, v, n + 1);
    return (int)n;
}
void hos_log(const char *fmt, ...) {
    size_t at = strlen(test_logs);
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(test_logs + at, sizeof test_logs - at, fmt, ap);
    va_end(ap);
    at = strlen(test_logs);
    if (at + 1 < sizeof test_logs) test_logs[at] = '\n', test_logs[at + 1] = 0;
}
void hos_fatal(Ctx *c, const char *fmt, ...) { (void)c, (void)fmt; abort(); }
int hos_vcore_away(void) { return 0; }
void hos_vcore_back(void) {}
int hos_commit(uint64_t a, uint64_t n) { return a < sizeof test_guest && n <= sizeof test_guest - a; }
int test_hold_clock;
int64_t test_next_clock;
int64_t hos_now_ns(void) {
    if (test_hold_clock) return 1000000000LL;
    if (test_next_clock) return test_next_clock++;
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}
void hos_sleep_ns(int64_t n) {
    if (test_hold_clock) {
        const struct timespec delay = {n / 1000000000LL, n % 1000000000LL};
        nanosleep(&delay, NULL);
    }
}
int hos_mods_romfs(const char *r, char *o, size_t n) { (void)r, (void)o, (void)n; return 0; }
int hos_mods_dir_extras(const char *r, const char *b, void (*f)(void *, const char *, int, uint64_t), void *a) {
    (void)r, (void)b, (void)f, (void)a; return 0;
}
int hos_blank_cached_icon(const char *g, const char *h) { (void)g, (void)h; return 0; }
int hos_ultrawide_redirect(const char *g, char *o, size_t n) { (void)g, (void)o, (void)n; return 0; }
int hos_fix_pack(const char *g, const char *p, char *o, size_t n) { (void)g; (void)p; (void)o; (void)n; return 0; }
int hos_stand_in_damaged(const char *g, char *p, size_t n) { (void)g, (void)p, (void)n; return 0; }
void hos_movie_opened(const char *g) { (void)g; }
size_t hos_zs_frame(void *d, size_t cap, const void *s, size_t n) { (void)d, (void)cap, (void)s, (void)n; return 0; }
size_t hos_zs_frame_head(void *d, size_t cap, const void *s, size_t n) { (void)d, (void)cap, (void)s, (void)n; return 0; }

static int ends(const char *s, const char *end) {
    const size_t n = strlen(s), m = strlen(end);
    return n >= m && !strcmp(s + n - m, end);
}
/* (the steps a save's publication is ordered by, one a line while test_disk_on: "flush <file> <its bytes by then>",
   "sync <folder>", "move <from> <to>" and "delete <file>". The flushes are taken where win32_posix.c asks the system, and
   made only while they are noted: on a slow disk every case's together take minutes (#4420)) */
int test_disk_on;
char test_disk[32768];   /* (a Commit's 18 paths, each as long as nn_fs.c takes) */
static void disk_step(const char *fmt, ...) {
    if (!test_disk_on) return;
    const size_t at = strlen(test_disk);
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(test_disk + at, sizeof test_disk - at, fmt, ap);
    va_end(ap);
}
static const char *fd_path(int fd, char *out, size_t cap) {
    char link[64];
    snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
    const ssize_t n = readlink(link, out, cap - 1);
    out[n < 0 ? 0 : n] = 0;
    return out;
}
int __real_fdatasync(int fd);
int __wrap_fdatasync(int fd) {
    char path[4096];
    struct stat st;
    if (test_disk_on && !fstat(fd, &st)) disk_step("flush %s %lld\n", fd_path(fd, path, sizeof path), (long long)st.st_size);
    return test_disk_on ? __real_fdatasync(fd) : 0;
}
int __real_fsync(int fd);
int test_fail_fsync;   /* (the folders' flushes: a file's is fdatasync) */
int __wrap_fsync(int fd) {
    if (test_fail_fsync) { errno = EIO; return -1; }
    char path[4096];
    if (test_disk_on) disk_step("sync %s\n", fd_path(fd, path, sizeof path));
    return test_disk_on ? __real_fsync(fd) : 0;
}

int test_pause_publish;
BOOL __real_MoveFileExA(LPCSTR a, LPCSTR b, DWORD flags);
BOOL __wrap_MoveFileExA(LPCSTR a, LPCSTR b, DWORD flags) {
    if (ends(a, ".journal") && test_fail_journal_move) return SetLastError(ERROR_ACCESS_DENIED), FALSE;
    if (ends(a, ".longshot-new")) {
        if (test_pause_publish) {
            test_pause_publish = 0;
            save_test_pause();
        }
        if (test_crash_apply && ++test_apply_count == test_crash_apply) _exit(86);
        if (test_fail_renames) return test_fail_renames--, SetLastError(ERROR_ACCESS_DENIED), FALSE;
    }
    disk_step("move %s %s\n", a, b);
    return __real_MoveFileExA(a, b, flags);
}
/* (a rename's retries wait 50 ms each, 20 times: a failure injected for good made each such Commit a second long.
   A millisecond keeps them a wait without the second; nothing here counts the time) */
void __real_Sleep(DWORD ms);
void __wrap_Sleep(DWORD ms) { __real_Sleep(ms > 1 ? 1 : ms); }
BOOL __real_DeleteFileA(LPCSTR path);
BOOL __wrap_DeleteFileA(LPCSTR path) {
    if (strstr(path, "/save/")) test_committed_deletes++;
    if (ends(path, ".journal") && test_fail_journal_delete) return SetLastError(ERROR_ACCESS_DENIED), FALSE;
    disk_step("delete %s\n", path);
    return __real_DeleteFileA(path);
}

int test_fail_flush;
BOOL __real_FlushFileBuffers(HANDLE handle);
BOOL __wrap_FlushFileBuffers(HANDLE handle) {
    if (!test_fail_flush) return __real_FlushFileBuffers(handle);
    test_fail_flush = 0;
    SetLastError(ERROR_ACCESS_DENIED);
    return FALSE;
}

int test_fail_close;
BOOL __real_CloseHandle(HANDLE handle);
BOOL __wrap_CloseHandle(HANDLE handle) {
    const BOOL closed = __real_CloseHandle(handle);
    if (!test_fail_close) return closed;
    test_fail_close = 0;
    SetLastError(ERROR_ACCESS_DENIED);
    return FALSE;
}

/* (a read the system refuses: test_fail_pread the error, after test_pread_first bytes; the notices shown, counted, the last
   one's text and its thread) */
int test_fail_pread, test_pread_first;
pthread_t test_box_thread;
volatile int test_boxes;
char test_box[2048];
ssize_t __real_pread(int fd, void *buf, size_t n, off_t off);
ssize_t __wrap_pread(int fd, void *buf, size_t n, off_t off) {
    if (test_fail_pread && test_pread_first) {
        n = (size_t)test_pread_first, test_pread_first = 0;
        return __real_pread(fd, buf, n, off);
    }
    if (test_fail_pread) return errno = test_fail_pread, -1;
    return __real_pread(fd, buf, n, off);
}
int __wrap_MessageBoxA(HWND w, LPCSTR text, LPCSTR caption, UINT type) {
    (void)w, (void)caption, (void)type;
    snprintf(test_box, sizeof test_box, "%s", text);
    test_box_thread = pthread_self();
    __atomic_add_fetch(&test_boxes, 1, __ATOMIC_SEQ_CST);
    return 1;
}

/* (hos_close_finish's other calls: what it waits for is nn_fs.c's) */
void hos_log_flush(void) {}
void hos_input_movie_close(void) {}
void hos_pad_speaker_shutdown(void) {}
void hos_sdl_vibration_shutdown(void) {}
void hos_ab_end(void) {}
void hos_net_finish(void) {}
void hos_vi_present_trace_end(void) {}
void hos_crash_clean_end(void) {}
#include "cut/fs_close_finish.inc"
