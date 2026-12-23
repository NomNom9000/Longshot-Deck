// Staged save commits through the real nn::fs HLEs (host/nn_fs.c) over the Linux Win32 layer, no game: failed overwrites,
// publication, discarded work, crash recovery, hostile journals, delete/rename, staging failure and mount fallback, links,
// retries, type changes, shared mounts, open writers, two processes, the profile's saves folder and the close
// (hos_close_finish waits for a Commit in progress and lets none start after). Kills and other processes are forks.
#include "self_run.h"
#include "a64.h"
#include "../../../game/game.h"
extern "C" {
#include "../../romfs.h"
#include "../../romfs_index.h"
}
#include <cerrno>
#include <csignal>
#include <fcntl.h>
#include <functional>
#include <linux/magic.h>
#include <map>
#include <regex>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/vfs.h>
#include <sys/wait.h>
#include <thread>
#include <tuple>
#include <unistd.h>

namespace fs = std::filesystem;
using WriteNote = std::tuple<int, uint64_t, int>;
static std::vector<WriteNote> write_notes;
struct WriteEvent {
  uint64_t mount;
  int64_t at_ns;
};
static std::map<std::pair<uint64_t, int>, WriteEvent> write_events;
using StartedNote = std::tuple<uint64_t, int, uint64_t, uint64_t>;
static std::vector<StartedNote> started_notes;
using FileNote = std::tuple<int, std::string, uint64_t>;
static std::vector<FileNote> file_notes;
using DeletedSlotNote = std::tuple<std::string, int, uint64_t>;
static std::vector<DeletedSlotNote> deleted_slot_notes;
using MountNote = std::tuple<uint64_t, std::string, size_t>;
static std::vector<MountNote> mount_notes;
static std::vector<WriteNote> shutdown_notes;
static std::string shutdown_user;
extern "C" int hos_fs_save_user(char* out, size_t cap);
extern "C" uint64_t hos_fs_save_mount();
extern "C" void game_shutdown() {
  shutdown_notes = write_notes;
  char user[33];
  if (hos_fs_save_user(user, sizeof user)) shutdown_user = user;
}
extern "C" void game_save_write_note(int kind, uint64_t write, int slot, uint64_t mount, int64_t at_ns) {
  write_notes.emplace_back(kind, write, slot);
  write_events[{write, kind}] = {mount, at_ns};
}
extern "C" void game_save_write_started(uint64_t write, int slot, uint64_t mount, int64_t at_ns,
                                         uint64_t active_mount) {
  started_notes.emplace_back(write, slot, mount, active_mount);
  game_save_write_note(GAME_SAVE_WRITE_STARTED, write, slot, mount, at_ns);
}
extern "C" void game_save_note(int kind, const char* rel, uint64_t mount) {
  file_notes.emplace_back(kind, rel ? rel : "", mount);
}
extern "C" void game_save_slot_deleted(const char* uid, int slot, uint64_t mount) {
  deleted_slot_notes.emplace_back(uid ? uid : "", slot, mount);
}
extern "C" void game_save_mount(uint64_t mount, const char* uid) {
  mount_notes.emplace_back(mount, uid ? uid : "", write_notes.size());
}
extern "C" {
extern unsigned char test_guest[];
extern char test_logs[];
extern const char* hos_user_dir;
extern const char* hos_romfs_dir;
struct HosRomfsFile;
static bool fail_romfs;
static size_t marked;
void hos_mark_written(const void* p, size_t n) {
  if (p == test_guest + 8192) marked = n;
}
int64_t __real_hos_romfs_file_read(HosRomfsFile*, uint64_t, void*, uint64_t);
int64_t __wrap_hos_romfs_file_read(HosRomfsFile* f, uint64_t off, void* buf, uint64_t n) {
  const auto got = __real_hos_romfs_file_read(f, off, buf, n);
  return fail_romfs ? -1 : got;
}
extern int test_fail_renames, test_crash_apply, test_fail_journal_move, test_fail_journal_delete, test_committed_deletes,
    test_save_locks, test_save_lock_asked, test_save_lock_got, test_fail_close, test_fail_flush, test_fail_fsync;
int test_save_lock_event(void);
void test_hold_save_lock(void);
void test_release_save_lock(void);
void test_pause_next_save_lock(void);
void test_wait_for_save_pause(void);
void test_resume_save(void);
extern int test_pause_publish, test_hold_clock, test_disk_on;
extern char test_disk[];
extern HosRomfsIndex *hos_romfs_index;
extern int test_fail_pread, test_pread_first;
extern pthread_t test_box_thread;
extern volatile int test_boxes;
extern char test_box[];
extern int64_t test_next_clock;
int64_t hos_now_ns();
int test_save_lock_free(void);
int hos_fs_save_progress(uint64_t* begun, int32_t* begun_slot, uint64_t* done, int32_t* done_slot, int64_t* done_ns);
int hos_fs_save_root(char* out, size_t cap);
int hos_fs_game_save_root(char* out, size_t cap);
void hos_fs_save_end(void);
int hos_save_dir_choose(void);
const char* hos_save_dir_refused(void);
const char* hos_save_dir_source(void);
void hos_close_finish(void);
#define FS_HLES(X)                                                                                                     \
  X(rom, 8MountRomEPKc) X(counted, 8ReadFileEPmNS0_10FileHandleElPvm)                                                 \
  X(option, 8ReadFileEPmNS0_10FileHandleElPvmRKNS0_10ReadOptionE)                                                      \
  X(mount, 13MountSaveDataEPKcRKNS_7account3UidE) X(open, 8OpenFileEPNS0_10FileHandleEPKci)                            \
  X(write, 9WriteFileENS0_10FileHandleElPKvmRKNS0_11WriteOptionE) X(resize, 11SetFileSizeENS0_10FileHandleEl)          \
  X(close, 9CloseFileENS0_10FileHandleE) X(read, 8ReadFileENS0_10FileHandleElPvm) X(flush, 9FlushFileENS0_10FileHandleE) \
  X(create, 10CreateFileEPKcl) X(remove, 10DeleteFileEPKc) X(mkdir, 15CreateDirectoryEPKc)                            \
  X(rmtree, 26DeleteDirectoryRecursivelyEPKc) X(rename, 10RenameFileEPKcS2_) X(commit, 6CommitEPKc)                   \
  X(unmount, 7UnmountEPKc) X(readonly, 21MountSaveDataReadOnlyEPKcNS_13ApplicationIdERKNS_7account3UidE)             \
  X(cache, 17MountCacheStorageEPKci) X(temp, 21MountTemporaryStorageEPKc)
#define DECLARE(key, sym) void imp__ZN2nn2fs##sym(Ctx* c);
FS_HLES(DECLARE)
}
enum Hle {
#define KEY(key, sym) H_##key,
  FS_HLES(KEY)
};
static void (*const hles[])(Ctx*) = {
#define FN(key, sym) imp__ZN2nn2fs##sym,
    FS_HLES(FN)};
static const char* const UID = "00000000000000000000000000000001";
static const uint64_t ERROR = 0x2EE202, ALL = ~0ull;
static const int ignore_xfsz = (signal(SIGXFSZ, SIG_IGN), 0);   // (a write past the size limit fails, not kills)

static void wr(const fs::path& p, const std::string& s) { write_file(p.string(), s.data(), s.size()); }
static std::string rd(const fs::path& p) { return read_file(p.string()); }
static bool there(const fs::path& p) { return fs::exists(fs::symlink_status(p)); }
template <class F> static auto limited(rlim_t size, F fn) {   // (a file size limit: a write past it fails, as on a full disk)
  rlimit old;
  getrlimit(RLIMIT_FSIZE, &old);
  rlimit lim = {size, old.rlim_max};
  setrlimit(RLIMIT_FSIZE, &lim);
  auto r = fn();
  setrlimit(RLIMIT_FSIZE, &old);
  return r;
}

// (REQUIRE in a case; in a process of its own, outside any case, a failure ends it)
#define FS_REQUIRE(x)                                                                      \
  do {                                                                                     \
    if (doctest::is_running_in_test) REQUIRE(x);                                           \
    else if (!(x)) std::fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #x), _exit(1);   \
  } while (0)
#define FS_CHECK(x)                                                                        \
  do {                                                                                     \
    if (doctest::is_running_in_test) CHECK(x);                                             \
    else if (!(x)) std::fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #x), _exit(1);   \
  } while (0)
struct Fs {
  fs::path root, c, w, j;
  explicit Fs(const fs::path& r)
      : root(r), c(r / "save" / UID), w(r / "save-work" / UID), j(r / "save-work" / (std::string(UID) + ".journal")) {
    fs::create_directories(c);
    hos_user_dir = strdup(r.c_str());
    test_logs[0] = 0;
    put(64, "save", 5);
    test_guest[128] = 1;
  }
  uint64_t put(uint64_t at, const void* d, size_t n) { return memcpy(test_guest + at, d, n), at; }
  uint64_t path(const std::string& rel, uint64_t at = 256) {
    const std::string s = "save:/" + rel;
    return put(at, s.c_str(), s.size() + 1);
  }
  uint64_t call(Hle h, std::vector<uint64_t> args) {
    Ctx ctx = {};
    std::copy(args.begin(), args.end(), ctx.x);
    hles[h](&ctx);
    return ctx.x[0];
  }
  uint64_t mount() { const uint64_t r = call(H_mount, {64, 128}); FS_REQUIRE(r == 0); return r; }
  void unmount() { call(H_unmount, {64}); }
  uint64_t commit() { return call(H_commit, {64}); }
  void create(const std::string& rel, uint64_t size = 0) { FS_REQUIRE(call(H_create, {path(rel), size}) == 0); }
  uint64_t open(const std::string& rel, uint64_t mode = 3) {
    FS_REQUIRE(call(H_open, {1024, path(rel), mode}) == 0);
    uint64_t h;
    return memcpy(&h, test_guest + 1024, 8), h;
  }
  uint64_t write(uint64_t h, const std::string& d, uint64_t at = 0) {
    return call(H_write, {h, at, put(65536, d.data(), d.size()), d.size(), 0});
  }
  std::string read(uint64_t h, size_t n) {
    return call(H_read, {h, 0, 8192, n}) == 0 ? std::string((char*)test_guest + 8192, n) : "(failed)";
  }
  void close(uint64_t h) { call(H_close, {h}); }
  void replace(const std::string& rel, const std::string& d) {
    if (!there(w / rel)) create(rel);
    const uint64_t h = open(rel);
    FS_CHECK(call(H_resize, {h, d.size()}) == 0);
    FS_CHECK(write(h, d) == 0);
    close(h);
  }
  void clean() {
    CHECK_FALSE(there(j));
    for (auto& e : fs::recursive_directory_iterator(c)) FS_CHECK(e.path().extension() != ".longshot-new");
  }
  std::string text() const { return test_logs; }
  size_t said(const std::string& s) const {
    size_t n = 0;
    for (size_t at = text().find(s); at != std::string::npos; at = text().find(s, at + 1)) n++;
    return n;
  }
};
static std::pair<uint64_t, uint64_t> saves(bool writing = false, int32_t* begun_slot = nullptr,
                                          int32_t* done_slot = nullptr, int64_t* done_ns = nullptr) {
  uint64_t b, d;
  int32_t bs, ds;
  int64_t at;
  CHECK(hos_fs_save_progress(&b, &bs, &d, &ds, &at) == writing);
  if (begun_slot) *begun_slot = bs;
  if (done_slot) *done_slot = ds;
  if (done_ns) *done_ns = at;
  return {b, d};
}
// (the cases' folders are in memory where there is a RAM file system with room, and the game's flushes are left out
// (save_commit_stubs.c): on a slow or busy disk the flushes, and the files made and renamed, take longer than this check has
// (#4420). The cases can't tell: their crashes are killed processes, and what one wrote is there, flushed or not. The
// flushes' own case makes them, on the disk)
static fs::path on_disk() {
  static const TempDir t;
  return t.path;
}
static bool ram_has_room() {
  struct statfs s;
  return !statfs("/dev/shm", &s) && s.f_type == TMPFS_MAGIC && s.f_bavail * s.f_bsize > 16 << 20;
}
static fs::path base() {
  struct Ram {
    fs::path path;
    Ram() {
      char name[] = "/dev/shm/longshot-save-commit-XXXXXX";
      if (ram_has_room() && mkdtemp(name)) path = name;
      std::fprintf(stderr, "the cases' folders: %s\n", path.empty() ? "on the disk" : path.c_str());
    }
    ~Ram() {
      std::error_code e;
      if (!path.empty()) fs::remove_all(path, e);
    }
  };
  static const Ram ram;
  if (ram.path.empty()) return on_disk();
  if (ram_has_room()) return ram.path;   // (asked for each case: another program may fill it)
  std::fprintf(stderr, "/dev/shm has too little room left: this case's folder is on the disk\n");
  return on_disk();
}
static Fs fresh(const std::string& name) { return Fs(base() / name); }
static std::map<fs::path, int64_t> stamps(const fs::path& d, bool files_only = false) {
  std::map<fs::path, int64_t> m;
  for (auto& e : fs::recursive_directory_iterator(d)) {
    if (files_only && !e.is_regular_file()) continue;
    struct stat st;
    lstat(e.path().c_str(), &st);
    m[e.path()] = st.st_mtim.tv_sec * 1000000000ll + st.st_mtim.tv_nsec;
  }
  return m;
}
// (a forked process: its status; the body returns 0 when all is well)
static int forked(const std::function<int()>& body) {
  fflush(stdout);
  const pid_t pid = fork();
  if (pid == 0) _exit(body());
  int st = 0;
  waitpid(pid, &st, 0);
  return WIFEXITED(st) ? WEXITSTATUS(st) : 128;
}
#define EXPECT(c) (void)((c) || (fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #c), bad = 1))

TEST_CASE("every save call the change touches is declared HLE( at a line's start (the build hooks only those)") {
  const std::string src = read_repo_file("host/nn_fs.c");
#define HOOKED(key, sym) CHECK(src.find("\nHLE(_ZN2nn2fs" #sym ")") != std::string::npos);
  FS_HLES(HOOKED)
}

