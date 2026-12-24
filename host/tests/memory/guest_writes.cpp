// No host code fills or copies guest memory without marking it written (hos_guest_fill/copy, or HOS_WRITTEN after it in
// the same function), unless ALLOWED says why the renderer never reads the target: an unmarked write is invisible to its
// mirror, captures and write-back shadow (three such writes zeroed imported pages at a free). And none that can be longer than
// a page without announcing it first (hos_writing, just above it in the same function; LATE has the ones that need not): the
// renderer took the memory of a file being read for unused. Scans host/*.c and game/*.c. It does not see a destination that is
// a parameter or a struct's field (nn_libc.c's pieces: host/tests/libc), a writer FILL does not name, or one whose GP( is on
// another line, and takes any hos_writing just above a write for its own. The game side's Rust is not scanned: its long writes go
// through guest::write_bytes, the mods' copy_in and the occlusion raster, each with a test of its own, and the cloth's outputs.
#include "check.h"
#include "source_text.h"
#include <algorithm>
#include <filesystem>
#include <map>
#include <regex>
#include <set>

namespace {
const std::string ACC = "(?:GP|A64_PTR|P|PN|gw|g2h|hos_guest_range|nvn_gpu_host)", CASTS = "(?:\\([^()]*\\)\\s*)*";
const std::regex CALL("\\b(memset|memcpy|memmove)\\s*\\("), MARK("\\b(?:HOS_WRITTEN|hos_mark_written|host_mark_written)\\s*\\(");
const std::regex DIRECT("\\s*" + CASTS + "(?:" + ACC + "\\s*\\(|(?:A64_MEM|hos_guest_base\\s*\\(\\s*\\))\\s*\\+)");
const std::regex LOCAL("\\s*" + CASTS + "([A-Za-z_]\\w*)\\b(?!\\s*\\()");
const std::regex ASSIGN("([A-Za-z_]\\w*)\\s*=\\s*(?:[^;?]*\\?\\s*)?" + CASTS + ACC + "\\s*\\(");

// (the ones that fill guest memory from outside: a file, a compressed stream, an image)
const std::regex FILL("\\b(?:(?:hos_romfs_file_read|ReadFile|ZSTD_decompress\\w*|hos_random_bytes)\\s*\\(.*\\bGP\\(|rx_nvn_read_texels\\s*\\([^)]*\\);)");
const std::regex ANNOUNCED("\\bhos_writing\\s*\\(");
// (a call's last argument, n bytes that are a number or a sizeof: a page at most, as written here)
const std::regex SMALL(",\\s*(?:\\d{1,3}|0x[0-9A-Fa-f]{1,3}|sizeof\\s*(?:\\([^()]*\\)|\\*?\\s*[\\w.>-]+))\\s*$");

struct Write { int line; std::string text; bool marked, announced; };

// The bulk writes of guest memory in a source; a function ends at a } in the first column, as host/ writes them.
std::vector<Write> scan(const std::string& text) {
    std::vector<std::string> lines;
    std::stringstream ss(text);
    for (std::string l; std::getline(ss, l);) lines.push_back(l);
    std::vector<Write> found;
    size_t start = 0;
    for (size_t end = 0; end < lines.size(); end++) {
        if (!lines[end].starts_with("}") && end + 1 != lines.size()) continue;
        std::map<std::string, size_t> locals;
        for (size_t i = start; i <= end; i++) {
            const std::string& line = lines[i];
            std::smatch m;
            for (size_t at = 0; at < line.size() && std::regex_search(line.begin() + at, line.end(), m, ASSIGN);) {
                const size_t pos = at + m.position(0);
                const char before = pos ? line[pos - 1] : ' ';
                if (std::isalnum((unsigned char)before) || before == '_' || before == '.' || before == '>') { at = pos + 1; continue; }
                const std::string name = m[1];
                if (!std::regex_search(line, std::regex("\\bconst\\b[^;,=()]*\\*\\s*" + name + "\\s*="))) locals.emplace(name, i);
                at = pos + m.length(0);
            }
            bool hit = false, small = true;
            for (auto c = std::sregex_iterator(line.begin(), line.end(), CALL); c != std::sregex_iterator(); ++c) {
                const std::string dest = line.substr(c->position(0) + c->length(0));
                std::smatch l;
                const bool local = std::regex_search(dest, l, LOCAL, std::regex_constants::match_continuous);
                if (std::regex_search(dest, DIRECT, std::regex_constants::match_continuous) ||
                    (local && locals.count(l[1]) && locals[l[1]] <= i)) {
                    hit = true;
                    size_t end = 0;   // (this call's arguments, to its own ')')
                    for (int depth = 1; end < dest.size() && (depth += (dest[end] == '(') - (dest[end] == ')')); end++) {}
                    small &= std::regex_search(dest.substr(0, end), SMALL);
                }
            }
            const bool fill = std::regex_search(line, FILL);
            if (!hit && !fill) continue;
            bool marked = false, announced = !fill && small;
            // (close above it: one for another write of the function does not count)
            for (size_t j = std::max(start, i < (fill ? 20u : 10u) ? 0 : i - (fill ? 20 : 10)); j <= i && !announced; j++)
                announced = std::regex_search(lines[j], ANNOUNCED);
            for (size_t j = i; j <= end && !marked; j++) marked = std::regex_search(lines[j], MARK);
            found.push_back({int(i + 1), line, marked, announced});
        }
        start = end + 1;
    }
    return found;
}

// file -> unmarked writes allowed on a line holding one of these texts (each its reason in the comment)
const std::map<std::string, std::vector<std::string>> ALLOWED = {
    {"host/hos_svc.c", {"memset(GP(out), 0, 0x28)", "memset(tls, 0, 0x100)"}},   // (out-parameter; the IPC buffer in TLS)
    {"host/nn_applet.c", {"memcpy(GP(ARG(0)), &one, 4)", "memcpy(GP(ARG(1)), &one, 4)", "memset(GP(ARG(0)), 0, 33)", "\"Player\"",
                          "\"lp1\"", "memcpy(GP(out), ct, 8)", "memset(GP(info), 0, 0x18)", "\"UTC\"", "memset(GP(ARG(0)), 0, 0xD0)",
                          "memset(GP(ARG(0)), 0, 16)", "\"1.8.0\""}},   // (out-parameters)
    {"host/nn_audio.c", {"memset(GP(ARG(0)), 0, 256)", "\"MainAudioOut\"", "memset(GP(ARG(3)), 0, (size_t)bytes)",
                         "memset(GP(ARG(4)), 0, (size_t)bytes)", "memcpy(GP(ARG(1)), a->in", "memcpy(GP(ARG(2)), a->out"}},   // (audio)
    {"host/nn_audio_in.c", {"memset(GP(ARG(0)), 0, 256)", "\"MainAudioIn\"", "memset(GP(c->x[8]), 0, 16)"}},
    {"host/nn_fs.c", {"memset(GP(ARG(1) + 0x20 * n), 0, 0x20)", "memset(GP(e), 0, 0x310)"}},   // (directory, cache entries)
    {"host/nn_gs.c", {"memset(GP(ARG(0)), 0, 0x40)"}},
    {"host/nn_nfp.c", {"memset(GP(ARG(0)), 0, 8)", "memset(t, 0, 0x58)", "memcpy(t, tag, 3)", "memcpy(t + 0x20, &protocol, 4)",
                       "memset(m, 0, 0x40)", "memcpy(m, tag + 0x54, 3)", "memcpy(m, &year, 2)", "memcpy(m + 8, &size, 4)",
                       "memset(m, 0, 0x100)", "memcpy(m + 0x58, &year, 2)", "memcpy(m + 0x5c, tag_name, n)",
                       "memcpy(GP(ARG(0)), area, n)"}},   // (an NFC tag's records, its application area)
    {"host/nn_hid.c", {"memset(GP(e), 0, STATE_SIZE)", "memcpy(GP(e + 16), stick, 16)", "memset(GP(ARG(0)), 0, 8)",
                       "memset(GP(e), 0, 0x60)", "memcpy(GP(e + 0x10), v, sizeof v)", "memcpy(GP(v), idle, sizeof idle)",
                       "memset(GP(ARG(0)), 0, 16 + 16 * 0x28)"}},   // (input states)
    {"host/nn_video.c", {"memcpy(GP(out), &p, sizeof p)"}},
    {"host/nvdrv.c", {"memset(GP(p), 0, 16)", "memcpy(GP(p), v, sizeof v)", "memcpy(GP(out2 && out2size >= 0xA0 ? out2 : p + 16), c, 0xA0)"}},
    {"host/nvn_native.c", {"memset(P(0), 0, sizeof(nvn_", "memset(o, 0, sizeof *o)", "memset(b, 0, sizeof *b)",
                           "memcpy(o->crop, v, sizeof v)", "memcpy(PN(1, 16), CSP(P(0))->border, 16)",
                           "memset(P(1), 0, sizeof(NVNqueueErrorInfo))", "memset(out, 0, 32)",
                           "memcpy(gw(at, sizeof mark), mark, sizeof mark)"}},   // (NVN objects' own state; out-parameters; control memory)
};
}  // namespace

