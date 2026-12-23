// RX_VK_READBACK_EARLY's wiring (vk_replay.cpp, vk_memory.cpp, vk_draw.cpp): invalidate's early wait before the usual choice,
// after its writer's recording; the diagnostic's target its own; recordings opened and closed; the replay's part ends; every
// in-place write noted; RX_VK_LOG_EARLY_CHECK and RX_VK_LOG_RB_WRITERS told. Orders are within each function.
#include "check.h"
#include "source_text.h"

static void before(const std::string& t, const std::string& a, const std::string& b) {
  CAPTURE(a);
  CAPTURE(b);
  CHECK(src_at(t, a) < src_at(t, b));
}

TEST_CASE("invalidate, its diagnostic and the recordings") {
  const std::string replay = read_repo_file("gpu/vk/vk_replay.cpp");
  const std::string inv = src_block(replay, "void invalidate(uint64_t gpu, uint64_t size) {");
  before(inv, "rb_diag_finish(rbd, v);", "rb_diag_done(gpu, size, rbd, d / 1e6, line);");   // (the snapshot after the whole wait)
  const std::string diag = src_block(replay, "void rb_diag_wait(");
  CHECK(src_has(diag, "rb_diag_early_part(early, part, early_allowed)"));
  CHECK(src_has(inv, "rb_diag_wait(gpu, size, rbd, whole, part, unforced && whole > completed())"));
  const size_t e0 = src_at(inv, "bool early_done = false;");
  const std::string early = inv.substr(e0, src_at(inv, "if (early_done) {", e0) - e0);
  // (the writer's part only once its submission is recorded to its end: 269 of 745 reads on the Steam Deck took an older one)
  CHECK(src_has(early, "const bool recorded = early_recorded_wait(whole, &rec_ms);"));
  before(early, "early_recorded_wait(whole, &rec_ms)", "memory_in_place_writer_part(");
  before(diag, "early_recorded_wait", "memory_in_place_writer_part(");
  CHECK(src_has(src_block(replay, "bool run_submit("), "rec_open(tag);"));
  CHECK(src_has(src_block(replay, "void bench_replay("), "rec_open(value);"));
  CHECK(src_has(src_block(replay, "void finish_recording(uint64_t value) {"), "rec_close();"));
  CHECK(src_has(src_block(replay, "void bench_replay("), "rec_close();"));
  CHECK(src_count(replay, "    rec_cur = nullptr;") == 2);   // (a recording let go elsewhere: rec_close there too)
  CHECK(src_has(inv, "rb_release_note(gpu, size, v, pending, early_done);"));
  CHECK(src_has(inv, "rb_release_report();"));
  CHECK(src_has(inv, "if (early_done) {\n            } else if (pending && !late) {\n                int ok = 0;"));
  before(inv, "bool early_done = false;", "const bool in_place_after = memory_in_place_part() > part;");
  CHECK(src_has(early, "if (early_check_on()) early_check_read(gpu, size, v, whole, target, unforced);"));
  const std::string usual = inv.substr(src_at(inv, "} else if (pending && !late) {"));
  CHECK(src_has(usual, "!(unforced && wait_recorded(v, UINT64_MAX, &ok))"));
  CHECK(src_has(usual, "readback_wait_value(v);"));
}

TEST_CASE("the replay ends a part after a writer that asked") {
  const std::string replay = read_repo_file("gpu/vk/vk_replay.cpp");
  const std::string rep = src_block(replay, "void replay(VkCommandBuffer& cmd, NvnState& s, const uint8_t* p, const TurfActorSnapshot& turf_actor");
  CHECK(src_has(rep, "if (split_after || memory_split_wanted()) early_split_pending = true;"));
  CHECK(src_has(rep, "if (early && memory_rb_waited_range(host->gpu_guest(u.dst), u.size)) split_after = true;"));
  // (between the part's end and the next op only comments and RX_VK_MESH_CONV's rescan, which records into the new part)
  const std::string end = "if (early_split_pending && part_work >= early_gap) early_split(cmd);\n        }\n";
  const size_t a = src_at(rep, end) + end.size();
  std::stringstream gap(rep.substr(a, src_at(rep, "        p += h.size;", a) - a));
  for (std::string l; std::getline(gap, l);) {
    l.erase(0, l.find_first_not_of(" \t"));
    if (!l.empty() && l.rfind("//", 0) != 0) CHECK(l == "if (p == mesh_rescan_at) mesh_conv_at_barrier(cmd, p + h.size, end, true);");
  }
  CHECK(src_has(src_block(replay, "void maybe_split(VkCommandBuffer& cmd) {"), "++part_work < need"));
  const std::string ends = src_block(replay, "void early_split(VkCommandBuffer& cmd) {");
  for (const char* s : {"if (part_ends_before_draw()) {", "part_end_wanted = true;", "split_part(cmd);"}) CHECK(src_has(ends, s));
  const std::string split = src_block(replay, "void split_part(VkCommandBuffer& cmd) {");
  for (const char* s : {"part_work = 0;", "early_split_pending = early_end_asked = false;", "(void)memory_split_wanted();"}) CHECK(src_has(split, s));
  CHECK(src_has(src_block(replay, "bool run_submit("), "(void)memory_split_wanted(), early_split_pending = early_end_asked = false;"));
  CHECK(src_has(src_block(replay, "bool run_submit("), "rb_span_close(), finish_recording("));   // (RX_VK_LOG_RB_WRITERS' span)
  CHECK(src_count(replay, "finish_recording(") == src_count(replay, "rb_span_close(), finish_recording(") + 2);   // (+ its declaration, definition)
}