// (a process of its own that runs steps when asked: the answer of each)
struct Worker {
  pid_t pid = -1;
  int to[2], from[2];
  Worker(const fs::path& root, std::vector<std::function<long(Fs&)>> steps) {
    if (pipe(to) || pipe(from)) return;
    fflush(stdout);
    if ((pid = fork()) == 0) {
      for (int fd = 3; fd < 1024; fd++)   // (only its own ends: the parent's close ends it, and its exit is the parent's EOF)
        if (fd != to[0] && fd != from[1]) close(fd);
      Fs f(root);
      for (int op; read(to[0], &op, sizeof op) == sizeof op;) {
        const long r = steps[op](f);
        if (write(from[1], &r, sizeof r) != sizeof r) break;
      }
      _exit(0);
    }
    close(to[0]), close(from[1]);
  }
  long operator()(int op) {
    long r = -999;
    if (write(to[1], &op, sizeof op) != sizeof op || read(from[0], &r, sizeof r) != sizeof r) return -999;
    return r;
  }
  int end() {
    int st = 0;
    if (pid > 0) close(to[1]), close(from[0]), waitpid(pid, &st, 0), pid = -1;
    return WIFEXITED(st) ? WEXITSTATUS(st) : 128;
  }
  ~Worker() { end(); }
};

TEST_CASE("counted RomFS reads distinguish a failed block from end of file") {
  Fs f = fresh("romfs-error");
  f.mount();   // the lock tracking stub identifies save_lock on the first mount
  f.unmount();
  const std::string dir = f.root.string();
  hos_romfs_dir = dir.c_str();
  wr(f.root / "data.bin", "abc");
  REQUIRE(f.call(H_rom, {f.put(64, "rom", 4)}) == 0);
  REQUIRE(f.call(H_open, {1024, f.put(256, "rom:/data.bin", 14), 1}) == 0);
  uint64_t h, count;
  memcpy(&h, test_guest + 1024, 8);
  for (auto op : {H_counted, H_option}) {
    CHECK(f.call(op, {2048, h, 3, 8192, 2, 0}) == 0);
    memcpy(&count, test_guest + 2048, 8);
    CHECK(count == 0);
    CHECK(f.call(op, {2048, h, 1, 8192, 2, 0}) == 0);
    memcpy(&count, test_guest + 2048, 8);
    CHECK(count == 2);
    marked = 0;
    fail_romfs = true;   // the index reader returns -1 for a failed NX slice check
    CHECK(f.call(op, {2048, h, 1, 8192, 2, 0}) == ERROR);
    fail_romfs = false;
    CHECK(marked == 2);
    CHECK(f.said("RomFS read failed"));
    memcpy(&count, test_guest + 2048, 8);
    CHECK(count == 0);
  }
  f.close(h);
  f.unmount();
  hos_romfs_dir = nullptr;
}

// (the game's file as a player has it: a .nup and its index, builder/crates/game-files/src/romfs.rs, with a file stored as it
// is and one as a zstd frame. Told in the log alone: no memory for a read is not the drive's fault.
// The "alone:" cases are run by the one after them, each in a process of its own: what is logged and told is counted a run)
TEST_CASE("alone: a refused read of the nup" * doctest::skip()) {
  Fs f = fresh("romfs-nup");
  auto le = [](std::string& to, uint64_t v, int n) { for (; n--; v >>= 8) to += (char)(v & 255); };
  const std::string nup = std::string("NUP\x01", 4) + std::string(252, 'n'), names = "packed.binraw.bin";
  const std::string path = (f.root / "game.nup").string();
  wr(f.root / "game.nup", nup);
  std::string idx = "LSRI";
  le(idx, 1, 4), le(idx, 2, 4), le(idx, 0, 4), le(idx, nup.size(), 8);
  idx += nup.substr(0x18, 32);
  le(idx, path.size(), 4), le(idx, names.size(), 4);
  idx += path;
  idx.resize((idx.size() + 7) / 8 * 8);
  le(idx, 200, 8), le(idx, 3, 8), le(idx, 12, 8), le(idx, 0, 4), le(idx, 10, 2), le(idx, 1, 2);   // packed.bin
  le(idx, 160, 8), le(idx, 3, 8), le(idx, 3, 8), le(idx, 10, 4), le(idx, 7, 2), le(idx, 0, 2);    // raw.bin
  wr(f.root / "longshot_romfs.idx", idx + names);
  char why[512] = "";
  hos_romfs_dir = "/no/such/folder";
  hos_romfs_index = hos_romfs_index_open((f.root / "longshot_romfs.idx").c_str(), why, sizeof why);
  CAPTURE(why);
  REQUIRE(hos_romfs_index);
  REQUIRE(f.call(H_rom, {f.put(64, "rom", 4)}) == 0);
  REQUIRE(f.call(H_open, {1024, f.put(256, "rom:/raw.bin", 13), 1}) == 0);
  uint64_t h;
  memcpy(&h, test_guest + 1024, 8);
  CHECK(f.call(H_counted, {2048, h, 1, 8192, 2, 0}) == 0);
  test_fail_pread = ENOMEM;
  CHECK(f.call(H_counted, {2048, h, 1, 8192, 2, 0}) == ERROR);
  CHECK(f.said("(2 bytes at 161)") == 1);
  CHECK(f.call(H_open, {1024, f.put(256, "rom:/packed.bin", 16), 1}) != 0);
  CHECK(f.said("(12 bytes at 200)") == 1);
  char head[2];
  uint64_t size;
  hos_romfs_head("packed.bin", head, sizeof head, &size);
  CHECK(f.said("bytes at 200)") == 3);   // (its first bytes, then the whole file tried)
  test_fail_pread = 0;
  f.close(h);
  f.unmount();
  hos_romfs_index_close(hos_romfs_index);
  hos_romfs_index = nullptr;
  hos_romfs_dir = nullptr;
}

// (issue 4227: a drive that cannot read the .nup left the game on a white screen, and the log had no reason)
TEST_CASE("alone: a game file the drive cannot read" * doctest::skip()) {
  Fs f = fresh("romfs-drive");
  const std::string dir = f.root.string();
  hos_romfs_dir = dir.c_str();
  wr(f.root / "data.bin", "abc");
  REQUIRE(f.call(H_rom, {f.put(64, "rom", 4)}) == 0);
  REQUIRE(f.call(H_open, {1024, f.put(256, "rom:/data.bin", 14), 1}) == 0);
  uint64_t h;
  memcpy(&h, test_guest + 1024, 8);
  auto refused = [&](int error) {
    test_fail_pread = error;
    const auto r = f.call(H_counted, {2048, h, 1, 8192, 2, 0});
    test_fail_pread = 0;
    return r;
  };
  auto boxes = [](int want) {   // (the notice is on a thread of its own: a wait for it, and for one too many)
    auto shown = [] { return __atomic_load_n(&test_boxes, __ATOMIC_ACQUIRE); };   // (with the text and the thread it was shown on)
    for (int i = 0; i < 200 && shown() < want; i++) usleep(10000);
    usleep(50000);
    return shown();
  };
  CHECK(f.call(H_counted, {2048, h, 1, 8192, 2, 0}) == 0);
  for (int i = 0; i < 20; i++) CHECK(refused(ENOMEM) == ERROR);   // (not the drive's fault: the log alone, and not each time)
  CHECK(f.said("there was no memory for it (error 12)") == 8);
  CHECK(f.said("RomFS read failed for rom:/data.bin at 1, 2 bytes") == 8);
  CHECK(boxes(0) == 0);
  fflush(stdout);
  const pid_t headless = fork();
  if (!headless) {   // (a headless run has nobody to tell)
    setenv("HOS_HEADLESS", "1", 1);
    refused(EIO);
    _exit(boxes(1));
  }
  int st = 0;
  REQUIRE(waitpid(headless, &st, 0) == headless);
  CHECK(st == 0);
  hos_romfs_dir = "/no/such/folder";   // (a drive unplugged in play: the folder is gone too, and the player is still told)
  CHECK(refused(EIO) == ERROR);
  hos_romfs_dir = dir.c_str();
  CHECK(f.said("the drive reported an I/O error (error 5)"));
  REQUIRE(boxes(1) == 1);
  CHECK_FALSE(pthread_equal(test_box_thread, pthread_self()));   // (the game's thread goes on while it is up)
  CHECK(std::string(test_box).find("the drive reported an I/O error") != std::string::npos);
  CHECK(std::string(test_box).find("another drive") != std::string::npos);
  test_pread_first = 1;   // (one byte read, the next refused: the place is the refused one's)
  CHECK(refused(EIO) == ERROR);
  CHECK(f.said("(1 bytes at 2)"));
  test_logs[0] = 0;
  for (int i = 0; i < 1000; i++) refused(EIO);   // (a game that asks for the file again and again)
  CHECK(boxes(1) == 1);
  CHECK(strlen(test_logs) < 8192);
  f.close(h);
  f.unmount();
  hos_romfs_dir = nullptr;
}

TEST_CASE("a game file that cannot be read: the log says where and why, and the player is told once") {
  for (const char* name : {"alone: a refused read of the nup", "alone: a game file the drive cannot read"}) {
    const SelfRun r = run_self(name);
    CHECK_MESSAGE(r.status == 0, r.out);
    CHECK_MESSAGE(r.out.find(" 1 passed | 0 failed |") != std::string::npos, r.out);   // (one was there to run)
  }
}

// (the workers are forks of this process)
TEST_CASE("two processes: one owner of a save at a time, its pending recovery left alone, taken over at its exit") {
  const fs::path root = base() / "processes";
  const fs::path c = root / "save" / UID, w = root / "save-work" / UID;
  const fs::path j = root / "save-work" / (std::string(UID) + ".journal"), lock = root / "save-work" / (std::string(UID) + ".lock");
  const fs::path failed = j.string() + ".failed";
  fs::create_directories(c / "slot");
  wr(c / "slot/progress.sav", "old");
  const std::string busy = "fs: save: another running copy of the game has this save; refusing mount";
  auto recovery = [&] {
    std::map<fs::path, std::pair<std::string, int64_t>> m;
    for (auto& [p, t] : stamps(root / "save-work")) if (fs::is_regular_file(p)) m[p] = {rd(p), t};
    for (auto& [p, t] : stamps(c)) if (p.extension() == ".longshot-new") m[p] = {rd(p), t};
    return m;
  };
  enum { MOUNT, RMTREE, OWNER, ZERO, COMMIT, DELETES, RETRY, FAIL, UNFAIL, UNMOUNT, ALIAS, CRASH };
  Worker a(root, {[](Fs& f) { return (long)f.call(H_mount, {64, 128}); },
                  [](Fs& f) { return (long)f.call(H_rmtree, {f.path("slot")}); },
                  [](Fs& f) { return f.replace("slot/progress.sav", "owner"), 0l; },
                  [](Fs&) { return test_committed_deletes = 0, 0l; }, [](Fs& f) { return (long)f.commit(); },
                  [](Fs&) { return (long)test_committed_deletes; },
                  [](Fs& f) { return f.replace("slot/progress.sav", "retry"), 0l; },
                  [](Fs&) { return test_fail_renames = 1000, 0l; }, [](Fs&) { return test_fail_renames = 0, 0l; },
                  [](Fs& f) { return f.unmount(), 0l; },
                  [](Fs& f) { return f.put(4096, "alias", 6), (long)f.call(H_mount, {4096, 128}); },
                  [](Fs& f) {
                    f.replace("slot/progress.sav", "pending");
                    f.call(H_unmount, {4096});
                    test_crash_apply = 1;
                    return (long)f.commit();   // (exits 86 at its first rename, the journal flushed)
                  }});
  enum { TRY, BUSY, UNAVAILABLE };
  Worker b(root, {[](Fs& f) { return (long)f.call(H_mount, {64, 128}); },
                  [&](Fs& f) { return (long)f.said(busy); },
                  [](Fs& f) { return (long)f.said("work copy unavailable"); }});
  REQUIRE(a(MOUNT) == 0);
  struct stat st;
  lstat(lock.c_str(), &st);
  const ino_t inode = st.st_ino;
  CHECK(a(RMTREE) == 0);
  a(OWNER);
  auto before = recovery();
  CHECK(b(TRY) != 0);
  CHECK(b(BUSY) == 1);
  CHECK(b(UNAVAILABLE) == 0);
  CHECK(recovery() == before);   // (the second mount touched nothing of the owner's work)
  a(ZERO);
  CHECK(a(COMMIT) == 0);
  CHECK(rd(c / "slot/progress.sav") == "owner");
  CHECK(a(DELETES) == 0);   // (no committed file deleted before its replacement)

  a(RETRY), a(FAIL);
  CHECK(a(COMMIT) == (long)ERROR);
  CHECK(there(j));
  wr(failed, "retired marker");
  before = recovery();
  CHECK(b(TRY) != 0);
  CHECK(recovery() == before);   // (the non-owner neither replayed, retired nor cleaned it)
  CHECK(a(COMMIT) == (long)ERROR);
  CHECK(recovery() == before);
  CHECK(a(DELETES) == 0);
  a(UNFAIL);
  CHECK(a(COMMIT) == 0);
  CHECK_FALSE(there(j));
  CHECK(rd(c / "slot/progress.sav") == "retry");

  a(UNMOUNT);
  before = recovery();
  CHECK(b(TRY) != 0);
  CHECK(b(BUSY) == 3);   // (Unmount keeps ownership until the process ends)
  CHECK(recovery() == before);
  CHECK(a(MOUNT) == 0);
  CHECK(a(ALIAS) == 0);
  a(CRASH);
  CHECK(a.end() == 86);
  CHECK(there(j));
  CHECK(rd(c / "slot/progress.sav") == "retry");
  CHECK(b(MOUNT) == 0);   // (the owner gone: b owns, and replays J)
  CHECK(rd(c / "slot/progress.sav") == "pending");
  CHECK(rd(w / "slot/progress.sav") == "pending");
  CHECK_FALSE(there(j));
  CHECK(rd(failed) == "retired marker");
  lstat(lock.c_str(), &st);
  CHECK(st.st_ino == inode);

  const fs::path fb = base() / "fallback-owner";
  fs::create_directories(fb / "save" / UID);
  wr(fb / "save" / UID / "option.sav", std::string(96, 'o'));
  Worker owner(fb, {[](Fs& f) { return limited(8, [&] { return (long)f.call(H_mount, {64, 128}); }); },
                    [](Fs& f) { return (long)f.said("using the committed folder"); }, [](Fs& f) { return f.unmount(), 0l; }});
  Worker second(fb, {[](Fs& f) { return (long)f.call(H_mount, {64, 128}); }, [&](Fs& f) { return (long)f.said(busy); }});
  CHECK(owner(0) == 0);
  CHECK(owner(1) > 0);
  owner(2);
  CHECK(second(0) != 0);
  CHECK(second(1) > 0);   // (a failed staging setup kept ownership)
}

