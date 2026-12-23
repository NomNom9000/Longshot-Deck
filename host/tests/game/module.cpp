// The runtime loads the game module (host/game_module.c) as the builder's play has it load game.so: a fitting module's
// constants, calls, callee and marks reach the runtime; a missing file, no ls_game_module, another table or lift ABI and
// an incomplete table are each refused with their sentence; with none named, game.so beside the runtime loads.
#include "self_run.h"
#include <unistd.h>
extern "C" int fixture_main(int argc, char** argv);
static int run_case(const char* name) {   // ("<module> <expect words>")
    dup2(1, 2);
    std::string s = name, mod = s.substr(0, s.find(' ')), expect = s.substr(s.find(' ') + 1);
    char self[] = "game_module";
    char* argv[] = {self, mod.data(), expect.data(), nullptr};
    return fixture_main(3, argv);
}

TEST_CASE("each module, and game.so beside the runtime") {
    TempDir t;
    const std::pair<const char*, const char*> fakes[] = {{"good", ""}, {"abi", "-DFAKE_ABI=99"},
                                                         {"abi2", "-DFAKE_ABI=2"}, {"base", "-DFAKE_BASE=0x200000000000ULL"},
                                                         {"bias", "-DFAKE_CTX_BIAS=0"}, {"incomplete", "-DFAKE_INCOMPLETE"},
                                                         {"noentry", "-DFAKE_NO_ENTRY"}};
    for (auto [n, d] : fakes)
        REQUIRE(run_command(std::string(LS_CC) + " -std=c11 -O1 -fPIC -shared -Wall -Werror -mcx16 " + d + " -I" + repo_path("builder/rt") +
                            " " + repo_path("host/tests/game/module_fake.c") + " -o " + (t / n) + ".so") == 0);
    ScopedEnv none("LONGSHOT_GAME_MODULE", nullptr);
    const std::pair<std::string, const char*> cases[] = {
        {t / "good.so", "ok"}, {t / "missing.so", "did not load"}, {t / "noentry.so", "is not a game module"},
        {t / "abi.so", "does not speak this runtime's module ABI"},
        // (abi2: a module of the ABI before the marks' summary, whose mark table ends at its marks: the summary walk would
        // read past it, so it must be refused, as any other ABI)
        {t / "abi2.so", "does not speak this runtime's module ABI"}, {t / "base.so", "another lift ABI"},
        {t / "bias.so", "another lift ABI"}, {t / "incomplete.so", "its table is incomplete"}, {"-", "has no game in it"}};
    for (const auto& [m, expect] : cases) {
        CAPTURE(m);
        const SelfRun r = run_self(m + " " + expect);
        CHECK_MESSAGE(r.status == 0, r.out);
    }
    std::filesystem::copy_file(ls_self_exe(), t / "runtime");   // (with game.so beside it, as RX_GAME_MODULE's folder)
    std::filesystem::copy_file(t / "good.so", t / "game.so");
    CHECK(run_command("\"" + (t / "runtime") + "\" --case \"- ok\"") == 0);
}
LS_SELF_MAIN(run_case)
