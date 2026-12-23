//! The runtime's a64_config.h (builder/rt, written into gen/rt/ by every lift): stores always mark their pages (the
//! switch that built the game with Windows' write watch instead is gone: tests/repo/tests/switch_table.rs), and the
//! lift ABI's choices are fixed in it (llvm's `abi` checks the values).

use lift::whole::files::RUNTIME;

#[test]
fn stores_always_mark_their_pages_and_the_choices_are_fixed() {
    let h = RUNTIME.iter().find(|(n, _)| *n == "a64_config.h").expect("a64_config.h in the runtime").1;
    assert!(h.contains("\n#define A64_WRITE_TRACK 1 "), "{h}");
    assert!(h.contains("\n#define A64_POLLING 1 "), "{h}");
    assert!(h.contains("\n#define A64_MARK_BITMAP 1 "), "{h}");
    assert!(h.contains("\n#define A64_CTX_BIAS 128 "), "{h}");
    assert!(!h.contains("WRITE_WATCH"), "{h}");
}