TEST_CASE("(a) a real partial overwrite fails; C stays old and CloseFile restores W") {
  Fs f = fresh("a");
  std::string old;
  for (int i = 0; i < 256; i++) old += "old saved bytes!";
  wr(f.c / "progress.sav", old);
  f.mount();
  const uint64_t h = f.open("progress.sav");
  CHECK(limited(8, [&] { return f.write(h, std::string(64, 'N')); }) == ERROR);
  f.close(h);
  CHECK(rd(f.c / "progress.sav") == old);
  CHECK(rd(f.w / "progress.sav") == old);
  f.unmount();
}

TEST_CASE("(b) three files committed together, nothing staged left, a no-op Commit") {
  Fs f = fresh("b");
  wr(f.c / "option.sav", "old");
  f.mount();
  for (const char* p : {"slot_00/progress.sav", "slot_00/caption.sav", "option.sav"}) f.replace(p, fs::path(p).stem().string());
  CHECK(rd(f.c / "option.sav") == "old");
  CHECK_FALSE(there(f.c / "slot_00"));
  CHECK(f.commit() == 0);
  CHECK(rd(f.c / "option.sav") == "option");
  CHECK(rd(f.c / "slot_00/progress.sav") == "progress");
  CHECK(rd(f.c / "slot_00/caption.sav") == "caption");
  f.clean();
  for (auto& e : fs::recursive_directory_iterator(f.c))   // (an hour old: a rewrite shows, however soon it comes)
    fs::last_write_time(e, fs::last_write_time(e) - std::chrono::hours(1));
  const auto before = stamps(f.c);
  CHECK(f.commit() == 0);
  CHECK(stamps(f.c) == before);
  for (const char* s : {"fs: save: published 3 files in ", "create file", "write save:", "resize save:", "close save:", "fs: Commit:"})
    CHECK_MESSAGE(f.said(s) > 0, s);
  f.unmount();
}

// (what a save needs to outlive a power cut, which no other case can see: each step is on the disk before one relies on it)
TEST_CASE("a Commit flushes the staged files and their folders, publishes the journal, then the files, then ends the journal") {
  Fs f(fs::canonical(on_disk()) / "flush-order");   // (the flushes name the files as the system does)
  wr(f.c / "option.sav", "old");
  f.mount();
  auto steps = [&](const std::function<uint64_t()>& work) {
    test_disk[0] = 0, test_disk_on = 1;
    CHECK(work() == 0);
    test_disk_on = 0;
    std::string s = test_disk;
    std::replace(s.begin(), s.end(), '\\', '/');
    for (const auto& [path, name] : {std::pair{f.j, "JOURNAL"}, {f.c, "SAVE"}, {f.w, "WORK"}, {f.root, "USER"},
                                     {f.root.parent_path(), "ABOVE"}})
      for (size_t at; (at = s.find(path.string())) != std::string::npos;) s.replace(at, path.string().size(), name);
    return s;
  };
  f.replace("slot_00/progress.sav", "progress");
  const uint64_t h = f.open("option.sav");
  CHECK(f.call(H_resize, {h, 7}) == 0);
  CHECK(f.write(h, "options") == 0);
  CHECK(steps([&] { return f.call(H_flush, {h}); }) == "flush WORK/option.sav 7\n");
  f.close(h);
  CHECK(steps([&] { return f.commit(); }) ==
        "flush SAVE/0.longshot-new 7\n"   // (whole, and their names, before the journal that promises them)
        "flush SAVE/2.longshot-new 8\n"
        "sync SAVE\n"
        "sync USER/save\n"
        "sync USER\n"
        "sync ABOVE\n"
        "flush JOURNAL.tmp 48\n"
        "move JOURNAL.tmp JOURNAL\n"
        "sync USER/save-work\n"   // (the journal's own name, before a committed file changes)
        "move SAVE/0.longshot-new SAVE/option.sav\n"
        "move SAVE/2.longshot-new SAVE/slot_00/progress.sav\n"
        "sync SAVE/slot_00\n"   // (each changed folder, the save's own last, before the journal goes)
        "sync SAVE\n"
        "delete JOURNAL\n"
        "sync USER/save-work\n");
  CHECK(steps([&] { return f.commit(); }) == "");   // (nothing new: no step at all)
  CHECK(rd(f.c / "option.sav") == "options");
  CHECK(rd(f.c / "slot_00/progress.sav") == "progress");
  f.clean();
  f.unmount();
}

TEST_CASE("(confined) the user folder's parent refused, as the sandbox does: Commit still publishes") {
  if (geteuid() == 0) return;
  const fs::path up = base() / "confined";
  Fs f(up / "user");
  f.mount();
  chmod(up.c_str(), 0311);   // (passed through, not opened)
  f.replace("slot_00/progress.sav", "progress");
  CHECK(f.commit() == 0);
  CHECK(rd(f.c / "slot_00/progress.sav") == "progress");
  f.clean();
  f.unmount();
  chmod(up.c_str(), 0700);
}

TEST_CASE("(save) a save counts once both its files are written and committed; not a failed write, nor another file's") {
  Fs f = fresh("which-save");
  f.mount();
  const uint64_t first = saves().first;
  f.replace("slot_00/progress.sav", "progress");
  CHECK(f.commit() == 0);
  CHECK(saves().first == first + 1);
  CHECK(saves().second <= first);   // (no caption)
  f.replace("slot_00/caption.sav", "caption");
  f.replace("slot_00/progress.sav", "progress");   // (the same bytes: still a save)
  CHECK(saves().second <= first);   // (not before its Commit)
  CHECK(f.commit() == 0);
  CHECK(saves() == std::make_pair(first + 2, first + 2));
  f.replace("option.sav", "options");
  CHECK(f.commit() == 0);
  CHECK(saves() == std::make_pair(first + 2, first + 2));
  f.replace("slot_01/caption.sav", "caption");
  f.replace("slot_01/progress.sav", "progress");
  test_fail_renames = 100;
  CHECK(f.commit() == ERROR);
  CHECK(saves().second == first + 2);
  test_fail_renames = 0;
  CHECK(f.commit() == 0);
  CHECK(saves().second == first + 3);   // (a Commit that replays the journal)
  for (const char* spoiled : {"progress.sav", "caption.sav"}) {
    CAPTURE(spoiled);
    const uint64_t before = saves().second;
    for (const char* name : {"progress.sav", "caption.sav"}) {
      const uint64_t h = f.open(std::string("slot_00/") + name);
      saves(!strcmp(name, "progress.sav"));
      if (!strcmp(name, spoiled)) CHECK(limited(2, [&] { return f.write(h, std::string(64, 'N')); }) == ERROR);
      else CHECK(f.write(h, "NEW") == 0);
      f.close(h);
      saves();
    }
    f.commit();
    CHECK(saves().second == before);   // (the old one restored)
    f.replace("slot_00/progress.sav", "progress");
    f.replace("slot_00/caption.sav", "caption");
    CHECK(f.commit() == 0);
    CHECK(saves().second > before);
  }
  f.unmount();
}

TEST_CASE("a caption committed alone cannot complete a later progress write") {
  Fs f = fresh("old-caption");
  f.mount();
  const auto before = saves();
  f.replace("slot_27/caption.sav", "caption");
  CHECK(f.commit() == 0);
  f.replace("slot_27/progress.sav", "progress");
  CHECK(f.commit() == 0);
  CHECK(saves().first == before.first + 1);
  CHECK(saves().second == before.second);
  f.unmount();
}

TEST_CASE("one Commit reports both complete writes with their physical slots") {
  Fs f = fresh("paired-notes");
  f.mount();
  const auto mount = hos_fs_save_mount();
  REQUIRE(mount != 0);
  write_notes.clear();
  file_notes.clear();
  const auto before = saves();
  const auto first = before.first + 1, second = first + 1;
  CHECK(f.call(H_open, {1024, f.path("slot_29/progress.sav"), 3}) != 0);
  CHECK(write_notes.empty());

  f.replace("slot_17/caption.sav", "first caption");
  f.replace("slot_29/progress.sav", "first progress");
  f.replace("slot_17/progress.sav", "second progress");
  f.replace("slot_29/caption.sav", "second caption");
  const std::vector<WriteNote> staged = {
      {GAME_SAVE_WRITE_STARTED, first, 29}, {GAME_SAVE_WRITE_STAGED, first, 29},
      {GAME_SAVE_WRITE_STARTED, second, 17}, {GAME_SAVE_WRITE_STAGED, second, 17}};
  CHECK(write_notes == staged);
  for (const auto& [kind, write, slot] : staged) {
    const auto event = write_events.at({write, kind});
    CHECK(event.mount == mount);
    CHECK(event.at_ns > 0);
  }
  CHECK(saves().second == before.second);

  test_fail_renames = 100;
  CHECK(f.commit() == ERROR);
  CHECK(write_notes == staged);
  test_fail_renames = 0;
  const auto earliest_commit = hos_now_ns();
  test_next_clock = earliest_commit;
  const auto result = f.commit();
  test_next_clock = 0;
  CHECK(result == 0);
  CHECK(f.commit() == 0);

  auto published = staged;
  published.emplace_back(GAME_SAVE_WRITE_PUBLISHED, first, 29);
  published.emplace_back(GAME_SAVE_WRITE_PUBLISHED, second, 17);
  CHECK(write_notes == published);
  CHECK(file_notes.empty());   // Write stages and publication use only the identified events.
  int32_t begun_slot, done_slot;
  int64_t done_ns;
  CHECK(saves(false, &begun_slot, &done_slot, &done_ns) == std::make_pair(second, second));
  for (auto write : {first, second}) {
    const auto event = write_events.at({write, GAME_SAVE_WRITE_PUBLISHED});
    CHECK(event.mount == mount);
    CHECK(event.at_ns >= earliest_commit);
    CHECK(event.at_ns == done_ns);
  }
  CHECK(begun_slot == 17);
  CHECK(done_slot == 17);
  CHECK(rd(f.c / "slot_29/progress.sav") == "first progress");
  CHECK(rd(f.c / "slot_17/caption.sav") == "first caption");
  f.unmount();
}

TEST_CASE("overwrites, missing files, failed closes and remounts do not complete a stale pair") {
  Fs f = fresh("invalid-pairs");
  f.mount();
  for (const char* reason : {"overlap", "close", "untouched", "truncate", "removed", "missing", "recreated", "unmount", "alias"}) {
    CAPTURE(reason);
    const auto before = saves();
    const auto write = before.first + 1;
    write_notes.clear();
    f.replace("slot_45/caption.sav", "caption");
    if (!there(f.w / "slot_45/progress.sav")) f.create("slot_45/progress.sav");
    const auto progress = f.open("slot_45/progress.sav");
    CHECK(saves(true).first == write);
    CHECK(write_notes == std::vector<WriteNote>{{GAME_SAVE_WRITE_STARTED, write, 45}});
    if (strcmp(reason, "untouched") != 0) CHECK(f.write(progress, "progress") == 0);
    if (!strcmp(reason, "overlap")) f.replace("slot_45/progress.sav", "overlap");
    if (!strcmp(reason, "close")) test_fail_close = 1;
    if (!strcmp(reason, "truncate")) CHECK(f.call(H_resize, {progress, 0}) == 0);
    f.close(progress);
    if (!strcmp(reason, "removed")) CHECK(f.call(H_remove, {f.path("slot_45/caption.sav")}) == 0);
    if (!strcmp(reason, "missing") || !strcmp(reason, "recreated"))
      CHECK(fs::remove(f.w / "slot_45/caption.sav"));
    if (!strcmp(reason, "recreated")) f.create("slot_45/caption.sav", 8);
    if (!strcmp(reason, "unmount")) { f.unmount(); f.mount(); }
    const auto commit_mount = !strcmp(reason, "alias") ? f.put(4096, "alias", 6) : 64;
    if (commit_mount != 64) CHECK(f.call(H_mount, {commit_mount, 128}) == 0);
    CHECK(f.call(H_commit, {commit_mount}) == 0);
    if (commit_mount != 64) f.call(H_unmount, {commit_mount});
    CHECK(saves().second == before.second);
    CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_DISCARDED, saves().first, 45));

    write_notes.clear();
    f.replace("slot_45/progress.sav", "fresh progress");
    f.replace("slot_45/caption.sav", "fresh caption");
    const auto fresh_write = saves().first;
    CHECK(f.commit() == 0);
    CHECK(saves().second == fresh_write);
    CHECK(write_notes == std::vector<WriteNote>{{GAME_SAVE_WRITE_STARTED, fresh_write, 45},
        {GAME_SAVE_WRITE_STAGED, fresh_write, 45}, {GAME_SAVE_WRITE_PUBLISHED, fresh_write, 45}});
  }
  f.unmount();
}

TEST_CASE("a lone failed half can be retried in either order without Commit") {
  Fs f = fresh("retry-pair");
  f.mount();
  for (const auto& [failed, first, second] : {std::tuple{"progress", "caption", "progress"},
                                             std::tuple{"caption", "progress", "caption"}}) {
    const std::string file = std::string("slot_74/") + failed + ".sav";
    if (!there(f.w / file)) f.create(file);
    const auto old = f.open(file);
    CHECK(limited(2, [&] { return f.write(old, std::string(64, 'N')); }) == ERROR);
    f.close(old);
    write_notes.clear();
    f.replace(std::string("slot_74/") + first + ".sav", "first");
    f.replace(std::string("slot_74/") + second + ".sav", "second");
    const auto write = saves().first;
    CHECK(f.commit() == 0);
    CHECK(write_notes == std::vector<WriteNote>{{GAME_SAVE_WRITE_STARTED, write, 74},
        {GAME_SAVE_WRITE_STAGED, write, 74}, {GAME_SAVE_WRITE_PUBLISHED, write, 74}});
  }
  f.unmount();
}