TEST_CASE("every write in place noted; RX_VK_LOG_EARLY_CHECK's reads and pages") {
  const std::string memory = read_repo_file("gpu/vk/vk_memory.cpp"), replay = read_repo_file("gpu/vk/vk_replay.cpp");
  const std::string note = src_block(memory, "void note_direct_write(");
  CHECK(src_has(note.substr(0, note.find("if (size <=")), "early_in_place_write(p.lo + off, p.lo + std::min(off + size, p.hi - p.lo), mem_rec_value);"));
  // (a bare storage pointer's guessed range and a wide binding are writers too: #303's review, finding 4)
  const std::string gpu_write = src_block(memory, "void memory_note_gpu_write(uint64_t gpu, uint64_t size) {");
  CHECK(src_has(gpu_write.substr(0, gpu_write.find("for (auto it = imported")), "early_in_place_write(guest, guest + size, mem_rec_value);"));
  CHECK(src_has(gpu_write, "ec_kind = 2;\n    early_in_place_write(guest, guest + size, mem_rec_value);\n    ec_kind = 0;"));
  const std::string draw = read_repo_file("gpu/vk/vk_draw.cpp");
  for (const char* s : {"if (b && d.is_written && (bare || wide_n)) memory_note_gpu_write(base, n);", "const bool same_desc = !no_reuse && !early_rebind && ",
                        "if (d.is_written) return true;", "const bool early_rebind = early && memory_readback_early_active() && [&] {"})
    CHECK(src_has(draw, s));   // (a draw of a program that writes storage buffers builds its descriptors)
  CHECK(src_has(src_block(memory, "void early_in_place_write("), "early_check_gpu_write(lo, hi, value, part,"));
  const std::string collect = src_block(memory, "void memory_collect_written() {");
  before(collect, "early_check_collect_begin()", "host->collect_written(&pages)");
  CHECK(src_has(collect, "if (ec_gen) early_check_cpu_pages(pages, n, true, ec_gen);"));
  CHECK(src_has(src_block(memory, "std::unique_ptr<Capture> capture_make(bool moves) {"), "if (n > 0) early_check_cpu_pages(pages, n, false, 0);"));
  const std::string thread = src_block(replay, "void early_check_thread() {");
  before(thread, "host->gpu_read(e->gpu, snap.data(), e->size)", "e->gen_2 = ec_full_begun.load();");
  CHECK(src_has(thread, "e->cpu2 |= e->cpu1;"));
  const std::string read = src_block(replay, "void early_check_read(");
  size_t at = 0;
  for (const char* s : {"std::lock_guard lk(ec_mu);", "ok1 = host->gpu_read(gpu, x->s1.data(), size);", "ec_pending.push_back(std::move(x));",
                        "if (!(unforced && wait_recorded(v, UINT64_MAX, &ok))) {", "readback_wait_value(v);",
                        "const bool okm = host->gpu_read(gpu, sm.data(), size);", "e->gen_m = ec_full_begun.load();"}) {
    CAPTURE(s);
    at = src_at(read, s, at);
  }
  CHECK(src_has(read, "if (reads.fetch_add(1, std::memory_order_relaxed) % early_check_every()) return;"));
  CHECK(src_has(read, "if (size > 0x10000 || v != whole) {"));
}
