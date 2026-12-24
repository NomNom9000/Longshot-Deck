// A lost device ends the process once its report is written (vk_replay.cpp device_lost, issue 1275): every
// VK_ERROR_DEVICE_LOST check of vk_replay.cpp goes to device_lost (its forms tried first on lines and blocks that must and
// must not pass), replay_fatal writes the host's queued log out before it ends, and a stand-in device_lost reports once
// and exits 3.
#include "self_run.h"
#include "std_all.h"
static std::atomic<int> reports{0};
static std::atomic<bool> report_done{false};
void checkpoints_report() {
    reports++;
    report_done = true;
}
void device_fault_report() { /* stub: vk_draw.cpp checkpoints_report calls this */ }
[[noreturn]] void replay_fatal(const char* why) {
    std::printf("%s: %d report(s), %s\n", why ? "fatal" : "?", reports.load(), report_done ? "done" : "NOT done");
    if (reports != 1 || !report_done) std::printf("FAIL: the process ended before its one report was written\n");
    std::fflush(stdout);
    std::_Exit(3);
}
// Test device_lost without std::call_once (crashes on Windows llvm-mingw)
[[noreturn]] void device_lost(const char* why = nullptr) {
    static int once_flag = 0;
    if (!once_flag) { checkpoints_report(); once_flag = 1; }
    replay_fatal(why ? why : "the GPU device was lost");   // (the real line: lost_advice.cpp)
}
static int run_case(const char*) {
    device_lost();
}
#include "source_text.h"
#include <regex>
#include <sstream>

// (a VK_ERROR_DEVICE_LOST check that ends the process on its line; or a braced one that logs first and ends with
// device_lost, nothing conditional: the present gate's CPU release, #3570)
static const std::regex kLostForm("== VK_ERROR_DEVICE_LOST\\) device_lost\\(\\w*\\);");
static const std::regex kBracedOpen("== VK_ERROR_DEVICE_LOST\\) \\{[ \\t]*$");
static const std::regex kBracedBody("\\s*(?:logf\\([^;{}]*\\);\\s*)*device_lost\\(\\w*\\);\\s*");

// The VK_ERROR_DEVICE_LOST checks of text (a line with it and "if (") that may not end the process
static std::vector<std::string> lost_stray(const std::string& text) {
    std::vector<std::string> stray;
    size_t at = 0;
    while (at < text.size()) {
        const size_t start = at;
        size_t nl = text.find('\n', at);
        at = nl == std::string::npos ? text.size() : nl + 1;
        std::string line = text.substr(start, at - start);
        if (!src_has(line, "VK_ERROR_DEVICE_LOST") || !src_has(line, "if (") || std::regex_search(line, kLostForm)) continue;
        while (!line.empty() && (line.back() == '\n' || line.back() == '\r')) line.pop_back();
        if (std::regex_search(line, kBracedOpen)) {
            const size_t body_at = start + line.rfind('{') + 1;
            size_t end = body_at;
            int depth = 1;
            while (depth && end < text.size()) depth += (text[end] == '{') - (text[end] == '}'), end++;
            if (!depth && std::regex_match(text.substr(body_at, end - 1 - body_at), kBracedBody)) continue;
        }
        const size_t a = line.find_first_not_of(" \t");
        stray.push_back(line.substr(a == std::string::npos ? 0 : a));
    }
    return stray;
}

TEST_CASE("the forms a device lost may take, on lines and blocks that must and must not pass") {
    const std::pair<const char*, bool> lines[] = {{"if (r == VK_ERROR_DEVICE_LOST) device_lost();", true},
                                                  {"if (res == VK_ERROR_DEVICE_LOST) device_lost(why);", true},
                                                  {"if (res == VK_ERROR_DEVICE_LOST) fatal_end(why);", false},
                                                  {"if (res == VK_ERROR_DEVICE_LOST) checkpoints_report();", false},
                                                  {"if (res == VK_ERROR_DEVICE_LOST) logf(\"vk: lost\");", false}};
    for (auto [line, ends] : lines) {
        CAPTURE(line);
        CHECK(std::regex_search(std::string(line), kLostForm) == ends);
    }
    const std::pair<const char*, bool> blocks[] = {
        {"if (r == VK_ERROR_DEVICE_LOST) {\n    logf(\"vk: lost at %d\", 1);\n    device_lost();\n}", true},
        {"if (r == VK_ERROR_DEVICE_LOST) {\n    logf(\"a\");\n    logf(\"b %llu\",\n         v);\n    device_lost(why);\n}", true},
        {"if (r == VK_ERROR_DEVICE_LOST) {\n    device_lost();\n}", true},
        {"if (r == VK_ERROR_DEVICE_LOST) {\n    logf(\"vk: lost\");\n}", false},
        {"if (r == VK_ERROR_DEVICE_LOST) {\n    logf(\"vk: lost\");\n    checkpoints_report();\n}", false},
        {"if (r == VK_ERROR_DEVICE_LOST) {\n    if (once) device_lost();\n}", false},
        {"if (r == VK_ERROR_DEVICE_LOST) {\n    device_lost();\n    return;\n}", false},
        {"if (r == VK_ERROR_DEVICE_LOST) { // device_lost();\n    logf(\"vk: lost\");\n}", false}};
    for (auto [block, ends] : blocks) {
        CAPTURE(block);
        CHECK(lost_stray(block).empty() == ends);
    }
}

TEST_CASE("every device lost in vk_replay.cpp ends the process; replay_fatal writes out the host's queued log first") {
    // (issue 1275: after a device lost the replay went on, nothing completed, and system memory filled)
    const std::string replay = read_repo_file("gpu/vk/vk_replay.cpp");
    std::stringstream lines(replay);
    int sites = 0;
    for (std::string l; std::getline(lines, l);) sites += src_has(l, "VK_ERROR_DEVICE_LOST") && src_has(l, "if (");
    CHECK_MESSAGE(sites >= 4, "fewer VK_ERROR_DEVICE_LOST checks than the four known: update this check");
    for (const auto& s : lost_stray(replay)) CHECK_MESSAGE(false, "a device lost that does not end the process: ", s);
    REQUIRE(src_count(replay, "[[noreturn]] void replay_fatal(const char* why) {") == 1);
    const std::string fatal = src_block(replay, "[[noreturn]] void replay_fatal(const char* why) {");
    CHECK(src_at(fatal, "host->log_flush()") < src_at(fatal, "std::_Exit("));
    // (host/rx_backend.c gives the back end hos_log_flush as MkwVkHost.log_flush)
    const std::string backend = read_repo_file("host/rx_backend.c");
    const size_t t0 = src_at(backend, "static const MkwVkHost vk_host = {");
    REQUIRE(t0 != std::string::npos);
    const std::string table = std::regex_replace(backend.substr(t0, backend.find("};", t0) - t0), std::regex("/\\*[\\s\\S]*?\\*/"), "");
    CHECK(std::regex_search(table, std::regex("\\n\\s*\\.log_flush\\s*=\\s*hos_log_flush\\s*,")));
}

TEST_CASE("device_lost writes its report once, then ends the process (exit 3)") {
    const SelfRun r = run_self("lost");
    CAPTURE(r.out);
    CHECK(r.status == 3);
    CHECK(r.out.find("FAIL") == std::string::npos);
    CHECK(r.out.find("1 report(s), done") != std::string::npos);
}
LS_SELF_MAIN(run_case)