TEST_CASE("a dropped missing file cannot become part of a successful Commit retry") {
  Fs f = fresh("missing-on-retry");
  f.mount();
  const auto before = saves().second;
  f.replace("slot_75/caption.sav", "caption");
  f.replace("slot_75/progress.sav", "progress");
  const auto write = saves().first;
  CHECK(fs::remove(f.w / "slot_75/caption.sav"));
  test_fail_renames = 100;
  CHECK(f.commit() == ERROR);
  CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_DISCARDED, write, 75));
  wr(f.w / "slot_75/caption.sav", "outside the write attempt");
  test_fail_renames = 0;
  CHECK(f.commit() == 0);
  CHECK_FALSE(there(f.c / "slot_75/caption.sav"));
  CHECK(saves().second == before);
  f.unmount();
}

TEST_CASE("the other file may be deleted and recreated before its first open") {
  Fs f = fresh("recreate-counterpart");
  f.mount();
  f.replace("slot_46/progress.sav", "old progress");
  f.replace("slot_46/caption.sav", "old caption");
  CHECK(f.commit() == 0);
  for (const auto& [first, second] : {std::pair{"progress", "caption"}, std::pair{"caption", "progress"}}) {
    const std::string a = std::string("slot_46/") + first + ".sav", b = std::string("slot_46/") + second + ".sav";
    f.replace(a, "new");
    CHECK(f.call(H_remove, {f.path(b)}) == 0);
    f.replace(b, "new");
    CHECK(f.commit() == 0);
    CHECK(saves().first == saves().second);
  }
  f.unmount();
}

TEST_CASE("an older save can publish after a newer save on another account") {
  Fs a = fresh("publication-order");
  a.mount();
  const auto first_mount = hos_fs_save_mount();
  a.replace("slot_71/progress.sav", "first progress");
  a.replace("slot_71/caption.sav", "first caption");
  const auto older = saves().first;

  const auto other = a.put(4096, "other", 6);
  test_guest[128] = 2;
  CHECK(a.call(H_mount, {other, 128}) == 0);
  test_guest[128] = 1;
  const auto second_mount = hos_fs_save_mount();
  CHECK(second_mount > first_mount);
  file_notes.clear();
  a.close(a.open("slot_71/progress.sav", 1));
  CHECK(a.call(H_mkdir, {a.path("slot_70")}) == 0);
  CHECK(a.call(H_rmtree, {a.path("slot_70")}) == 0);
  CHECK(file_notes.empty());
  const auto other_path = [&](const char* relative) {
    const auto guest = std::string("other:/slot_72/") + relative;
    return a.put(256, guest.c_str(), guest.size() + 1);
  };
  for (const char* name : {"progress.sav", "caption.sav"}) {
    CHECK(a.call(H_create, {other_path(name), 0}) == 0);
    CHECK(a.call(H_open, {1024, other_path(name), 3}) == 0);
    uint64_t h;
    memcpy(&h, test_guest + 1024, sizeof h);
    CHECK(a.write(h, "second") == 0);
    a.close(h);
  }
  const auto newer = saves().first;
  write_notes.clear();
  test_next_clock = hos_now_ns();
  CHECK(a.call(H_commit, {other}) == 0);
  CHECK(a.commit() == 0);
  test_next_clock = 0;
  CHECK(write_notes == std::vector<WriteNote>{{GAME_SAVE_WRITE_PUBLISHED, newer, 72},
      {GAME_SAVE_WRITE_PUBLISHED, older, 71}});
  int32_t done_slot;
  int64_t done_ns;
  CHECK(saves(false, nullptr, &done_slot, &done_ns).second == newer);
  const auto first_publication = write_events.at({older, GAME_SAVE_WRITE_PUBLISHED});
  const auto second_publication = write_events.at({newer, GAME_SAVE_WRITE_PUBLISHED});
  CHECK(first_publication.mount == first_mount);
  CHECK(second_publication.mount == second_mount);
  CHECK(first_publication.at_ns > second_publication.at_ns);
  CHECK(second_publication.at_ns == done_ns);
  CHECK(done_slot == 72);
  a.call(H_unmount, {other});
  CHECK(hos_fs_save_mount() == first_mount);
  a.unmount();
}

TEST_CASE("operations waiting for the lock cannot act on a remounted save") {
  Fs f = fresh("stale-save-operation");
  f.mount();
  for (const auto op : {H_open, H_commit}) {
    CAPTURE(op);
    f.replace("slot_73/progress.sav", "old progress");
    f.replace("slot_73/caption.sav", "old caption");
    const auto before = saves();
    uint64_t code = 0;
    const auto path = f.path("slot_73/progress.sav", 4096);
    std::thread stale([&] {
      test_pause_next_save_lock();
      code = op == H_open ? f.call(H_open, {1024, path, 3}) : f.commit();
    });
    test_wait_for_save_pause();
    f.unmount();
    f.mount();
    f.replace("slot_73/progress.sav", "new progress");
    f.replace("slot_73/caption.sav", "new caption");
    const auto current = saves().first;
    CHECK(current == before.first + 1);
    test_resume_save();
    stale.join();
    CHECK(code != 0);
    CHECK(saves().first == current);
    CHECK(saves().second == before.second);
    CHECK(f.commit() == 0);
    CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_PUBLISHED, current, 73));
  }
  f.unmount();
}

TEST_CASE("(c) a mount again discards work without a Commit") {
  Fs f = fresh("c");
  wr(f.c / "option.sav", "old");
  f.mount();
  f.replace("option.sav", "uncommitted");
  f.unmount();
  f.mount();
  CHECK(rd(f.w / "option.sav") == "old");
  f.unmount();
}

TEST_CASE("(d) a crash after the journal's publication, and one during its apply, replay at the next mount") {
  for (int crash : {1, 2}) {
    CAPTURE(crash);
    Fs f = fresh("d" + std::to_string(crash));
    wr(f.c / "option.sav", "old");
    CHECK(forked([&] {
            f.mount();
            f.replace("option.sav", "new");
            f.replace("account.sav", "account");
            test_crash_apply = crash;
            f.commit();
            return 87;
          }) == 86);
    const std::string jt = rd(f.j);
    CHECK(jt.size() >= 2);
    CHECK(jt.substr(jt.size() - 2) == "E\n");
    if (crash == 1) {
      CHECK(rd(f.c / "option.sav") == "old");
      CHECK_FALSE(there(f.c / "account.sav"));
    }
    f.mount();
    CHECK(rd(f.c / "option.sav") == "new");
    CHECK(rd(f.c / "account.sav") == "account");
    CHECK(rd(f.w / "account.sav") == "account");
    f.clean();
    f.unmount();
  }
}

TEST_CASE("(e) incomplete and hostile journals refused without deleting unrelated files") {
  const std::string journals[] = {"R option.sav\n", "R option.sav\nD ../outside\nE\n", "R option.sav\nD /outside\nE\n",
                                  std::string("R option.sav\0x\nE\n", 17), std::string("R option.sav\nE\0x\n", 17), ""};
  int i = 0;
  for (const std::string& journal : journals) {
    CAPTURE(i);
    Fs f = fresh("e" + std::to_string(i++));
    wr(f.c / "option.sav", "old");
    fs::create_directories(f.w.parent_path());
    wr(f.j, journal);
    wr(f.c / "0.longshot-new", "new");
    wr(f.c / "stray.longshot-new", "stray");
    f.mount();
    CHECK(rd(f.c / "option.sav") == "old");
    CHECK_FALSE(there(f.j));
    CHECK(rd(f.c / "0.longshot-new") == "new");
    CHECK(rd(f.c / "stray.longshot-new") == "stray");
    f.unmount();
  }
}

TEST_CASE("(f) delete tree, rename, folder made, file deleted; the player's own files kept") {
  Fs f = fresh("f");
  fs::create_directories(f.c / "slot_00");
  fs::create_directories(f.c / "old-slot/inner");
  fs::create_directories(f.c / "kept");
  wr(f.c / "slot_00/progress.sav", "old");
  wr(f.c / "old.sav", "rename me");
  wr(f.c / "old-slot/inner/progress.sav", "folder rename");
  wr(f.c / "kept/option.sav", "old");
  f.mount();
  wr(f.c / "player.txt", "keep");
  wr(f.c / "kept/player.txt", "keep nested");
  f.replace("kept/option.sav", "new");
  CHECK(f.call(H_rmtree, {f.path("slot_00")}) == 0);
  const uint64_t h = f.open("old.sav");
  CHECK(f.call(H_rename, {f.path("old.sav"), f.path("new.sav", 2048)}) != 0);   // (open: refused)
  CHECK(f.call(H_remove, {f.path("old.sav")}) != 0);
  f.close(h);
  CHECK(f.call(H_rename, {f.path("old.sav"), f.path("new.sav", 2048)}) == 0);
  CHECK(f.call(H_rename, {f.path("old-slot"), f.path("new-slot", 2048)}) == 0);
  f.create("delete.sav");
  CHECK(f.call(H_remove, {f.path("delete.sav")}) == 0);
  CHECK(f.call(H_mkdir, {f.path("empty")}) == 0);
  CHECK(there(f.c / "slot_00/progress.sav"));
  CHECK(f.commit() == 0);
  for (const char* gone : {"slot_00", "old.sav", "delete.sav", "old-slot"}) CHECK_MESSAGE(!there(f.c / gone), gone);
  CHECK(rd(f.c / "new.sav") == "rename me");
  CHECK(fs::is_directory(f.c / "empty"));
  CHECK(rd(f.c / "player.txt") == "keep");
  CHECK(rd(f.c / "kept/player.txt") == "keep nested");
  CHECK(rd(f.c / "kept/option.sav") == "new");
  CHECK(rd(f.c / "new-slot/inner/progress.sav") == "folder rename");
  f.clean();
  f.unmount();
}

TEST_CASE("(g) a failure in staging keeps C; a later Commit publishes") {
  Fs f = fresh("g");
  wr(f.c / "option.sav", "old");
  f.mount();
  f.replace("option.sav", std::string(4096, 'N'));
  f.replace("account.sav", std::string(4096, 'A'));
  CHECK(limited(16, [&] { return f.commit(); }) == ERROR);
  CHECK(rd(f.c / "option.sav") == "old");
  CHECK_FALSE(there(f.c / "account.sav"));
  f.clean();
  CHECK(f.commit() == 0);
  CHECK(rd(f.c / "option.sav") == std::string(4096, 'N'));
  CHECK(rd(f.c / "account.sav") == std::string(4096, 'A'));
  f.clean();
  f.unmount();
}

TEST_CASE("(h) the work copy failing at mount falls back to writes in place") {
  Fs f = fresh("h");
  std::string old(4096, 'o');
  wr(f.c / "option.sav", old);
  const fs::path outside = f.root / "outside";
  fs::create_directories(outside);
  wr(outside / "kept", "outside");
  fs::create_directory_symlink(outside, f.c / "linked");
  fs::create_symlink(outside / "kept", f.c / "file-link");
  limited(8, [&] { return f.mount(), 0; });
  f.create("linked/through");
  CHECK(there(outside / "through"));   // (in place: its old link behaviour)
  uint64_t h = f.open("file-link", 1);
  CHECK(f.read(h, 7) == "outside");
  f.close(h);
  h = f.open("option.sav");
  CHECK(f.write(h, "direct") == 0);
  f.close(h);
  CHECK(rd(f.c / "option.sav").rfind("direct", 0) == 0);
  CHECK(f.said("using the committed folder") > 0);
  const uint64_t before = saves().first;
  const auto notes_start = write_notes.size();
  f.create("slot_42/progress.sav");
  f.create("slot_42/caption.sav");
  for (const char* n : {"slot_42/progress.sav", "slot_42/caption.sav"}) {
    h = f.open(n);
    CHECK(f.call(H_resize, {h, 8}) == 0);
    CHECK(f.write(h, "in place") == 0);
    f.close(h);
  }
  CHECK(saves().second < before + 1);
  CHECK(f.commit() == 0);
  CHECK(saves() == std::make_pair(before + 1, before + 1));
  CHECK(std::vector<WriteNote>(write_notes.begin() + notes_start, write_notes.end()) == std::vector<WriteNote>{
    {GAME_SAVE_WRITE_STARTED, before + 1, 42}, {GAME_SAVE_WRITE_STAGED, before + 1, 42},
    {GAME_SAVE_WRITE_PUBLISHED, before + 1, 42}});
  h = f.open("slot_42/progress.sav");
  CHECK(f.call(H_resize, {h, ALL}) == ERROR);
  f.close(h);
  h = f.open("slot_42/caption.sav");
  CHECK(f.write(h, "in place") == 0);
  f.close(h);
  CHECK(f.commit() == 0);
  CHECK(saves().second == before + 1);
  CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_DISCARDED, before + 2, 42));
  h = f.open("slot_42/progress.sav");
  CHECK(limited(2, [&] { return f.write(h, std::string(64, 'N')); }) == ERROR);
  f.close(h);
  h = f.open("slot_42/caption.sav");
  CHECK(f.write(h, "matching caption") == 0);
  f.close(h);
  CHECK(f.commit() == 0);
  CHECK(saves().second == before + 1);
  CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_DISCARDED, before + 3, 42));
  for (const char* n : {"slot_42/progress.sav", "slot_42/caption.sav"}) {
    h = f.open(n);
    CHECK(f.write(h, "fresh") == 0);
    f.close(h);
  }
  CHECK(f.commit() == 0);
  CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_PUBLISHED, before + 4, 42));
  fs::create_directory_symlink(outside, f.c / "slot_43");
  f.create("slot_43/progress.sav");
  f.create("slot_43/caption.sav");
  for (const char* n : {"slot_43/progress.sav", "slot_43/caption.sav"}) {
    h = f.open(n);
    CHECK(f.write(h, "linked") == 0);
    f.close(h);
  }
  CHECK(f.commit() == 0);
  CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_DISCARDED, before + 5, 43));
  CHECK(saves().second == before + 4);
  for (const char* n : {"slot_42/progress.sav", "slot_42/caption.sav"}) {
    h = f.open(n);
    CHECK(f.write(h, "regular") == 0);
    f.close(h);
  }
  CHECK(f.commit() == 0);
  CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_PUBLISHED, before + 6, 42));
  f.unmount();
}