TEST_CASE("the scan finds an unmarked write, direct or through a local, and nothing else") {
    const char* src = "static void unmarked(uint64_t a) {\n    memset(GP(a), 0, 64);\n}\n"
                      "static void marked(uint64_t a) {\n    memcpy(GP(a), src, 64);\n    HOS_WRITTEN(GP(a), 64);\n}\n"
                      "static void through_a_local(uint64_t a, uint64_t n) {\n    uint8_t *to = a ? (uint8_t *)hos_guest_range(a, n) : NULL;\n"
                      "    memcpy(to + 8, src, n - 8);\n}\n"
                      "static void reads_only(uint64_t a) {\n    const uint8_t *from = (const uint8_t *)GP(a);\n    uint8_t copy[64];\n"
                      "    memcpy(copy, from, sizeof copy);\n    memcpy(host_buffer, GP(a), 64);\n}\n"
                      "static void by_the_helper(uint64_t a) {\n    hos_guest_fill(a, 0, 64);\n}\n"
                      "static void late(uint64_t a, uint64_t n) {\n    ReadFile(h, GP(a), n, &got, 0);\n    HOS_WRITTEN(GP(a), n);\n}\n"
                      "static void announced(uint64_t a, uint64_t n) {\n    hos_writing(GP(a), n);\n    memset(GP(a), 0, n);\n"
                      "    HOS_WRITTEN(GP(a), n);\n}\n"
                      "static void two(uint64_t a, uint64_t n) {\n    memcpy(GP(a), src, n), memset(GP(a), 0, 16);\n    HOS_WRITTEN(GP(a), n);\n}\n"
                      "static void many(uint64_t a, uint64_t n) {\n    memcpy(GP(a), src, sizeof *src * n);\n    HOS_WRITTEN(GP(a), n);\n}\n";
    std::vector<std::tuple<int, bool, bool>> got;
    for (const Write& w : scan(src)) got.push_back({w.line, w.marked, w.announced});
    CHECK(got == std::vector<std::tuple<int, bool, bool>>{{2, false, true}, {5, true, true}, {10, false, false}, {22, true, false}, {27, true, true},
                                                           {31, true, false}, {35, true, false}});
}

