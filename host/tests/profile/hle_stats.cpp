// HOS_HLE_STATS (host/hos.h HLE, hos_hostcall.c, nvn_native.c nvn2_dispatch): off counts nothing and keeps host calls
// direct; on, every HLE function, host call and NVN export call is counted and logged every 5 s, most called first, full
// names, the calls since the last report (across the 32-bit wrap). One process a case (the switches are read once).
// The report's reader (scripts/profiling/cpu.py) is tests/py/test_hle_stats.py's.
#include <cstring>
#include "self_run.h"
#include "gpu/vk/compat/longshot_env.h"
#include <cstdarg>
#include <cstdint>
#include <map>
#include <thread>

typedef int32_t LONG;
typedef uint32_t ULONG;
typedef unsigned long DWORD;
typedef void* PVOID;
typedef void* HANDLE;
#define WINAPI
typedef struct { int x; } SRWLOCK;
#define SRWLOCK_INIT {0}
static void AcquireSRWLockExclusive(SRWLOCK*) {}
static void ReleaseSRWLockExclusive(SRWLOCK*) {}
static LONG InterlockedIncrement(volatile LONG* p) { return __atomic_add_fetch(p, 1, __ATOMIC_SEQ_CST); }
static long InterlockedIncrement(volatile long* p) { return __atomic_add_fetch(p, 1, __ATOMIC_SEQ_CST); }
static long InterlockedExchange(volatile long* p, long v) { return __atomic_exchange_n(p, v, __ATOMIC_SEQ_CST); }
static void* InterlockedCompareExchangePointer(void* volatile* p, void* x, void* c) {
  __atomic_compare_exchange_n(p, &c, x, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
  return c;
}
static DWORD GetCurrentThreadId() { return 1; }
typedef DWORD (*Start)(void*);
static Start started;
static int create_fails, closed;
static int64_t fake_ns = 1000000000;
static int64_t hos_now_ns() { return fake_ns; }
static void* CreateThread(void*, size_t, Start fn, void*, DWORD, DWORD*) {
  if (create_fails) return nullptr;
  started = fn;
  return (void*)1;
}
static void Sleep(DWORD) {}
static int CloseHandle(HANDLE h) { return h ? ++closed : 1; }
static void hos_log(const char* fmt, ...) {
  va_list a;
  va_start(a, fmt);
  vprintf(fmt, a);
  va_end(a);
  printf("\n");
}
static void hos_fatal(void*, const char* m) { puts(m), exit(3); }
static int hos_self() { return 0; }
static const char* hos_thread_name(int) { return "main"; }
typedef struct { uint64_t x[31]; } Ctx;
#define A64_NOESC
#define A64_CTX_BIAS 128   // (builder/rt/a64.h's: a lifted function takes the context this far in)
struct A64CtxBiased;
typedef void (*A64Fn)(A64CtxBiased* c);
static Ctx* a64_ctx_unbias(A64CtxBiased* c) { return (Ctx*)((uint8_t*)c - A64_CTX_BIAS); }
static void a64_enter(A64Fn fn, Ctx* c) { fn((A64CtxBiased*)((uint8_t*)c + A64_CTX_BIAS)); }
void hos_setjmp_return(Ctx*, uint64_t) {}
int hos_trace;
#include "cut/hle_macro.inc"
#include "cut/hle_hostcall.inc"
uint64_t hos_hostcall(const char* name, HostFn fn, void* user);
static int submits;
static void submit(Ctx*, void*) { submits++; }
static uint64_t nvn_native_proc(const char* name) { return hos_hostcall(name, submit, nullptr); }
#include "cut/hle_nvn_dispatch.inc"

#define LOCK _ZN2nn2os9LockMutexEPNS0_9MutexTypeE
#define UNLOCK _ZN2nn2os11UnlockMutexEPNS0_9MutexTypeE
#define LONG_NAME _ZN2nn5audio42SetI3dl2ReverbLateReverbDecayHighFrequencyRatioEPNS0_15I3dl2ReverbTypeEf
#define OVERLOAD_A _ZN2nn2os25InitializeMultiWaitHolderEPNS0_19MultiWaitHolderTypeEPNS0_9EventTypeE
#define OVERLOAD_B _ZN2nn2os25InitializeMultiWaitHolderEPNS0_19MultiWaitHolderTypeEPNS0_10ThreadTypeE
#define STR2(x) #x
#define STR(x) STR2(x)
#define IMP2(x) imp_##x
#define IMP(x) IMP2(x)
HLE(_ZN2nn2os9LockMutexEPNS0_9MutexTypeE) { c->x[0] += 1; }
HLE(_ZN2nn2os11UnlockMutexEPNS0_9MutexTypeE) { c->x[0] += 2; }
HLE(_ZN2nn5audio42SetI3dl2ReverbLateReverbDecayHighFrequencyRatioEPNS0_15I3dl2ReverbTypeEf) { c->x[0] += 4; }
HLE(_ZN2nn2os25InitializeMultiWaitHolderEPNS0_19MultiWaitHolderTypeEPNS0_9EventTypeE) { c->x[0] += 8; }
HLE(_ZN2nn2os25InitializeMultiWaitHolderEPNS0_19MultiWaitHolderTypeEPNS0_10ThreadTypeE) { c->x[0] += 16; }
enum { MANY = 1100 };   // (host calls called once each: more rows than any fixed cap, and than host_tramp has)

static void call_host(Ctx* c, uint64_t addr) {   // (as lifted code: a64_lookup's direct function, else a64_call_miss)
  if (const A64Fn direct = a64_lookup_host(addr)) a64_enter(direct, c);
  else a64_call_miss(c, addr);
}

static int concurrent() {
  hos_hle_stats_start();
  std::atomic<int> ready{0}, go{0};
  std::vector<std::thread> ts;
  for (int t = 0; t < 4; t++)
    ts.emplace_back([&] {
      Ctx c = {{0}};
      ready++;
      while (!go) std::this_thread::yield();
      for (int i = 0; i < 25000; i++) IMP(LOCK)(&c), IMP(OVERLOAD_A)(&c);
    });
  while (ready != 4) std::this_thread::yield();
  go = 1;
  for (int i = 0; i < 16; i++) fake_ns += 5500000000, hos_hle_report(), std::this_thread::yield();
  for (auto& t : ts) t.join();
  fake_ns += 5500000000, hos_hle_report();
  return 0;
}

static int run_case(const char* name) {
  const std::string n = name;
  if (n == "concurrent") return concurrent();
  create_fails = n == "fail";
  const int on = n == "on";
  if (on || create_fails) hos_hle_stats_start();
  if (create_fails && (hos_hle_stats || started || closed)) return puts("FAIL: failed creation left counters on"), 1;
  if (on && closed != 1) return puts("FAIL: thread handle was not closed"), 1;
  if (on != (started != nullptr)) return puts("FAIL: the 5 s thread started without HOS_HLE_STATS, or not with it"), 1;
  Ctx c = {{0}};
  for (int i = 0; i < 30; i++) IMP(LOCK)(&c);
  for (int i = 0; i < 10; i++) IMP(UNLOCK)(&c);
  IMP(LONG_NAME)(&c);
  for (int i = 0; i < 60; i++) IMP(OVERLOAD_A)(&c);
  for (int i = 0; i < 40; i++) IMP(OVERLOAD_B)(&c);
  if (c.x[0] != 30 + 20 + 4 + 60 * 8 + 40 * 16) return puts("FAIL: an HLE function's body did not run once a call"), 1;
  if (!on && hos_hle_list) return puts("FAIL: an HLE call counted with HOS_HLE_STATS off"), 1;
  const uint64_t addr = hos_hostcall("nvnQueueSubmit", submit, nullptr);
  printf("direct %d\n", a64_lookup_host(addr) != nullptr);
  for (int i = 0; i < 7; i++) call_host(&c, addr);
  static void* k[2];   // (gen/nvn2_exports.c: an sdk NVN export's cache)
  for (int i = 0; i < 3; i++) nvn2_dispatch(&c, "nvnQueueSubmit", k);
  for (int i = 0; i < MANY; i++) {
    char h[16];
    snprintf(h, sizeof h, "h%04d", i);
    call_host(&c, hos_hostcall(h, submit, nullptr));
  }
  if (submits != 10 + MANY) return puts("FAIL: a host call did not run"), 1;
  fake_ns = 6500000000, hos_hle_report();
  puts("---");
  IMP(UNLOCK)(&c);
  calls[0].calls = calls[0].before = 0x7FFFFFFE;   // (nvnQueueSubmit's count passes the 32-bit maximum)
  for (int i = 0; i < 3; i++) call_host(&c, addr);
  fake_ns = 13000000000, hos_hle_report();
  return 0;
}
LS_SELF_MAIN(run_case)

struct Report {
  std::vector<std::string> heads;
  std::vector<std::pair<std::string, long>> rows;
  std::map<std::string, long> sum() const {
    std::map<std::string, long> m;
    for (auto& [k, v] : rows) m[k] += v;
    return m;
  }
};
static Report parse(const std::string& text) {
  Report r;
  std::istringstream in(text);
  for (std::string l; std::getline(in, l);) {
    if (l.rfind("hle: ", 0) || l.back() != ';' && l.find(" calls of ") == std::string::npos) continue;
    if (l.find(" calls of ") != std::string::npos) {
      r.heads.push_back(l.substr(5, l.find(';') - 5));
    } else {
      const size_t sp = l.find(' ', 5);
      r.rows.emplace_back(l.substr(sp + 1, l.size() - sp - 2), std::stol(l.substr(5, sp - 5)));
    }
  }
  return r;
}

TEST_CASE("off, or the thread not made: nothing counted, host calls kept direct") {
  for (const char* c : {"off", "fail"}) {
    CAPTURE(c);
    const SelfRun r = run_self(c);
    REQUIRE_MESSAGE(r.status == 0, r.out);
    CHECK(r.out.find("direct 1") != std::string::npos);
    const Report p = parse(r.out);
    CHECK(p.heads.empty());
    CHECK(p.rows.empty());
  }
}

TEST_CASE("on: every call counted, each report the calls since the last") {
  const SelfRun r = run_self("on");
  REQUIRE_MESSAGE(r.status == 0, r.out);
  const size_t cut = r.out.find("---\n");
  REQUIRE(cut != std::string::npos);
  CHECK(r.out.find("direct 0") != std::string::npos);   // (host calls through a64_call_miss, counted)
  const Report first = parse(r.out.substr(0, cut)), second = parse(r.out.substr(cut));
  REQUIRE(first.heads.size() == 1);
  CHECK(first.heads[0] == std::to_string(151 + MANY) + " calls of " + std::to_string(6 + MANY) + " functions in 5.500000000 s");
  std::map<std::string, long> want = {{STR(LOCK), 30}, {STR(UNLOCK), 10}, {"nvnQueueSubmit", 10}, {STR(LONG_NAME), 1},
                                      {STR(OVERLOAD_A), 60}, {STR(OVERLOAD_B), 40}};
  for (int i = 0; i < MANY; i++) {
    char h[16];
    snprintf(h, sizeof h, "h%04d", i);
    want[h] = 1;
  }
  CHECK(first.rows.size() == want.size());   // (every row printed: none merged, none capped)
  CHECK(first.sum() == want);
  for (size_t i = 1; i < first.rows.size(); i++) CHECK(first.rows[i - 1].second >= first.rows[i].second);   // (most first)
  REQUIRE(second.heads.size() == 1);
  CHECK(second.heads[0] == "4 calls of 2 functions in 6.500000000 s");
  CHECK(second.sum() == std::map<std::string, long>{{STR(UNLOCK), 1}, {"nvnQueueSubmit", 3}});   // (3 across the wrap)
}

TEST_CASE("callers on four threads while reports run: no call lost") {
  const SelfRun r = run_self("concurrent");
  REQUIRE(r.status == 0);
  CHECK(parse(r.out).sum() == std::map<std::string, long>{{STR(LOCK), 100000}, {STR(OVERLOAD_A), 100000}});
}