// (the copies of the player's files an in-place save keeps while it writes: <uid>.<n>.kept in save-work)
static int kept(const Fs& f) {
  int n = 0;
  for (auto& e : fs::directory_iterator(f.w.parent_path())) n += e.path().extension() == ".kept";
  return n;
}
// (a save folder whose link keeps it from a work copy, so the game writes in place)
static Fs in_place(const char* name, const std::string& old) {
  Fs f = fresh(name);
  fs::create_directories(f.c / "slot_44");
  wr(f.c / "slot_44/progress.sav", old);
  wr(f.root / "outside.sav", old);
  fs::create_symlink(f.root / "outside.sav", f.c / "slot_44/caption.sav");
  f.mount();
  REQUIRE(f.said("using the committed folder") > 0);
  return f;
}
// (as the game saves: it cuts the file to 0, then writes it; only the first 16 bytes find room)
static void failed_save(Fs& f, uint64_t h) {
  CHECK(f.call(H_resize, {h, 0}) == 0);
  CHECK(limited(16, [&] { return f.write(h, std::string(64, 'N')); }) == ERROR);
}

// (the saves are compared in brackets, so a failure doesn't print them)
TEST_CASE("a failed in-place save keeps the slot's earlier save") {
  const std::string old(100000, 'o');   // (more than one of the copy's 64 KB blocks)
  Fs f = in_place("in-place-failed-write", old);
  for (const char* file : {"slot_44/progress.sav", "slot_44/caption.sav"}) {
    CAPTURE(file);
    const auto reader = f.open(file, 1);
    const auto h = f.open(file);
    failed_save(f, h);
    f.close(h);
    CHECK((rd(f.c / file) == old));
    CHECK((f.read(reader, 1000) == old.substr(0, 1000)));   // (a handle open all along reads the file put back)
    f.close(reader);
    CHECK(kept(f) == 0);
  }
  CHECK(fs::is_symlink(f.c / "slot_44/caption.sav"));   // (written back through the link, which stays one)
  CHECK((rd(f.root / "outside.sav") == old));

  // (two handles on the file: put back once the last closes, an unmount in between included)
  const auto a = f.open("slot_44/progress.sav"), b = f.open("slot_44/progress.sav");
  failed_save(f, a);
  f.close(a);
  f.unmount();
  f.close(b);
  CHECK((rd(f.c / "slot_44/progress.sav") == old));
  CHECK(kept(f) == 0);

  // (the file put back is an ordinary one again: a change of its size alone stays)
  f.mount();
  const auto h = f.open("slot_44/progress.sav");
  CHECK(f.call(H_resize, {h, 5}) == 0);
  f.close(h);
  CHECK(rd(f.c / "slot_44/progress.sav") == "ooooo");
  f.unmount();
}

TEST_CASE("two names of one in-place save share the copy from before both writers") {
  const std::string old(4096, 'o');
  Fs f = in_place("in-place-two-names", old);
  fs::create_hard_link(f.c / "slot_44/progress.sav", f.c / "slot_44/again.sav");
  const auto a = f.open("slot_44/progress.sav"), b = f.open("slot_44/again.sav");
  failed_save(f, a);
  failed_save(f, b);   // (its content is the first writer's by now)
  CHECK(kept(f) == 1);
  f.close(a);
  f.close(b);
  CHECK((rd(f.c / "slot_44/progress.sav") == old));
  CHECK(fs::equivalent(f.c / "slot_44/progress.sav", f.c / "slot_44/again.sav"));
  CHECK(kept(f) == 0);
  f.unmount();
}

TEST_CASE("an in-place save with no room for a copy on the disk is refused and the file left as it is") {
  const std::string old(4096, 'o');
  Fs f = in_place("in-place-no-room", old);
  const fs::path progress = f.c / "slot_44/progress.sav";
  const auto refused = [&](uint64_t h) {
    CHECK(f.call(H_resize, {h, 0}) == ERROR);
    CHECK(f.write(h, "N") == ERROR);
    return 0;
  };
  for (int again = 0; again < 2; again++) {   // (the game tries again at once)
    const auto h = f.open("slot_44/progress.sav");
    limited(16, [&] { return refused(h); });
    f.close(h);
    CHECK((rd(progress) == old));
    CHECK(kept(f) == 0);
  }
  {   // (nor on a copy whose name may not be on the disk)
    const auto h = f.open("slot_44/progress.sav");
    test_fail_fsync = 1;
    refused(h);
    test_fail_fsync = 0;
    f.close(h);
    CHECK((rd(progress) == old));
    CHECK(kept(f) == 0);
  }
  const auto h = f.open("slot_44/progress.sav");   // (room again)
  CHECK(f.call(H_resize, {h, 0}) == 0);
  CHECK(f.write(h, "new") == 0);
  f.close(h);
  CHECK(rd(progress) == "new");
  CHECK(kept(f) == 0);
  f.unmount();
}

TEST_CASE("an earlier save goes back with no room on the drive, and never over another file") {
  const std::string old(4096, 'o');
  Fs f = in_place("in-place-put-back", old);
  const fs::path progress = f.c / "slot_44/progress.sav";
  auto h = f.open("slot_44/progress.sav");
  failed_save(f, h);
  limited(16, [&] { return f.close(h), 0; });
  CHECK((rd(progress) == old));
  CHECK(kept(f) == 0);

  // (its file can't be removed, moved or replaced by the game while its copy may have to go back)
  f.create("slot_44/other.sav");
  h = f.open("slot_44/progress.sav");
  failed_save(f, h);
  const uint64_t from = f.path("slot_44/progress.sav"), other = f.path("slot_44/other.sav", 512);
  CHECK(f.call(H_remove, {from}) != 0);
  CHECK(f.call(H_rename, {from, f.path("slot_44/moved.sav", 768)}) != 0);
  CHECK(f.call(H_rename, {other, from}) != 0);
  CHECK(f.call(H_rmtree, {f.path("slot_44")}) != 0);
  CHECK(f.call(H_remove, {f.path("slot_44//progress.sav")}) != 0);
  f.close(h);
  CHECK((rd(progress) == old));
  CHECK(f.call(H_remove, {f.path("slot_44/progress.sav")}) == 0);

  // (nor through the save's read-only mount, whose other calls outside a slot's folder take no lock)
  f.put(1536, "ro", 3);
  REQUIRE(f.call(H_readonly, {1536, 0, 128}) == 0);
  wr(f.c / "system.sav", old);
  h = f.open("system.sav");
  failed_save(f, h);
  const std::string alias = "ro:/system.sav";
  const uint64_t there_too = f.put(1600, alias.c_str(), alias.size() + 1);
  CHECK(f.call(H_remove, {there_too}) != 0);
  f.close(h);
  CHECK((rd(f.c / "system.sav") == old));
  __atomic_store_n(&test_save_locks, 0, __ATOMIC_SEQ_CST);
  CHECK(f.call(H_remove, {there_too}) == 0);
  CHECK(__atomic_load_n(&test_save_locks, __ATOMIC_SEQ_CST) > 0);   // (locked with no file open for writing too: one may be opened meanwhile)

  // (another program put a file there meanwhile: it stays, and so does the copy)
  wr(progress, old);
  h = f.open("slot_44/progress.sav");
  failed_save(f, h);
  wr(f.root / "theirs.sav", "theirs");
  fs::rename(f.root / "theirs.sav", progress);
  f.close(h);
  CHECK(rd(progress) == "theirs");
  CHECK((rd(f.root / "save-work" / (std::string(UID) + ".slot_44-progress.sav.0.kept")) == old));
  f.unmount();
}

TEST_CASE("an earlier save that can't be put back stays in save-work") {
  const std::string old(4096, 'o');
  Fs f = in_place("in-place-not-put-back", old);
  const std::string name = std::string(UID) + ".slot_44-caption.sav.";   // (the copy says which file it is of)
  const fs::path earlier = f.root / "save-work" / (name + "0.kept"), copy = f.root / "save-work" / (name + "1.kept");
  wr(earlier, "an earlier run's");   // (never written over, put back or removed)
  auto h = f.open("slot_44/caption.sav");
  failed_save(f, h);
  limited(16, [&] {   // (through a link a rename can't put it back)
    f.close(h);
    CHECK((rd(f.root / "outside.sav") != old));
    h = f.open("slot_44/caption.sav");   // (the game's next try: nothing is changed before the copy is back)
    CHECK(f.call(H_resize, {h, 0}) == ERROR);
    CHECK(f.write(h, "N") == ERROR);
    f.close(h);
    return 0;
  });
  CHECK((rd(copy) == old));
  h = f.open("slot_44/caption.sav", 1);   // (room again: back before anything reads the file)
  CHECK((f.read(h, old.size()) == old));
  f.close(h);
  CHECK((rd(f.root / "outside.sav") == old));
  CHECK_FALSE(there(copy));
  CHECK(rd(earlier) == "an earlier run's");
  f.unmount();
}

TEST_CASE("an in-place linked mutation discards the pair at its physical destination") {
  Fs f = fresh("in-place-linked-mutations");
  fs::create_directories(f.c / "slot_42");
  wr(f.c / "slot_42/progress.sav", "old");
  wr(f.c / "slot_42/caption.sav", "old");
  fs::create_directory_symlink(f.c / "slot_42", f.c / "slot_43");
  fs::create_directory_symlink(f.c / "slot_42", f.c / "alias");
  f.mount();
  CHECK(f.said("using the committed folder") > 0);
  char uid[33];
  CHECK((hos_fs_save_user(uid, sizeof uid) && std::string(uid) == UID));
  for (const char* method : {"open", "in flight", "rename", "delete"}) {
    CAPTURE(method);
    uint64_t h = 0;
    if (!strcmp(method, "in flight")) h = f.open("alias/caption.sav");
    const auto before = saves().second;
    for (const char* file : {"slot_42/progress.sav", "slot_42/caption.sav"}) {
      const auto regular = f.open(file);
      CHECK(f.write(regular, "regular") == 0);
      f.close(regular);
    }
    const auto write = saves().first;
    if (!strcmp(method, "open")) h = f.open("slot_43/caption.sav");
    if (h) {
      CHECK(f.write(h, "linked") == 0);
      f.close(h);
    } else if (!strcmp(method, "rename")) {
      wr(f.c / "replacement", "linked");
      CHECK(f.call(H_rename, {f.path("replacement"), f.path("alias/caption.sav", 512)}) == 0);
    } else {
      CHECK(f.call(H_remove, {f.path("alias/caption.sav")}) == 0);
      wr(f.c / "slot_42/caption.sav", "linked");
    }
    CHECK(rd(f.c / "slot_42/caption.sav").starts_with("linked"));
    CHECK(f.commit() == 0);
    CHECK(saves().second == before);
    REQUIRE_FALSE(write_notes.empty());
    CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_DISCARDED, write, 42));
  }
  for (const char* file : {"slot_42/caption.sav", "slot_42/progress.sav"}) {
    const auto h = f.open(file);
    CHECK(f.write(h, "fresh") == 0);
    f.close(h);
  }
  const auto fresh_write = saves().first;
  CHECK(f.commit() == 0);
  CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_PUBLISHED, fresh_write, 42));
  f.unmount();
}

TEST_CASE("in-place progress and caption files cannot share a hard link") {
  Fs f = fresh("in-place-hard-link");
  fs::create_directories(f.c / "slot_48");
  wr(f.c / "slot_48/progress.sav", "old");
  std::error_code ec;
  fs::create_hard_link(f.c / "slot_48/progress.sav", f.c / "slot_48/caption.sav", ec);
  if (ec) return;   // (no hard links on this file system)
  fs::create_directory_symlink(f.c / "slot_48", f.c / "force-fallback");
  f.mount();
  CHECK(f.said("using the committed folder") > 0);
  const auto before = saves().second;
  for (const char* file : {"slot_48/progress.sav", "slot_48/caption.sav"}) {
    const auto h = f.open(file);
    CHECK(f.write(h, "linked") == 0);
    f.close(h);
  }
  const auto write = saves().first;
  CHECK(f.commit() == 0);
  CHECK(saves().second == before);
  CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_DISCARDED, write, 48));
  f.unmount();
}

TEST_CASE("a failed FlushFileBuffers leaves the pair unconfirmed") {
  for (const bool direct : {false, true}) {
    CAPTURE(direct);
    Fs f = fresh(direct ? "direct-flush-failed" : "staged-flush-failed");
    if (direct) fs::create_directory_symlink(f.c, f.c / "force-fallback");
    f.mount();
    const auto before = saves().second;
    for (const char* file : {"slot_49/progress.sav", "slot_49/caption.sav"}) {
      f.create(file);
      const auto h = f.open(file);
      CHECK(f.write(h, "data") == 0);
      if (strstr(file, "caption.sav")) {
        test_fail_flush = 1;
        f.call(H_flush, {h});
        CHECK(test_fail_flush == 0);
      }
      f.close(h);
    }
    const auto write = saves().first;
    CHECK(f.commit() == 0);
    CHECK(saves().second == before);
    CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_DISCARDED, write, 49));
    f.unmount();
  }
}