TEST_CASE("texels read into the game's buffer are marked after the copy") {
    const std::string t = src_block(read_repo_file("host/nvn_native.c"), "static void texels(Ctx *c, int write, int strided) {");
    const size_t read = t.find("rx_nvn_read_texels(t, level, layer0, r, data, row, img);");
    REQUIRE(read != std::string::npos);
    CHECK(t.find("HOS_WRITTEN(data, (size_t)extent);", read) != std::string::npos);
}

TEST_CASE("every bulk write of guest memory is marked or allowed, and every allowance is used") {
    std::set<std::pair<std::string, std::string>> used;
    std::vector<std::filesystem::path> files;
    for (const char* dir : {"host", "game"})
        for (const auto& e : std::filesystem::directory_iterator(repo_path(dir)))
            if (e.path().extension() == ".c") files.push_back(e.path());
    std::sort(files.begin(), files.end());
    for (const auto& path : files) {
        const std::string rel = path.parent_path().filename().string() + "/" + path.filename().string();
        const auto allowed = ALLOWED.count(rel) ? ALLOWED.at(rel) : std::vector<std::string>{};
        for (const Write& w : scan(read_file(path.string()))) {
            if (w.marked) continue;
            bool ok = false;
            for (const std::string& a : allowed)
                if (w.text.find(a) != std::string::npos) used.insert({rel, a}), ok = true;
            CHECK_MESSAGE(ok, rel, ":", w.line, ": guest memory written with no mark (hos_guest_fill/copy, or an ALLOWED entry): ", w.text);
        }
    }
    for (const auto& [rel, texts] : ALLOWED)
        for (const std::string& t : texts) CHECK_MESSAGE(used.count({rel, t}), rel, ": ALLOWED entry matches nothing any more: ", t);
}

TEST_CASE("a write that can be longer than a page is announced before its first byte") {
    // (not announced: memory no texture was ever in, or a tool's own write)
    const std::map<std::string, std::vector<std::string>> LATE = {
        {"host/hos_mem.c", {"memset(GP(a), 0, size);"}},   // (hos_sys_alloc: handed out for the first time)
        {"host/nn_audio_in.c", {"s->ring + s->ring_start", "memcpy(dst + first, s->ring"}},   // (the microphone's samples)
        {"host/nn_applet.c", {"hos_random_bytes(GP(out)"}},   // (a key's random bytes)
        {"host/control.c", {"memcpy(hos_guest_base() + addr, src"}},   // (the control pipe's write)
    };
    std::set<std::pair<std::string, std::string>> used;
    int long_ones = 0;
    for (const char* dir : {"host", "game"})
        for (const auto& e : std::filesystem::directory_iterator(repo_path(dir))) {
            if (e.path().extension() != ".c") continue;
            const std::string rel = std::string(dir) + "/" + e.path().filename().string();
            for (const Write& w : scan(read_file(e.path().string()))) {
                if (!w.marked) continue;   // (the case above has it)
                long_ones += w.announced;
                if (w.announced) continue;
                bool ok = false;
                if (LATE.count(rel))
                    for (const std::string& a : LATE.at(rel))
                        if (w.text.find(a) != std::string::npos) used.insert({rel, a}), ok = true;
                CHECK_MESSAGE(ok, rel, ":", w.line, ": more than a page may be written with no hos_writing before it: ", w.text);
            }
        }
    CHECK(long_ones >= 15);
    for (const auto& [rel, texts] : LATE)
        for (const std::string& t : texts) CHECK_MESSAGE(used.count({rel, t}), rel, ": LATE entry matches nothing any more: ", t);
}