TEST_CASE("a writable mount still tracks in-place saves after a read-only mount of the same account") {
  Fs f = fresh("readonly-before-writable");
  const auto alias = f.put(4096, "alias", 6);
  CHECK(f.call(H_readonly, {alias, 0, 128}) == 0);
  f.mount();
  CHECK_FALSE(there(f.w));
  char active_user[33];
  CHECK((hos_fs_save_user(active_user, sizeof active_user) && std::string(active_user) == UID));
  f.create("slot_61/progress.sav");
  f.create("slot_61/caption.sav");
  const auto write = [&] {
    for (const char* file : {"slot_61/progress.sav", "slot_61/caption.sav"}) {
      auto h = f.open(file);
      CHECK(f.write(h, "direct") == 0);
      f.close(h);
    }
    return saves().first;
  };
  const auto first = write();
  CHECK(f.commit() == 0);
  CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_PUBLISHED, first, 61));

  const auto second = write();
  const auto mount = hos_fs_save_mount();
  const char path[] = "alias:/slot_61/progress.sav";
  CHECK(f.call(H_open, {1024, f.put(256, path, sizeof path), 3}) == 0);
  uint64_t h;
  memcpy(&h, test_guest + 1024, sizeof h);
  CHECK(f.write(h, "aliased") == 0);
  f.close(h);
  CHECK(f.commit() == 0);
  CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_DISCARDED, second, 61));
  const auto discarded = write_events.at({second, GAME_SAVE_WRITE_DISCARDED});
  CHECK(discarded.mount == mount);
  CHECK(discarded.at_ns >= write_events.at({second, GAME_SAVE_WRITE_STAGED}).at_ns);
  CHECK(saves().second == first);
  const auto third = write();
  CHECK(f.commit() == 0);
  CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_PUBLISHED, third, 61));
  f.unmount();
  f.call(H_unmount, {alias});
  char user[33], root[1024];
  CHECK((hos_fs_save_user(user, sizeof user) && std::string(user) == UID));
  CHECK(hos_fs_save_mount() == mount);
  const int have_root = hos_fs_save_root(root, sizeof root);
  if (have_root) hos_fs_save_end();
  CHECK(have_root == 0);
}

TEST_CASE("an active in-place save reports slot creation, reading and deletion") {
  Fs f = fresh("direct-slot-notes");
  const auto alias = f.put(4096, "alias", 6);
  CHECK(f.call(H_readonly, {alias, 0, 128}) == 0);
  f.mount();
  REQUIRE_FALSE(there(f.w));
  const auto mount = hos_fs_save_mount();
  REQUIRE(mount != 0);

  file_notes.clear();
  CHECK(f.call(H_mkdir, {f.path("slot_62")}) == 0);
  f.create("slot_62/progress.sav");
  f.close(f.open("slot_62/progress.sav", 1));
  const char alias_path[] = "alias:/slot_62/progress.sav";
  REQUIRE(f.call(H_open, {1024, f.put(256, alias_path, sizeof alias_path), 1}) == 0);
  uint64_t handle;
  memcpy(&handle, test_guest + 1024, sizeof handle);
  f.close(handle);
  fs::create_directory_symlink(f.c / "slot_62", f.c / "slot_63");
  f.close(f.open("slot_63/progress.sav", 1));
  CHECK(f.call(H_rmtree, {f.path("slot_63")}) == 0);
  CHECK(there(f.c / "slot_62/progress.sav"));
  fs::create_directories(f.c / "slot_64");
  fs::create_hard_link(f.c / "slot_62/progress.sav", f.c / "slot_64/progress.sav");
  f.close(f.open("slot_64/progress.sav", 1));
  CHECK(f.call(H_rmtree, {f.path("slot_62")}) == 0);
  CHECK(f.call(H_rmtree, {f.path("slot_62")}) == 0);
  CHECK(file_notes == std::vector<FileNote>{{3, "slot_62", mount}, {1, "slot_62/progress.sav", mount},
                                            {5, "slot_63/progress.sav", mount}, {5, "slot_64/progress.sav", mount},
                                            {4, "slot_62", mount}});

  const auto relocated = f.root / "relocated";
  fs::rename(f.c, relocated);
  fs::create_directory_symlink(relocated, f.c);
  char user[33];
  CHECK(hos_fs_save_user(user, sizeof user) == 0);
  file_notes.clear();
  CHECK(f.call(H_mkdir, {f.path("slot_65")}) == 0);
  CHECK(file_notes.empty());
  mount_notes.clear();
  f.mount();
  CHECK(hos_fs_save_mount() > mount);
  CHECK(mount_notes == std::vector<MountNote>{{hos_fs_save_mount(), "", write_notes.size()}});
  f.unmount();
  f.call(H_unmount, {alias});
}

TEST_CASE("a linked save folder reports a known staged load and an unknown in-place load") {
  Fs staged = fresh("linked-staged-load");
  fs::remove(staged.c);
  const auto staged_target = staged.root / "save-target";
  fs::create_directories(staged_target / "slot_31");
  wr(staged_target / "slot_31/progress.sav", "progress");
  fs::create_directory_symlink(staged_target, staged.c);
  staged.mount();
  REQUIRE(there(staged.w));
  char uid[33];
  CHECK((hos_fs_save_user(uid, sizeof uid) && std::string(uid) == UID));
  staged.replace("slot_31/progress.sav", "updated!");
  staged.replace("slot_31/caption.sav", "preview");
  REQUIRE(staged.commit() == 0);
  staged.unmount();
  staged.mount();
  const auto staged_mount = hos_fs_save_mount();
  CHECK((hos_fs_save_user(uid, sizeof uid) && std::string(uid) == UID));
  CHECK(staged.said("mod save data") == 0);
  file_notes.clear();
  const auto progress = staged.open("slot_31/progress.sav", 1);
  CHECK(staged.read(progress, 8) == "updated!");
  staged.close(progress);
  CHECK(file_notes == std::vector<FileNote>{{1, "slot_31/progress.sav", staged_mount}});
  staged.unmount();

  Fs direct = fresh("linked-direct-load");
  fs::remove(direct.c);
  const auto direct_target = direct.root / "save-target";
  fs::create_directories(direct_target / "slot_32");
  wr(direct_target / "slot_32/progress.sav", "progress");
  fs::create_directory_symlink(direct_target, direct.c);
  const auto alias = direct.put(4096, "alias", 6);
  REQUIRE(direct.call(H_readonly, {alias, 0, 128}) == 0);
  direct.mount();
  REQUIRE_FALSE(there(direct.w));
  CHECK(direct.said("mod save data") > 0);
  CHECK(hos_fs_save_user(uid, sizeof uid) == 0);
  const auto direct_mount = hos_fs_save_mount();
  file_notes.clear();
  direct.close(direct.open("slot_32/progress.sav", 1));
  CHECK(file_notes == std::vector<FileNote>{{5, "slot_32/progress.sav", direct_mount}});
  direct.unmount();
  direct.call(H_unmount, {alias});
}

TEST_CASE("a staged slot deletion reaches storage once its Commit succeeds") {
  Fs f = fresh("staged-slot-delete");
  fs::create_directories(f.c / "slot_66");
  wr(f.c / "slot_66/progress.sav", "retained until Commit");
  f.mount();
  const auto mount = hos_fs_save_mount();
  file_notes.clear();

  REQUIRE(f.call(H_rmtree, {f.path("slot_66")}) == 0);
  CHECK(there(f.c / "slot_66"));
  CHECK_FALSE(there(f.w / "slot_66"));
  CHECK(file_notes.empty());

  test_fail_journal_delete = 1;
  const auto failed = f.commit();
  test_fail_journal_delete = 0;
  CHECK(failed == ERROR);
  CHECK_FALSE(there(f.c / "slot_66"));
  CHECK(there(f.j));
  CHECK(file_notes.empty());

  CHECK(f.commit() == 0);
  CHECK_FALSE(there(f.j));
  CHECK(file_notes == std::vector<FileNote>{{4, "slot_66", mount}});
  CHECK(f.commit() == 0);
  CHECK(file_notes == std::vector<FileNote>{{4, "slot_66", mount}});
  f.unmount();
}

TEST_CASE("a live older name starts a write for its own generation and the active account mount") {
  Fs f = fresh("older-name-write");
  f.mount();
  f.create("slot_67/progress.sav");
  f.create("slot_67/caption.sav");
  const auto older_mount = hos_fs_save_mount();
  const auto alias = f.put(4096, "second", 7);
  REQUIRE(f.call(H_mount, {alias, 128}) == 0);
  const auto active_mount = hos_fs_save_mount();
  REQUIRE(active_mount > older_mount);
  file_notes.clear();
  f.close(f.open("slot_67/progress.sav", 1));
  CHECK(file_notes == std::vector<FileNote>{{1, "slot_67/progress.sav", active_mount}});

  started_notes.clear();
  f.replace("slot_67/progress.sav", "progress");
  f.replace("slot_67/caption.sav", "caption");
  const auto write = saves().first;
  CHECK(started_notes == std::vector<StartedNote>{{write, 67, older_mount, active_mount}});
  CHECK(f.commit() == 0);
  CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_PUBLISHED, write, 67));
  CHECK(write_events.at({write, GAME_SAVE_WRITE_PUBLISHED}).mount == older_mount);
  f.call(H_unmount, {alias});

  // Closing the newer name leaves the original one usable for the same account.
  file_notes.clear();
  f.close(f.open("slot_67/progress.sav", 1));
  CHECK(file_notes == std::vector<FileNote>{{1, "slot_67/progress.sav", active_mount}});
  started_notes.clear();
  f.replace("slot_67/progress.sav", "again");
  f.replace("slot_67/caption.sav", "again");
  CHECK(started_notes == std::vector<StartedNote>{{saves().first, 67, older_mount, active_mount}});
  CHECK(f.commit() == 0);
  file_notes.clear();
  REQUIRE(f.call(H_rmtree, {f.path("slot_67")}) == 0);
  REQUIRE(f.commit() == 0);
  CHECK(file_notes == std::vector<FileNote>{{4, "slot_67", active_mount}});
  f.unmount();
}

TEST_CASE("committing a staged deletion through an older alias reaches the active mount of the same account") {
  for (const bool same_account : {true, false}) {
    CAPTURE(same_account);
    Fs f = fresh(same_account ? "delete-commit-shared-work" : "delete-commit-inactive-account");
    fs::create_directories(f.c / "slot_66");
    wr(f.c / "slot_66/progress.sav", "old progress");
    f.mount();
    const auto original_mount = hos_fs_save_mount();
    const auto alias = f.put(4096, "second", 7);
    test_guest[128] = same_account ? 1 : 2;
    const auto mounted = f.call(H_mount, {alias, 128});
    test_guest[128] = 1;
    REQUIRE(mounted == 0);
    const auto active_mount = hos_fs_save_mount();
    CHECK(active_mount > original_mount);
    file_notes.clear();
    deleted_slot_notes.clear();

    f.close(f.open("slot_66/progress.sav", 1));
    const std::vector<FileNote> reads = same_account ? std::vector<FileNote>{{1, "slot_66/progress.sav", active_mount}}
                                                    : std::vector<FileNote>{};
    CHECK(file_notes == reads);
    file_notes.clear();

    const char* path = same_account ? "second:/slot_66" : "save:/slot_66";
    REQUIRE(f.call(H_rmtree, {f.put(256, path, strlen(path) + 1)}) == 0);
    CHECK(file_notes.empty());
    CHECK(f.commit() == 0);
    CHECK_FALSE(there(f.c / "slot_66"));
    CHECK(f.commit() == 0);
    const std::vector<FileNote> expected = same_account ? std::vector<FileNote>{{4, "slot_66", active_mount}}
                                                       : std::vector<FileNote>{};
    CHECK(file_notes == expected);
    const std::vector<DeletedSlotNote> deleted = same_account ? std::vector<DeletedSlotNote>{}
                                                            : std::vector<DeletedSlotNote>{{UID, 66, original_mount}};
    CHECK(deleted_slot_notes == deleted);
    f.call(H_unmount, {alias});
    f.unmount();
  }
}

TEST_CASE("a staged slot that survives Commit or unmount keeps its storage") {
  Fs f = fresh("preserved-staged-slot");
  for (const char* slot : {"slot_67", "slot_68", "slot_69"}) {
    fs::create_directories(f.c / slot);
    wr(f.c / slot / "progress.sav", "old progress");
  }
  f.mount();
  const auto mount = hos_fs_save_mount();
  file_notes.clear();

  REQUIRE(f.call(H_rmtree, {f.path("slot_67")}) == 0);
  REQUIRE(f.call(H_mkdir, {f.path("slot_67")}) == 0);
  f.replace("slot_67/progress.sav", "replacement");

  REQUIRE(f.call(H_rmtree, {f.path("slot_68")}) == 0);
  wr(f.c / "slot_68/kept.sav", "file outside the work copy");

  REQUIRE(f.call(H_mkdir, {f.path("slot_70")}) == 0);
  REQUIRE(f.call(H_rmtree, {f.path("slot_70")}) == 0);

  CHECK(f.commit() == 0);
  CHECK(rd(f.c / "slot_67/progress.sav") == "replacement");
  CHECK(there(f.c / "slot_68/kept.sav"));
  CHECK_FALSE(there(f.c / "slot_70"));
  CHECK(file_notes == std::vector<FileNote>{{3, "slot_67", mount}, {3, "slot_70", mount}});

  file_notes.clear();
  REQUIRE(f.call(H_rmtree, {f.path("slot_69")}) == 0);
  f.unmount();
  f.mount();
  CHECK(there(f.c / "slot_69/progress.sav"));
  CHECK(there(f.w / "slot_69/progress.sav"));
  CHECK(f.commit() == 0);
  CHECK(file_notes.empty());
  f.unmount();
}

TEST_CASE("a read-only mount of another account preserves the active user") {
  Fs f = fresh("other-readonly-account");
  mount_notes.clear();
  write_notes.clear();
  f.mount();
  const auto mount = hos_fs_save_mount();
  f.replace("slot_65/progress.sav", "progress");
  f.replace("slot_65/caption.sav", "caption");
  CHECK(f.commit() == 0);
  REQUIRE(write_notes.size() == 3);
  CHECK(std::get<0>(write_notes.back()) == GAME_SAVE_WRITE_PUBLISHED);
  const auto alias = f.put(4096, "alias", 6);
  test_guest[128] = 2;
  CHECK(f.call(H_readonly, {alias, 0, 128}) == 0);
  char user[33];
  CHECK((hos_fs_save_user(user, sizeof user) && std::string(user) == UID));
  CHECK(hos_fs_save_mount() == mount);
  CHECK(mount_notes == std::vector<MountNote>{{mount, UID, 0}});
  f.mount();
  test_guest[128] = 1;
  const auto other_mount = hos_fs_save_mount();
  CHECK(other_mount > mount);
  CHECK(mount_notes == std::vector<MountNote>{{mount, UID, 0},
      {other_mount, "00000000000000000000000000000002", 3}});
  f.call(H_unmount, {alias});
  f.unmount();
}

TEST_CASE("a read-only mount alone does not establish a staged save root or UID") {
  Fs f = fresh("readonly-only");
  const auto mount = hos_fs_save_mount();
  char initial_user[33] = "", initial_root[1024] = "";
  const int had_user = hos_fs_save_user(initial_user, sizeof initial_user);
  const int had_root = hos_fs_save_root(initial_root, sizeof initial_root);
  if (had_root) hos_fs_save_end();
  CHECK(f.call(H_readonly, {64, 0, 128}) == 0);
  f.unmount();
  char user[33] = "", root[1024] = "";
  CHECK(hos_fs_save_mount() == mount);
  CHECK(hos_fs_save_user(user, sizeof user) == had_user);
  CHECK(std::string(user) == initial_user);
  const int have_root = hos_fs_save_root(root, sizeof root);
  if (have_root) hos_fs_save_end();
  CHECK(have_root == had_root);
  CHECK(std::string(root) == initial_root);
}

TEST_CASE("a read-only alias does not send a live staged save's next writable mount in place") {
  Fs f = fresh("staged-before-readonly");
  f.mount();
  f.replace("slot_63/progress.sav", "progress");
  f.replace("slot_63/caption.sav", "caption");
  const auto write = saves().first;
  const auto read_alias = f.put(4096, "read", 5), write_alias = f.put(4112, "write", 6);
  CHECK(f.call(H_readonly, {read_alias, 0, 128}) == 0);
  CHECK(f.call(H_mount, {write_alias, 128}) == 0);
  const char marker_path[] = "write:/work-only";
  CHECK(f.call(H_create, {f.put(256, marker_path, sizeof marker_path), 0}) == 0);
  CHECK(there(f.w / "work-only"));
  CHECK_FALSE(there(f.c / "work-only"));
  CHECK(f.call(H_commit, {read_alias}) == 0);
  CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_STAGED, write, 63));
  CHECK(f.commit() == 0);
  CHECK(write_notes.back() == WriteNote(GAME_SAVE_WRITE_PUBLISHED, write, 63));
  f.call(H_unmount, {write_alias});
  f.call(H_unmount, {read_alias});
  f.unmount();
}

TEST_CASE("ownership unavailable: the mount refused, recovery files untouched") {
  Fs f = fresh("ownership-unavailable");
  wr(f.c / "option.sav", "committed");
  fs::create_directories(f.w);
  wr(f.w / "option.sav", "work");
  fs::create_directory(f.root / "save-work" / (std::string(UID) + ".lock"));
  wr(f.j, "R option.sav\nE\n");
  wr(f.c / "0.longshot-new", "pending");
  const auto before = stamps(f.root, true);
  const auto mount = hos_fs_save_mount();
  const auto mount_note_count = mount_notes.size();
  CHECK(f.call(H_mount, {64, 128}) != 0);
  CHECK(hos_fs_save_mount() == mount);
  CHECK(mount_notes.size() == mount_note_count);
  CHECK(f.said("journal recovery must finish before mounting") > 0);
  CHECK(f.said("another running copy") == 0);
  CHECK(stamps(f.root, true) == before);
  CHECK(rd(f.c / "0.longshot-new") == "pending");
}

TEST_CASE("type changes, an open writer refusing Commit, and a replay after a refused rename") {
  Fs f = fresh("extra");
  fs::create_directories(f.c / "folder");
  wr(f.c / "folder/old", "old");
  wr(f.c / "file", "file");
  f.mount();
  CHECK(f.call(H_rmtree, {f.path("folder")}) == 0);
  f.replace("folder", "now a file");
  CHECK(f.call(H_remove, {f.path("file")}) == 0);
  CHECK(f.call(H_mkdir, {f.path("file")}) == 0);
  f.replace("file/child", "now a folder");
  CHECK(f.commit() == 0);
  CHECK(rd(f.c / "folder") == "now a file");
  CHECK(rd(f.c / "file/child") == "now a folder");
  const uint64_t h = f.open("folder");
  CHECK(f.commit() == ERROR);
  f.close(h);
  f.replace("folder", "retry");
  test_fail_renames = 100;
  CHECK(f.commit() == ERROR);
  CHECK(there(f.j));
  test_fail_renames = 0;
  CHECK(f.commit() == 0);
  CHECK(rd(f.c / "folder") == "retry");
  f.clean();
  f.unmount();
}

TEST_CASE("only the game's deletions removed: children from outside survive, or block a type change") {
  Fs f = fresh("outside-children");
  fs::create_directories(f.c / "removed/inner");
  fs::create_directories(f.c / "replaced");
  wr(f.c / "removed/inner/old", "old");
  wr(f.c / "replaced/old", "old");
  f.mount();
  CHECK(f.call(H_rmtree, {f.path("removed")}) == 0);
  CHECK(f.call(H_rmtree, {f.path("replaced")}) == 0);
  f.replace("replaced", "file");
  wr(f.c / "removed/inner/outside", "keep nested");
  wr(f.c / "replaced/outside", "keep");
  CHECK(f.commit() == ERROR);
  CHECK(there(f.j));
  CHECK_FALSE(there(f.c / "removed/inner/old"));
  CHECK(rd(f.c / "removed/inner/outside") == "keep nested");
  CHECK(rd(f.c / "replaced/outside") == "keep");
  wr(f.c / "removed/late", "keep late");   // (a child after the journal's promise survives its replay too)
  fs::remove(f.c / "replaced/outside");
  CHECK(f.commit() == 0);
  CHECK(rd(f.c / "replaced") == "file");
  CHECK(rd(f.c / "removed/late") == "keep late");
  CHECK(rd(f.c / "removed/inner/outside") == "keep nested");
  f.clean();
  f.unmount();
}

TEST_CASE("a shared mount, and a failed write's restoration retried") {
  Fs f = fresh("retry-and-shared");
  wr(f.c / "option.sav", "old");
  f.mount();
  f.replace("option.sav", "work");
  f.put(4096, "alias", 6);
  CHECK(f.call(H_mount, {4096, 128}) == 0);
  CHECK(rd(f.w / "option.sav") == "work");
  CHECK(f.call(H_commit, {4096}) == 0);
  CHECK(rd(f.c / "option.sav") == "work");
  f.call(H_unmount, {4096});
  const uint64_t h = f.open("option.sav");
  CHECK(limited(2, [&] { return f.write(h, "bad bytes"); }) == ERROR);
  limited(2, [&] { return f.close(h), 0; });   // (the restoration fails too: no room)
  CHECK(rd(f.c / "option.sav") == "work");
  CHECK(limited(2, [&] { return f.commit(); }) == ERROR);
  CHECK(rd(f.c / "option.sav") == "work");
  CHECK(f.commit() == 0);
  CHECK(rd(f.w / "option.sav") == "work");
  f.unmount();
}

TEST_CASE("a refused resize, and names the game cannot address, are kept out of the commit") {
  Fs f = fresh("bad-resize");
  wr(f.c / "option.sav", "old tail");
  f.mount();
  const uint64_t h = f.open("option.sav");
  CHECK(f.call(H_resize, {h, ALL}) == ERROR);
  CHECK(f.write(h, "new") == 0);
  f.close(h);
  CHECK(f.commit() == 0);
  CHECK(rd(f.c / "option.sav") == "old tail");
  f.unmount();
  Fs u = fresh("unaddressable");
  wr(u.c / "what?", "keep");
  wr(u.c / "a:b", "keep too");
  wr(u.c / "backup.longshot-new", "backup");
  u.mount();
  u.replace("option.sav", "new");
  CHECK(u.commit() == 0);
  CHECK(rd(u.c / "what?") == "keep");
  CHECK(rd(u.c / "a:b") == "keep too");
  CHECK(rd(u.c / "backup.longshot-new") == "backup");
  u.unmount();
}

TEST_CASE("a staging file left behind by an earlier run does not fail the Commit") {
  Fs f = fresh("stale-stage");
  wr(f.c / "option.sav", "old");
  wr(f.c / "0.longshot-new", "left behind");   // (no journal: an earlier run died or was cut after staging)
  f.mount();
  f.replace("option.sav", "new");
  CHECK(f.commit() == 0);
  CHECK(rd(f.c / "option.sav") == "new");
  CHECK_FALSE(there(f.j));
  f.unmount();
}

TEST_CASE("a staging name that is a hard link to another save file leaves that file intact") {
  Fs f = fresh("stale-stage-link");
  wr(f.c / "option.sav", "old");
  wr(f.c / "other.sav", "other save, kept whole");
  std::error_code ec;
  fs::create_hard_link(f.c / "other.sav", f.c / "0.longshot-new", ec);
  if (ec) return;   // (no hard links on this file system)
  f.mount();
  f.replace("option.sav", "new");
  CHECK(f.commit() == 0);
  CHECK(rd(f.c / "option.sav") == "new");
  CHECK(rd(f.c / "other.sav") == "other save, kept whole");
  f.unmount();
}

TEST_CASE("a folder with contents at a staging name is never deleted") {
  Fs f = fresh("stale-stage-dir");
  wr(f.c / "option.sav", "old");
  fs::create_directories(f.c / "0.longshot-new");
  wr(f.c / "0.longshot-new/keep", "inside the folder");
  f.mount();
  f.replace("option.sav", "new");
  (void)f.commit();   // (may fail; what matters is that nothing inside the folder is lost)
  CHECK(rd(f.c / "0.longshot-new/keep") == "inside the folder");
  CHECK(rd(f.c / "option.sav") == "old");
  f.unmount();
}

TEST_CASE("a replay that fails refuses the mount and keeps the journal until recovery") {
  for (const std::string retire : {"move", "delete", "refuse"}) {
    CAPTURE(retire);
    Fs f = fresh("failed-replay-" + retire);
    wr(f.c / "option.sav", "old");
    f.mount();
    f.replace("option.sav", "unfinished");
    test_fail_renames = 1000;
    CHECK(f.commit() == ERROR);
    CHECK(f.commit() == ERROR);   // (Commit keeps a journal it cannot replay)
    CHECK(there(f.j));
    f.unmount();
    if (retire == "move") wr(fs::path(f.j.string() + ".failed"), "older failure");
    test_fail_journal_move = retire != "move";
    test_fail_journal_delete = retire == "refuse";
    CHECK(f.call(H_mount, {64, 128}) != 0);
    CHECK(there(f.j));
    bool staged = false;
    for (auto& e : fs::directory_iterator(f.c)) staged |= e.path().extension() == ".longshot-new";
    CHECK(staged);   // (the journal's staged files kept)
    test_fail_journal_move = test_fail_journal_delete = test_fail_renames = 0;
    f.mount();
    CHECK(rd(f.c / "option.sav") == "unfinished");
    f.clean();
    f.unmount();
  }
}

TEST_CASE("a file or folder gone from the work copy: C kept, said once, dropped; other files published") {
  Fs f = fresh("missing-notes");
  fs::create_directories(f.c / "directory");
  wr(f.c / "file", "committed file");
  wr(f.c / "directory/kept", "committed child");
  f.mount();
  f.replace("healthy", std::string(4096, 'N'));
  f.close(f.open("file"));
  fs::remove(f.w / "file");
  fs::remove_all(f.w / "directory");
  CHECK(f.call(H_mkdir, {f.path("directory")}) == 0);
  fs::remove(f.w / "directory");
  CHECK(limited(16, [&] { return f.commit(); }) == ERROR);
  for (const char* rel : {"file", "directory"})
    CHECK(f.said(std::string("fs: save: ") + rel + " is gone from the work folder; the committed file is kept") == 1);
  wr(f.w / "file", "outside file");   // (dropped notes stay dropped, whatever an outside writer brings back)
  wr(f.w / "directory", "outside replacement");
  CHECK(f.commit() == 0);
  CHECK(rd(f.c / "file") == "committed file");
  CHECK(rd(f.c / "directory/kept") == "committed child");
  CHECK(rd(f.c / "healthy") == std::string(4096, 'N'));
  CHECK(f.said("is gone from the work folder;") == 2);
  f.clean();
  f.unmount();
}

TEST_CASE("a CreateFile whose room fails is refused and gone from W; a short journal write leaves C, retried") {
  Fs f = fresh("create-full");
  f.mount();
  CHECK(limited(8, [&] { return f.call(H_create, {f.path("too-big"), 4096}); }) == ERROR);
  CHECK_FALSE(there(f.w / "too-big"));
  CHECK_FALSE(there(f.c / "too-big"));
  CHECK(f.commit() == 0);
  f.clean();
  f.unmount();
  Fs g = fresh("journal-full");
  const std::string name(80, 'a');
  wr(g.c / "option.sav", "old");
  g.mount();
  g.replace(name, "x");
  CHECK(limited(16, [&] { return g.commit(); }) == ERROR);
  CHECK(rd(g.c / "option.sav") == "old");
  CHECK_FALSE(there(g.c / name));
  g.clean();
  CHECK(g.commit() == 0);
  CHECK(rd(g.c / name) == "x");
  g.clean();
  g.unmount();
}

TEST_CASE("links: C itself may be a link; links in C or W never let a write escape") {
  Fs f = fresh("linked-root");
  fs::remove(f.c);
  const fs::path target = f.root / "kept-save";
  fs::create_directories(target);
  fs::create_directory_symlink(target, f.c);
  wr(target / "option.sav", "old");
  f.mount();
  f.replace("option.sav", "new");
  CHECK(f.commit() == 0);
  CHECK(fs::is_symlink(f.c));
  CHECK(rd(target / "option.sav") == "new");
  f.unmount();

  Fs l = fresh("links");
  const fs::path outside = l.root / "outside";
  fs::create_directories(outside);
  wr(outside / "keep", "outside");
  fs::create_directory_symlink(outside, l.c / "link");
  fs::create_symlink(outside / "keep", l.c / "file-link");
  l.mount();
  CHECK_FALSE(there(l.w));
  CHECK(l.said("using the committed folder") > 0);
  const uint64_t h = l.open("file-link", 1);
  CHECK(l.read(h, 7) == "outside");
  l.close(h);
  l.unmount();

  Fs w = fresh("work-links");
  w.mount();
  fs::create_directory_symlink(outside, w.w / "bad");
  CHECK(w.call(H_create, {w.path("bad/escaped"), 1}) != 0);
  fs::create_symlink(outside / "missing", w.w / "dangling");
  CHECK(w.call(H_create, {w.path("dangling"), 1}) != 0);
  CHECK_FALSE(there(outside / "missing"));
  w.create("safe");
  CHECK(w.commit() == 0);
  CHECK(rd(outside / "keep") == "outside");
  w.unmount();

  Fs r = fresh("replaced-work-root");
  wr(r.c / "option.sav", "old");
  const fs::path out2 = r.root / "outside";
  fs::create_directories(out2);
  r.mount();
  const fs::path kept = r.w.parent_path() / "kept-work";
  fs::rename(r.w, kept);
  CHECK(r.call(H_create, {r.path("escaped"), 1}) != 0);
  CHECK(r.commit() == ERROR);   // (a missing W root is no list of deletions)
  fs::create_directory_symlink(out2, r.w);
  CHECK(r.call(H_create, {r.path("escaped"), 1}) != 0);
  CHECK(r.commit() == ERROR);
  CHECK_FALSE(there(out2 / "escaped"));
  CHECK(rd(r.c / "option.sav") == "old");
  fs::remove(r.w);
  fs::rename(kept, r.w);
  r.unmount();
}

// (by the order of events, no wall time: the work, run while save_lock is held, asks for it, then release() lets it go
// and only after that does the work get it. The wait for the ask is bounded only for a broken build, which never asks)
template <class F, class R> static bool waits_for_save_lock(F work, R release) {
  __atomic_store_n(&test_save_lock_asked, 0, __ATOMIC_SEQ_CST);
  __atomic_store_n(&test_save_lock_got, 0, __ATOMIC_SEQ_CST);
  std::thread t(work);
  for (int i = 0; i < 20000 && !__atomic_load_n(&test_save_lock_asked, __ATOMIC_SEQ_CST); i++)
    std::this_thread::sleep_for(std::chrono::milliseconds(1));
  const int released = test_save_lock_event();
  release();
  t.join();
  const int asked = __atomic_load_n(&test_save_lock_asked, __ATOMIC_SEQ_CST), got = __atomic_load_n(&test_save_lock_got, __ATOMIC_SEQ_CST);
  CAPTURE(asked);
  CAPTURE(released);
  CAPTURE(got);
  return asked && asked < released && released < got;
}

TEST_CASE("a staged read, and a Commit, wait while save_lock is held; the bridge's listing refuses a pending journal") {
  Fs f = fresh("read-lock");
  wr(f.c / "option.sav", "old");
  f.mount();
  const uint64_t h = f.open("option.sav", 1);
  std::atomic<bool> done{false};
  uint64_t result = 1;
  test_hold_save_lock();
  CHECK(waits_for_save_lock([&] { result = f.call(H_read, {h, 0, 8192, 3}), done = true; }, [] { test_release_save_lock(); }));
  CHECK((done && result == 0));
  CHECK(std::string((char*)test_guest + 8192, 3) == "old");
  f.close(h);
  f.unmount();

  Fs b = fresh("bridge-lock");
  wr(b.c / "option.sav", "old");
  b.mount();
  b.replace("option.sav", "new");
  char root[2048];
  REQUIRE(hos_fs_save_root(root, sizeof root) == 1);
  done = false;
  bool old_while_held = false;
  CHECK(waits_for_save_lock([&] { result = b.commit(), done = true; },
                            [&] { old_while_held = rd(b.c / "option.sav") == "old", hos_fs_save_end(); }));
  CHECK(old_while_held);
  CHECK((done && result == 0));
  CHECK(rd(b.c / "option.sav") == "new");
  wr(b.j, "pending");
  CHECK(test_save_lock_free());   // (the bridge's own hold ended with hos_fs_save_end)
  CHECK(hos_fs_save_root(root, sizeof root) == 0);
  CHECK(test_save_lock_free());   // (a refusal holds nothing: cmd_saves calls no hos_fs_save_end after it)
  fs::remove(b.j);
  b.unmount();
}

TEST_CASE("read-only save, cache and temp mounts stay in place, without save_lock") {
  for (const std::string kind : {"readonly", "cache", "temp"}) {
    CAPTURE(kind);
    Fs f = fresh("in-place-" + kind);
    fs::path target = f.c;
    const uint64_t mounted = kind == "readonly" ? f.call(H_readonly, {64, 0, 128}) : kind == "cache" ? f.call(H_cache, {64, 0})
                                                                                                      : f.call(H_temp, {64});
    CHECK(mounted == 0);
    if (kind != "readonly") target = kind == "cache" ? f.root / "cache" / "0" : f.root / "temp";
    __atomic_store_n(&test_save_locks, 0, __ATOMIC_SEQ_CST);
    f.create("plain");
    const uint64_t h = f.open("plain");
    CHECK(f.write(h, "direct") == 0);
    CHECK(f.call(H_resize, {h, 6}) == 0);
    CHECK(f.call(H_flush, {h}) == 0);
    CHECK(f.read(h, 6) == "direct");
    f.close(h);
    CHECK(__atomic_load_n(&test_save_locks, __ATOMIC_SEQ_CST) == 0);
    CHECK(rd(target / "plain") == "direct");
    CHECK(f.commit() == 0);
    CHECK_FALSE(there(f.w));
    f.unmount();
  }
}

// ---- cases that need a process of their own from its start (the save folder is chosen once a run) ----
static int run_case(const char* name) {
  dup2(1, 2);   // (its failures in the output the case reads)
  signal(SIGXFSZ, SIG_IGN);
  int bad = 0;
  if (!strncmp(name, "alone: ", 7)) {
    doctest::Context ctx;
    ctx.addFilter("test-case", name);
    ctx.setOption("no-skip", true);
    ctx.setOption("no-colors", true);
    return ctx.run();
  }
  const std::string n = name, user = getenv("TEST_USER") ? getenv("TEST_USER") : "", dir = getenv("TEST_DIR") ? getenv("TEST_DIR") : "";
  if (n == "close-paired" || n == "close-failed") {
    const bool fail = n == "close-failed";
    Fs f{fs::path(user)};
    EXPECT(f.mount() == 0);
    f.replace("slot_83/progress.sav", "late progress");
    f.replace("slot_83/caption.sav", "late caption");
    uint64_t begun, done;
    int32_t begun_slot, done_slot;
    int64_t done_ns;
    hos_fs_save_progress(&begun, &begun_slot, &done, &done_slot, &done_ns);
    /* Exercise lock ordering without the runtime's three-second wall-clock deadline. */
    test_hold_clock = 1;
    test_pause_publish = 1;
    test_fail_renames = fail ? 100 : 0;
    uint64_t result = ALL;
    std::thread writer([&] { result = f.commit(); });
    test_wait_for_save_pause();
    std::thread release([] {
      std::this_thread::sleep_for(std::chrono::milliseconds(50));
      test_resume_save();
    });
    hos_close_finish();
    writer.join();
    release.join();
    EXPECT(result == (fail ? ERROR : 0));
    std::vector<WriteNote> expected = {{GAME_SAVE_WRITE_STARTED, begun, 83}, {GAME_SAVE_WRITE_STAGED, begun, 83}};
    if (!fail) expected.emplace_back(GAME_SAVE_WRITE_PUBLISHED, begun, 83);
    EXPECT(shutdown_notes == expected);
    EXPECT(shutdown_user == UID);
    fflush(stderr);
    _exit(bad);
  }
  if (n == "close") {   // (a Commit holds save_lock from its start to its end: the close waits for it; none starts after)
    Fs f{fs::path(user)};
    wr(f.c / "option.sav", "old");
    EXPECT(f.mount() == 0);
    f.replace("option.sav", "late");
    std::atomic<bool> held{false}, ended{false};
    std::thread([&] {
      test_hold_save_lock();
      held = true;
      std::this_thread::sleep_for(std::chrono::milliseconds(300));
      ended = true;
      test_release_save_lock();
    }).detach();
    while (!held) std::this_thread::yield();
    hos_close_finish();
    EXPECT(ended);
    std::atomic<bool> late_done{false};
    std::thread([&] { f.commit(), late_done = true; }).detach();
    std::this_thread::sleep_for(std::chrono::milliseconds(300));
    EXPECT(!late_done && rd(f.c / "option.sav") == "old");
    fflush(stderr);
    _exit(bad);   // (the late Commit waits until the process ends, as in the game)
  }
  Fs f{fs::path(user)};
  if (n == "none") {
    EXPECT(hos_save_dir_choose() == 1 && hos_save_dir_source() == nullptr);
    EXPECT(!there(dir));   // (HOS_SAVE_DIR's folder not made)
  } else if (n == "refused") {
    EXPECT(hos_save_dir_choose() == 0);
    const std::string why = hos_save_dir_refused() ? hos_save_dir_refused() : "";
    EXPECT(why.find("the profile's saves folder ") != std::string::npos && why.find("not a whole path") != std::string::npos);
  } else {   // (ok: the saves and their work copies in the profile's saves/, none in the user folder)
    EXPECT(hos_save_dir_choose() == 1);
    EXPECT(hos_save_dir_source() && std::string(hos_save_dir_source()) == "the builder");
    EXPECT(f.mount() == 0);
    f.replace("slot_00/progress.sav", "profile two");
    EXPECT(f.commit() == 0);
    EXPECT(rd(fs::path(dir) / "save" / UID / "slot_00/progress.sav") == "profile two");
    EXPECT(fs::is_directory(fs::path(dir) / "save-work" / UID));
    EXPECT(!there(fs::path(user) / "save" / UID / "slot_00"));
    EXPECT(!there(fs::path(user) / "save-work" / UID));
    const char* other = getenv("HOS_SAVE_DIR");
    EXPECT(!other || !there(other));
    char root[2048];
    EXPECT(hos_fs_save_root(root, sizeof root) == 1);   // (the control bridge's save folder follows)
    hos_fs_save_end();
    std::string got = root;   // (the Win32 layer's separator: the bridge opens it through the same layer)
    for (char& ch : got) ch = ch == '\\' ? '/' : ch;
    if (got != dir + "/save/" + UID) std::fprintf(stderr, "save root %s\n", root);
    EXPECT(got == dir + "/save/" + UID);
    f.unmount();
    char user_id[33];
    EXPECT(hos_fs_save_user(user_id, sizeof user_id) && std::string(user_id) == UID);
  }
  return bad;
}
LS_SELF_MAIN(run_case)

TEST_CASE("the profile's saves folder the builder names, or its refusal; HOS_SAVE_DIR (gone) changes nothing") {
  const fs::path p = base() / "profiles";
  const std::string refused = "the profile's saves folder profile/saves is not a whole path (a folder from the root, as a launcher gives it)";
  struct { const char *want, *saves, *why, *other; } cases[] = {
      {"ok", "two/saves", nullptr, nullptr}, {"ok", "three/saves", nullptr, "elsewhere"},
      {"ok", "four/modpacks/local.test/saves", nullptr, "four/saves"},
      {"none", nullptr, nullptr, "gone"}, {"refused", nullptr, refused.c_str(), nullptr}};
  int i = 0;
  for (auto& k : cases) {
    CAPTURE(i);
    const std::string saves = k.saves ? (p / k.saves).string() : "";
    if (k.saves)
      for (const char* sub : {"save", "save-work", "modstore"}) fs::create_directories(fs::path(saves) / sub);
    const std::string dir = k.saves ? saves : (p / (k.other ? k.other : "profile/saves")).string();
    const std::string user = (base() / ("user-" + std::to_string(i++))).string();
    const std::string other = k.other ? (p / k.other).string() : "";
    ScopedEnv e1("TEST_SAID_saves", k.saves ? saves.c_str() : nullptr), e2("TEST_SAID_saves_refused", k.why),
        e3("HOS_SAVE_DIR", k.other ? other.c_str() : nullptr), e4("LONGSHOT_PROFILE", nullptr),
        e5("TEST_USER", user.c_str()), e6("TEST_DIR", dir.c_str());
    const SelfRun r = run_self(k.want);
    CHECK_MESSAGE(r.status == 0, r.out);
  }
}

TEST_CASE("the close waits for a Commit in progress and lets none start after it") {
  const std::string user = (base() / "close").string();
  ScopedEnv e1("TEST_USER", user.c_str()), e2("HOS_SAVE_DIR", nullptr), e3("LONGSHOT_PROFILE", nullptr);
  const SelfRun r = run_self("close");
  CHECK_MESSAGE(r.status == 0, r.out);
}

TEST_CASE("shutdown sees the final successful publication and leaves a failed Commit unconfirmed") {
  for (const char* name : {"close-paired", "close-failed"}) {
    const std::string user = (base() / name).string();
    ScopedEnv e1("TEST_USER", user.c_str()), e2("TEST_SAID_saves", nullptr), e3("LONGSHOT_PROFILE", nullptr);
    const SelfRun r = run_self(name);
    CHECK_MESSAGE(r.status == 0, r.out);
  }
}

TEST_CASE("a slot check pins the active writable mount and follows the surviving account") {
  Fs f = fresh("inspect-mounted-save");
  f.mount();
  const auto first = hos_fs_save_mount();
  const auto alias = f.put(4096, "second", 7);
  test_guest[128] = 2;
  const auto result = f.call(H_mount, {alias, 128});
  test_guest[128] = 1;
  REQUIRE(result == 0);
  REQUIRE(hos_fs_save_mount() != first);
  char root[2048], user[33];
  REQUIRE(hos_fs_game_save_root(root, sizeof root) == 1);
  CHECK(std::string(root).ends_with("00000000000000000000000000000002"));
  CHECK(waits_for_save_lock([&] { f.call(H_unmount, {alias}); }, [] { hos_fs_save_end(); }));
  CHECK(hos_fs_save_mount() == first);
  CHECK((hos_fs_save_user(user, sizeof user) && std::string(user) == UID));
  REQUIRE(hos_fs_game_save_root(root, sizeof root) == 1);
  hos_fs_save_end();
  std::string mounted = root;
  std::replace(mounted.begin(), mounted.end(), '\\', '/');
  CHECK(mounted == f.c.string());
  f.unmount();
  const int stale = hos_fs_game_save_root(root, sizeof root);
  if (stale) hos_fs_save_end();
  CHECK(stale == 0);
  CHECK(test_save_lock_free());
}
