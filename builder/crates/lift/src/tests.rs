//! The builder on a small synthetic image (instructions assembled here, none from the game).

use super::*;
use edits::Stmt;
use image::{Image, Module, Segment};

const BASE: u64 = 0x8000_0000;

/// No edits.
static NONE: Edits = Edits::new();

/// An image of these words from BASE, all code.
fn image(words: &[u32]) -> Image {
    let mut mem = Vec::new();
    for w in words {
        mem.extend_from_slice(&w.to_le_bytes());
    }
    let size = mem.len() as u64;
    let module = Module {
        name: "main".into(),
        base: BASE,
        size,
        build_id: String::new(),
        segments: vec![Segment { name: ".text".into(), addr: BASE, size }],
    };
    Image::new(BASE, mem, vec![module]).unwrap()
}

/// A plan with these functions (entry, number of instructions from it).
fn plan(functions: &[(u64, u64)]) -> Plan {
    let mut p = Plan::default();
    for &(entry, n) in functions {
        p.entries.insert(entry);
        p.functions.insert(entry, cfg::plan::Function::from_pcs((0..n).map(|i| entry + 4 * i), BTreeSet::new()));
    }
    p
}

const CBZ_X0_8: u32 = 0xb400_0040; // cbz x0, #8
const ADD_X0_1: u32 = 0x9100_0400; // add x0, x0, #1
const RET: u32 = 0xd65f_03c0;
const B_BACK_4: u32 = 0x17ff_ffff; // b #-4
const B_FWD_8: u32 = 0x1400_0002; // b #8
const BL_FWD_8: u32 = 0x9400_0002; // bl #8
const FMADD_H: u32 = 0x1fc2_0c20; // fmadd h0, h1, h2, h3 (a half-precision fused multiply-add: not covered)

fn terms(f: &Function) -> Vec<String> {
    f.blocks().map(|(_, b)| b.term.as_ref().unwrap().to_string()).collect()
}

#[test]
fn a_call_of_an_fpcr_setter_is_found_through_thunks_and_a_wrapper() {
    const MSR_FPCR_X0: u32 = 0xd51b_4400;
    const B_BACK_8: u32 = 0x17ff_fffe; // b #-8
    const BL_BACK_4: u32 = 0x97ff_ffff; // bl #-4
    const BL_BACK_8: u32 = 0x97ff_fffe; // bl #-8
    // (a setter; a thunk to it; a wrapper, which calls the thunk; its caller; that one's caller; a leaf; its caller)
    let img = image(&[MSR_FPCR_X0, RET, B_BACK_8, BL_BACK_4, RET, BL_BACK_8, RET, BL_BACK_8, RET, RET, BL_BACK_4, RET]);
    let at = |i: u64| BASE + 4 * i;
    let p = plan(&[(at(0), 2), (at(2), 1), (at(3), 2), (at(5), 2), (at(7), 2), (at(9), 1), (at(10), 2)]);
    assert_eq!(whole::fpcr_writers(&p, &img), [at(0), at(2), at(3), at(5)].into());
}

#[test]
fn a_conditional_tail_call_of_an_fpcr_setter_is_followed() {
    const MSR_FPCR_X0: u32 = 0xd51b_4400;
    const B_EQ_BACK_8: u32 = 0x54ff_ffc0; // b.eq #-8
    const CBZ_X0_BACK_16: u32 = 0xb4ff_ff80; // cbz x0, #-16
    const TBNZ_X0_0_BACK_24: u32 = 0x3707_ff40; // tbnz w0, #0, #-24
    const TBZ_X0_0_FWD_4: u32 = 0x3600_0020; // tbz w0, #0, #4 (inside its function)
    const BL_BACK_8: u32 = 0x97ff_fffe; // bl #-8
    // (a setter; three functions that end in it on a condition, each by another kind of branch; a caller of the last
    // and that one's caller, two calls away; one whose conditional branch stays inside it, and its caller)
    let img = image(&[
        MSR_FPCR_X0,
        RET,
        B_EQ_BACK_8,
        RET,
        CBZ_X0_BACK_16,
        RET,
        TBNZ_X0_0_BACK_24,
        RET,
        BL_BACK_8,
        RET,
        BL_BACK_8,
        RET,
        TBZ_X0_0_FWD_4,
        RET,
        BL_BACK_8,
        RET,
    ]);
    let at = |i: u64| BASE + 4 * i;
    let p = plan(&[(at(0), 2), (at(2), 2), (at(4), 2), (at(6), 2), (at(8), 2), (at(10), 2), (at(12), 2), (at(14), 2)]);
    assert_eq!(whole::fpcr_writers(&p, &img), [at(0), at(2), at(4), at(6), at(8), at(10)].into());
}

#[test]
fn a_conditional_branch_and_its_fall_through() {
    let img = image(&[CBZ_X0_8, ADD_X0_1, RET]);
    let p = plan(&[(BASE, 3)]);
    let f = Program::new(&img, &p, &NONE).lift(BASE).unwrap().body;
    f.verify().unwrap();
    let t = terms(&f);
    assert_eq!(t.len(), 3, "{f}");
    assert!(t[0].starts_with("branch"), "{f}");
    assert!(t.iter().any(|t| t == "return"), "{f}");
}

#[test]
fn a_loop_polls_on_its_back_edge() {
    let img = image(&[ADD_X0_1, B_BACK_4]);
    let p = plan(&[(BASE, 2)]);
    let f = Program::new(&img, &p, &NONE).lift(BASE).unwrap().body;
    f.verify().unwrap();
    assert!(f.to_string().contains("jump b0 (poll)"), "{f}");
}

#[test]
fn another_entry_is_a_tail_call_and_a_call_needs_an_entry() {
    // f0: b to f1 (an entry); f1 (at +8): bl to +16, which is no entry: the guest stops there
    let img = image(&[B_FWD_8, RET, BL_FWD_8, RET, RET]);
    let p = plan(&[(BASE, 1), (BASE + 8, 2)]);
    let prog = Program::new(&img, &p, &NONE);
    let f0 = prog.lift(BASE).unwrap().body;
    assert_eq!(terms(&f0), vec![format!("jump tail f_{:08x}", BASE + 8)]);
    let f1 = prog.lift(BASE + 8).unwrap().body;
    assert!(terms(&f1)[0].starts_with("trap"), "{f1}");
}

const B_FWD_4: u32 = 0x1400_0001; // b #4

/// The functions `f` calls, in order.
fn calls(f: &Function) -> Vec<u64> {
    let insts = f.blocks().flat_map(|(_, b)| &b.insts);
    insts.filter_map(|&v| if let Op::Call { target } = f.inst(v).op { Some(target) } else { None }).collect()
}

/// The functions the one at BASE calls.
fn calls_of(img: &Image, p: &Plan, e: &Edits) -> Vec<u64> {
    let f = Program::new(img, p, e).lift(BASE).unwrap().body;
    f.verify().unwrap();
    calls(&f)
}

#[test]
fn a_call_of_a_thunk_calls_the_function_it_goes_to() {
    let at = |i: u64| BASE + 4 * i;
    // (f0: bl t; ret. t: b f. f: add x0, x0, #1; ret)
    let img = image(&[BL_FWD_8, RET, B_FWD_4, ADD_X0_1, RET]);
    let p = plan(&[(at(0), 2), (at(2), 1), (at(3), 2)]);
    assert_eq!(calls_of(&img, &p, &NONE), [at(3)]);
    // (the thunk is lifted still, for the ways to it that are no direct call)
    let t = Program::new(&img, &p, &NONE).lift(at(2)).unwrap().body;
    assert_eq!(terms(&t), vec![format!("jump tail f_{:08x}", at(3))]);
    // (through a PLT stub the thunk goes to)
    let img = image(&[BL_FWD_8, RET, B_FWD_4, RET, RET]);
    let mut p = plan(&[(at(0), 2), (at(2), 1), (at(3), 1), (at(4), 1)]);
    p.plt.insert(at(3), cfg::plan::Plt { target: at(4), slot: BASE + 0x1000 });
    assert_eq!(calls_of(&img, &p, &NONE), [at(4)]);
}

#[test]
fn a_chain_of_thunks_is_followed_four_deep_and_a_ring_of_them_ends() {
    let at = |i: u64| BASE + 4 * i;
    // (five thunks, each to the next, the last to a function)
    let img = image(&[BL_FWD_8, RET, B_FWD_4, B_FWD_4, B_FWD_4, B_FWD_4, B_FWD_4, RET]);
    let p = plan(&[(at(0), 2), (at(2), 1), (at(3), 1), (at(4), 1), (at(5), 1), (at(6), 1), (at(7), 1)]);
    assert_eq!(calls_of(&img, &p, &NONE), [at(6)], "the fifth is called");
    // (two that go to each other: the one before the first again; and one that goes to itself, which is no thunk)
    let img = image(&[BL_FWD_8, RET, B_FWD_4, B_BACK_4]);
    assert_eq!(calls_of(&img, &plan(&[(at(0), 2), (at(2), 1), (at(3), 1)]), &NONE), [at(3)]);
    let img = image(&[BL_FWD_8, RET, 0x1400_0000]);
    assert_eq!(calls_of(&img, &plan(&[(at(0), 2), (at(2), 1)]), &NONE), [at(2)]);
}

#[test]
fn a_thunk_whose_own_code_must_run_is_called_itself() {
    let at = |i: u64| BASE + 4 * i;
    let img = image(&[BL_FWD_8, RET, B_FWD_4, RET]);
    let p = plan(&[(at(0), 2), (at(2), 1), (at(3), 1)]);
    assert_eq!(calls_of(&img, &p, &NONE), [at(3)]);
    // (a hook at its entry; its target's own hook runs either way)
    let hooked = |entry| {
        let hook = site("t.entry", entry, Point::Entry { can_return: false }, Hook::Callback, vec![]);
        calls_of(&img, &p, &edits_of(&img, &p, vec![hook], &[]))
    };
    assert_eq!(hooked(at(2)), [at(2)], "the thunk's hook is passed by");
    assert_eq!(hooked(at(3)), [at(3)]);
    // (one kept, by the thunk's entry alone)
    for (kept, want) in [(at(2), at(2)), (at(3), at(3))] {
        let kept = BTreeSet::from([kept]);
        let f = Program::new(&img, &p, &NONE).keeping(&kept).lift(BASE).unwrap().body;
        assert_eq!(calls(&f), [want]);
    }
    // (to or from a setjmp owner)
    for owner in [at(2), at(3)] {
        let mut p = p.clone();
        p.setjmp_owners.insert(owner, vec![owner + 4]);
        assert_eq!(Program::new(&img, &p, &NONE).called(at(2)), at(2), "{owner:x}");
    }
    // (a B to no entry, which stops the guest there; and a function with more than its B)
    let mut q = p.clone();
    q.entries.remove(&at(3));
    assert_eq!(calls_of(&img, &q, &NONE), [at(2)]);
    let img = image(&[BL_FWD_8, RET, ADD_X0_1, B_FWD_4, RET]);
    assert_eq!(calls_of(&img, &plan(&[(at(0), 2), (at(2), 2), (at(4), 1)]), &NONE), [at(2)]);
}

#[test]
fn a_stub_that_reads_its_slot_is_not_passed_by() {
    let at = |i: u64| BASE + 4 * i;
    // (f0: bl t; ret. t: b STUB. The stub's slot held f as the game was built; a mod may point it elsewhere)
    let img = image(&[BL_FWD_8, RET, B_FWD_4, RET, RET]);
    let mut p = plan(&[(at(0), 2), (at(2), 1), (at(3), 1), (at(4), 1)]);
    p.plt.insert(at(3), cfg::plan::Plt { target: at(4), slot: BASE + 0x1000 });
    let live = Plan { live_slots: true, ..p.clone() };
    assert_eq!(calls_of(&img, &p, &NONE), [at(4)]);
    assert_eq!(calls_of(&img, &live, &NONE), [at(2)], "the thunk, whose jump goes to the stub");
    let t = Program::new(&img, &live, &NONE).lift(at(2)).unwrap().body;
    assert_eq!(terms(&t), vec![format!("jump tail f_{:08x}", at(3))]);
    let inputs = |p: &Plan| Program::new(&img, p, &NONE).inputs(BASE);
    assert_ne!(inputs(&live), inputs(&p));
    // (called itself: the stub, not what it held, nor what a thunk it held goes to)
    let img = image(&[BL_FWD_8, RET, RET, B_FWD_4, RET]);
    let mut p = plan(&[(at(0), 2), (at(2), 1), (at(3), 1), (at(4), 1)]);
    p.plt.insert(at(2), cfg::plan::Plt { target: at(3), slot: BASE + 0x1000 });
    assert_eq!(calls_of(&img, &p, &NONE), [at(4)]);
    p.live_slots = true;
    assert_eq!(calls_of(&img, &p, &NONE), [at(2)]);
    // (a thunk to a function of the game's own is passed by as ever)
    let img = image(&[BL_FWD_8, RET, B_FWD_4, RET]);
    let p = Plan { live_slots: true, ..plan(&[(at(0), 2), (at(2), 1), (at(3), 1)]) };
    assert_eq!(calls_of(&img, &p, &NONE), [at(3)]);
}

#[test]
fn where_a_thunk_goes_is_in_its_callers_inputs() {
    let at = |i: u64| BASE + 4 * i;
    let p = plan(&[(at(0), 2), (at(2), 1), (at(3), 1), (at(4), 1)]);
    let inputs = |thunk: u32, last: u32, e: &Edits| {
        let img = image(&[BL_FWD_8, RET, thunk, RET, last]);
        Program::new(&img, &p, e).inputs(BASE)
    };
    let before = inputs(B_FWD_4, RET, &NONE);
    assert_ne!(inputs(B_FWD_8, RET, &NONE), before, "the thunk's B goes elsewhere");
    assert_ne!(inputs(RET, RET, &NONE), before, "the thunk is one no more");
    let mut e = Edits::new();
    e.entry(at(2)).or_default().labels.insert(at(2));
    assert_ne!(inputs(B_FWD_4, RET, &e), before, "the thunk has an edit");
    assert_eq!(inputs(B_FWD_4, ADD_X0_1, &NONE), before, "another function's code");
}

#[test]
fn an_uncovered_instruction_stops_the_guest_there() {
    // (the build goes on: the word traps at its address when the guest reaches it)
    let img = image(&[FMADD_H, RET]);
    let p = plan(&[(BASE, 2)]);
    let l = Program::new(&img, &p, &NONE).lift(BASE).unwrap();
    assert_eq!(terms(&l.body), vec![format!("trap {BASE:#x} {FMADD_H:08x}")], "{}", l.body);
    // (and it is counted, for the lift's summary: a gap in the coverage shows in the build's log)
    assert_eq!(l.unsupported.len(), 1, "{:?}", l.unsupported);
}

// ---- the edits: each form on synthetic functions, verified, through the passes, and compiled by clang where found
// ----

use sites::{Arg, ArgType, Hook, Placed, Placement, Point, RegClass, Rule};

const BLR_X8: u32 = 0xd63f_0100; // blr x8

/// A placed site of this point and hook in the function at `entry`, holders as placement gives them.
fn site(name: &str, entry: u64, point: Point, hook: Hook, args: Vec<Arg>) -> Placed {
    Placed {
        name: name.into(),
        ident: sites::ident(name),
        entry,
        point,
        hook,
        args,
        holders: if point.pc().is_some() { vec![entry] } else { Vec::new() },
    }
}

/// The edits of these sites (no patches: a synthetic build; no entry hooks).
fn edits_of(img: &Image, p: &Plan, placed: Vec<Placed>, labels: &[(u64, u64)]) -> Edits {
    let mut placement = Placement { sites: placed, ..Placement::default() };
    for &(h, l) in labels {
        placement.labels.entry(h).or_default().insert(l);
    }
    let inputs = edits::Inputs { image: img, plan: p, placement: Some(&placement), entry_hooks: &[] };
    edits::plan_edits(&inputs).unwrap().edits
}

/// The function lifted with its edits, through the passes, each of its functions verified, and the whole compiled.
fn lifted(img: &Image, p: &Plan, e: &Edits, entry: u64) -> Lifted {
    let mut l = Program::new(img, p, e).lift(entry).unwrap();
    for f in l.functions_mut() {
        f.verify().unwrap_or_else(|err| panic!("{err}\n{f}"));
        passes::share_marks(f);
        passes::simplify(f);
        f.verify().unwrap_or_else(|err| panic!("after the passes: {err}\n{f}"));
    }
    let mut m = llvm::Module::new(llvm::Options::default());
    for f in l.functions() {
        m.add(f, llvm::Runs::default());
    }
    compiles(&m.finish());
    l
}

/// The clang the tests compile and run with; a test fails without one, unless `LONGSHOT_NO_CLANG=1` says to pass over
/// what needs it.
fn clang() -> Option<&'static str> {
    let found = ["clang", "clang-23"]
        .into_iter()
        .find(|c| std::process::Command::new(c).arg("--version").output().is_ok_and(|o| o.status.success()));
    if found.is_none() && std::env::var("LONGSHOT_NO_CLANG").as_deref() != Ok("1") {
        panic!("no clang to compile the lifted IR with (LONGSHOT_NO_CLANG=1 passes over these checks)");
    }
    found
}

/// Functions of these words, a RET after each, taken through `passes` after the lift: their module's text and their names.
fn module_of<const N: usize>(
    funcs: &[[u32; N]],
    dynamic_denormals: bool,
    mut passes: impl FnMut(&mut Function),
) -> (String, Vec<String>) {
    let words: Vec<u32> = funcs.iter().flat_map(|f| f.iter().copied().chain([RET])).collect();
    let (img, n) = (image(&words), N as u64 + 1);
    let entries: Vec<u64> = (0..funcs.len() as u64).map(|i| BASE + 4 * n * i).collect();
    let p = plan(&entries.iter().map(|&e| (e, n)).collect::<Vec<_>>());
    let mut m = llvm::Module::new(llvm::Options {
        polls: false,
        mark_bitmap: false,
        dirty_pages: 4096,
        dynamic_denormals,
        ..llvm::Options::default()
    });
    for &e in &entries {
        let mut f = Program::new(&img, &p, &NONE).lift(e).unwrap().body;
        passes(&mut f);
        f.verify().unwrap();
        m.add(&f, llvm::Runs::default());
    }
    (m.finish(), entries.iter().map(|e| format!("f_{e:x}")).collect())
}

/// C that gives a lifted function its context (rt/a64.h's `a64_ctx_bias`), for a harness that declares it with a
/// `Ctx *`.
fn biased_in() -> String {
    format!("#define IN(c) ((Ctx *)((char *)(c) + {}))\n", llvm::abi::CTX_BIAS)
}

/// A folder of [`module_of`]'s text (f.ll) and of a C program (h.c) that calls its functions: FUNCTIONS in it stands for
/// their declarations and `fns`, their table.
struct Harness {
    dir: std::path::PathBuf,
    clang: &'static str,
}

impl Harness {
    fn new(name: &str, c: &str, (text, names): &(String, Vec<String>)) -> Option<Harness> {
        let clang = clang()?;
        let dir = std::env::temp_dir().join(format!("longshot-builder-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let decls: String = names.iter().map(|n| format!("void {n}(Ctx *);\n")).collect();
        let table = format!("{}{decls}static void (*const fns[])(Ctx *) = {{{}}};", biased_in(), names.join(", "));
        std::fs::write(dir.join("f.ll"), llvm::for_clang(text.clone(), clang)).unwrap();
        std::fs::write(dir.join("h.c"), c.replace("FUNCTIONS", &table)).unwrap();
        Some(Harness { dir, clang })
    }

    fn clang(&self, args: &[&str]) {
        let mut c = std::process::Command::new(self.clang);
        let built = c.current_dir(&self.dir).arg("-Wno-override-module").args(args).output().unwrap();
        assert!(built.status.success(), "{args:?}: {}", String::from_utf8_lossy(&built.stderr));
    }

    /// The program, compiled with these flags, finds nothing.
    fn run(&self, flags: &[&str]) {
        self.clang(&[flags, &["h.c", "f.ll", "-o", "t.exe"]].concat());
        let ran = std::process::Command::new(self.dir.join("t.exe")).output().unwrap();
        assert!(ran.status.success(), "{flags:?}:\n{}", String::from_utf8_lossy(&ran.stdout));
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_low_lane_write_keeps_the_saved_upper_lane_in_the_result() {
    // The wrapper gives its private callee V1 in V8. The callee saves and reloads Q8,
    // substitutes X0 for D8 and returns the combined vector in Q0. It need only restore D8.
    let img = image(&[
        0xd100_83ff, // sub sp, sp, #32
        0x3d80_03e8, // str q8, [sp]
        0xf900_0bfe, // str x30, [sp, #16]
        0x4ea1_1c28, // mov v8.16b, v1.16b
        0x9400_0007, // bl callee
        0x9e66_0100, // fmov x0, d8
        0xf940_0bfe, // ldr x30, [sp, #16]
        0x3dc0_03e8, // ldr q8, [sp]
        0x4ea8_1d02, // mov v2.16b, v8.16b (check the wrapper's own save)
        0x9100_83ff, // add sp, sp, #32
        RET,
        0xd100_43ff, // callee: sub sp, sp, #16
        0x3d80_03e8, // str q8, [sp]
        0x3dc0_03e8, // ldr q8, [sp]
        0x4e08_3d09, // mov x9, v8.d[0]
        0x4e08_1c08, // mov v8.d[0], x0
        0x4ea8_1d00, // mov v0.16b, v8.16b
        0x4e08_1d28, // mov v8.d[0], x9
        0xaa1f_03e9, // mov x9, xzr (keep no other use of the reload live)
        0x9100_43ff, // add sp, sp, #16
        RET,
    ]);
    let callee = BASE + 11 * 4;
    let p = plan(&[(BASE, 11), (callee, 10)]);
    let prog = Program::new(&img, &p, &NONE);
    let fs = [BASE, callee].map(|entry| {
        let mut f = prog.lift(entry).unwrap().body;
        passes::share_marks(&mut f);
        passes::simplify(&mut f);
        f.verify().unwrap();
        f
    });
    let shapes = fs.iter().map(|f| (f.entry, llvm::Shape::of(f, true))).collect();
    let mut m = llvm::Module::new(llvm::Options { polls: false, ..Default::default() });
    m.set_summaries(std::sync::Arc::new(llvm::summarize_all(&shapes, &Default::default())));
    for f in &fs {
        m.add(f, llvm::Runs::default());
    }
    let check = r#"
#include "a64.h"
#include <stdio.h>
FUNCTIONS
int main(void) {
    Ctx c = {0};
    _Alignas(16) uint64_t stack[6] = {0};
    uint64_t sp = (uintptr_t)(stack + 6) - A64_HOST_BASE;
    c.x[31] = sp;
    c.x[0] = 1;
    c.vreg[1][0] = 2; c.vreg[1][1] = 3;
    c.vreg[8][0] = 4; c.vreg[8][1] = 5;
    fns[0](IN(&c));
    if (c.vreg[0][0] != 1 || c.vreg[0][1] != 3) {
        printf("returned Q0 = {%llu, %llu}, expected {1, 3}\n",
               (unsigned long long)c.vreg[0][0], (unsigned long long)c.vreg[0][1]);
        return 1;
    }
    if (c.x[0] != 2 || c.vreg[2][0] != 4 || c.vreg[2][1] != 5 || c.x[31] != sp) {
        puts("D8 or the wrapper's saved Q8 or SP changed");
        return 2;
    }
    return 0;
}
"#;
    let Some(h) = Harness::new("saved-lanes", check, &(m.finish(), vec![fs[0].name()])) else { return };
    h.run(&["-O2", "-I", concat!(env!("CARGO_MANIFEST_DIR"), "/../../rt")]);
}

/// That clang compiles `text` at -O2.
fn compiles(text: &str) {
    let Some(clang) = clang() else { return };
    // (a folder of each call's own: tests run at once)
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("longshot-builder-edits-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ll = dir.join("t.ll");
    std::fs::write(&ll, llvm::for_clang(text.into(), clang)).unwrap();
    let out = std::process::Command::new(clang)
        .args(["-c", "-O2", "-Wno-override-module", "-mcx16"])
        .arg(&ll)
        .arg("-o")
        .arg(dir.join("t.o"))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{}\n{text}", String::from_utf8_lossy(&out.stderr));
}

fn arg(class: RegClass, reg: u8, ty: ArgType, name: &str) -> Arg {
    Arg { class, reg, ty, name: Some(name.into()) }
}

/// The flag test and the callback call of site `ident`, as the dump prints them.
fn hooks(f: &Function, ident: &str) -> (usize, usize) {
    let text = f.to_string();
    (
        text.matches(&format!("host load i8 @hos_site_on_{ident}")).count(),
        text.matches(&format!("host call [hos_site_fn_{ident}](ctx)")).count(),
    )
}

#[test]
fn an_entry_site_runs_once_per_call_not_on_a_loop_back_to_the_entry() {
    // (add x0, x0, #1; b back to the entry)
    let img = image(&[ADD_X0_1, B_BACK_4]);
    let p = plan(&[(BASE, 2)]);
    let e = edits_of(
        &img,
        &p,
        vec![site("t.entry", BASE, Point::Entry { can_return: false }, Hook::Callback, vec![])],
        &[],
    );
    let f = lifted(&img, &p, &e, BASE).body;
    assert_eq!(hooks(&f, "t_entry"), (1, 1), "{f}");
    assert_ne!(f.start, BlockId(0), "the hook's own head block: {f}");
    assert!(!f.block(f.start).guest_start, "{f}");
    // (the loop goes back to the guest's entry block, past the hook)
    assert!(f.to_string().contains("jump b0 (poll)"), "{f}");
}

#[test]
fn an_entry_site_that_can_return_returns_on_its_answer() {
    let img = image(&[ADD_X0_1, RET]);
    let p = plan(&[(BASE, 2)]);
    let e =
        edits_of(&img, &p, vec![site("t.skip", BASE, Point::Entry { can_return: true }, Hook::Callback, vec![])], &[]);
    let f = lifted(&img, &p, &e, BASE).body;
    let text = f.to_string();
    assert_eq!(hooks(&f, "t_skip"), (1, 1), "{f}");
    assert!(text.contains("cmp ne"), "the answer tested: {f}");
    assert_eq!(text.matches("  return").count(), 2, "the hook's return and the function's own: {f}");
}

#[test]
fn a_return_site_wraps_the_body_and_hooks_after_it() {
    // (b to another entry: a tail call, which comes back to the wrapper too)
    let img = image(&[B_FWD_8, RET, RET]);
    let p = plan(&[(BASE, 1), (BASE + 8, 1)]);
    let e = edits_of(&img, &p, vec![site("t.done", BASE, Point::Return, Hook::Callback, vec![])], &[]);
    let l = lifted(&img, &p, &e, BASE);
    assert_eq!(l.body.name(), format!("f_1{BASE:08x}"));
    let w = l.wrapper.expect("a wrapper");
    assert_eq!(w.name(), format!("f_{BASE:08x}"));
    assert!(w.wrapper);
    let text = w.to_string();
    let body_call = text.find(&format!("host call f_1{BASE:08x}(lifted ctx)")).expect("the body called");
    let hook = text.find("host call [hos_site_fn_t_done](ctx)").expect("the hook");
    assert!(body_call < hook, "{w}");
    assert_eq!(hooks(&l.body, "t_done"), (0, 0));
}

#[test]
fn an_after_site_runs_after_its_instruction() {
    let img = image(&[ADD_X0_1, RET]);
    let p = plan(&[(BASE, 2)]);
    let e = edits_of(&img, &p, vec![site("t.after", BASE, Point::After { pc: BASE }, Hook::Callback, vec![])], &[]);
    let f = lifted(&img, &p, &e, BASE).body;
    let text = f.to_string();
    assert!(text.find("set x0").unwrap() < text.find("host load i8 @hos_site_on_t_after").unwrap(), "{f}");
    // (the add's x0 goes to the context for the callback: the host call reads every location)
    assert_eq!(hooks(&f, "t_after"), (1, 1));
}

#[test]
fn a_before_site_at_a_branch_target_runs_on_every_way_into_it() {
    // (cbz x0 to +8; add; ret at +8: both the fall-through and the branch reach the hook first)
    let img = image(&[CBZ_X0_8, ADD_X0_1, RET]);
    let p = plan(&[(BASE, 3)]);
    let e =
        edits_of(&img, &p, vec![site("t.before", BASE, Point::Before { pc: BASE + 8 }, Hook::Callback, vec![])], &[]);
    let f = lifted(&img, &p, &e, BASE).body;
    let ret_block = f.blocks().find(|(_, b)| b.pc == BASE + 8 && b.guest_start).map(|(id, _)| id).unwrap();
    // (that block holds the hook's flag test: control reaches the ret's code only through it)
    let first = f.block(ret_block);
    assert!(first.insts.iter().any(|&v| matches!(f.inst(v).op, Op::HostLoad { .. })), "{f}");
    assert_eq!(hooks(&f, "t_before"), (1, 1));
}

#[test]
fn a_replaced_instruction_runs_only_while_its_site_is_off() {
    let img = image(&[ADD_X0_1, RET]);
    let p = plan(&[(BASE, 2)]);
    let e = edits_of(
        &img,
        &p,
        vec![site("t.swap", BASE, Point::Replace { pc: BASE, callee: None }, Hook::Callback, vec![])],
        &[],
    );
    let f = lifted(&img, &p, &e, BASE).body;
    assert_eq!(hooks(&f, "t_swap"), (1, 1), "{f}");
    // (the add in a block of its own, the else; no x30 for a plain instruction)
    let add = f.blocks().find(|(_, b)| b.insts.iter().any(|&v| matches!(f.inst(v).op, Op::Bin(mir::BinOp::Add, ..))));
    let (_, add) = add.expect("the add kept");
    assert!(!add.insts.iter().any(|&v| matches!(f.inst(v).op, Op::HostCall { .. })), "{f}");
    assert!(!f.to_string().contains("set x30"), "{f}");
}

#[test]
fn a_replaced_call_gets_its_return_address_and_callee() {
    // (bl to +8, an entry; ret)
    let img = image(&[BL_FWD_8, RET, RET]);
    let p = plan(&[(BASE, 2), (BASE + 8, 1)]);
    let e = edits_of(
        &img,
        &p,
        vec![site("t.call", BASE, Point::Replace { pc: BASE, callee: Some(BASE + 8) }, Hook::Callback, vec![])],
        &[],
    );
    let f = lifted(&img, &p, &e, BASE).body;
    let text = f.to_string();
    assert!(text.contains("host store @hos_site_callee"), "{f}");
    assert_eq!(text.matches(&format!("call f_{:08x}", BASE + 8)).count(), 1, "the call itself kept, off: {f}");
    let on_block = f
        .blocks()
        .find(|(_, b)| b.insts.iter().any(|&v| matches!(f.inst(v).op, Op::HostStore { .. })))
        .map(|(_, b)| b)
        .unwrap();
    let sets_link = on_block.insts.iter().any(|&v| matches!(f.inst(v).op, Op::Set(Loc::X(30), _)));
    assert!(sets_link, "x30 set before the callback: {f}");
}

#[test]
fn a_devirtualised_blr_compares_the_address_it_was_seen_with_and_calls_the_function_it_leads_to() {
    // (f0: blr x8; its usual target a PLT stub at +12, whose slot holds f1 at +16)
    let img = image(&[BLR_X8, RET, RET, RET, RET]);
    let mut p = plan(&[(BASE, 2), (BASE + 12, 1), (BASE + 16, 1)]);
    let (stub, f1) = (BASE + 12, BASE + 16);
    p.plt.insert(stub, cfg::plan::Plt { target: f1, slot: BASE + 8 });
    p.devirt.insert(BASE, stub);
    let l = lifted(&img, &p, &NONE, BASE);
    assert!(l.body.to_string().contains(&format!("usually {stub:#x}: f_{f1:08x}")), "{}", l.body);
    let mut m = llvm::Module::new(llvm::Options::default());
    m.add(&l.body, llvm::Runs::default());
    let text = m.finish();
    assert!(
        text.contains(&format!(", {stub}\n")) && text.contains(&format!("call void @f_{f1:08x}(ptr %c)")),
        "{text}"
    );
    assert!(!text.contains(&format!(", {f1}\n")), "compared with the stub's function: {text}");
    // (a usual target that is a function: compared and called as it is)
    p.devirt.insert(BASE, f1);
    let f = lifted(&img, &p, &NONE, BASE).body;
    assert!(f.to_string().contains(&format!("usually f_{f1:08x}")), "{f}");
    // (one whose function is not lifted: no direct call)
    p.plt.insert(stub, cfg::plan::Plt { target: BASE + 0x1000, slot: BASE + 8 });
    p.devirt.insert(BASE, stub);
    let f = lifted(&img, &p, &NONE, BASE).body;
    assert!(!f.to_string().contains("usually"), "{f}");
}

/// With no mod's code module, what an import slot holds as the game runs matters only to a stub that code branches into:
/// one that is a function of its own (a BL's target) is followed as the game is built, so a slot rewritten later is not
/// looked at.
#[test]
fn a_called_import_stub_does_not_read_its_slot_and_a_branched_to_one_does() {
    const ADRP_X16: u32 = 0x9000_0010; // adrp x16, the page
    const LDR_X17_38: u32 = 0xf940_1e11; // ldr x17, [x16, #0x38]
    const ADD_X16_38: u32 = 0x9100_e210; // add x16, x16, #0x38
    const BR_X17: u32 = 0xd61f_0220;
    const BL_12: u32 = 0x9400_0003; // bl #12
    const B_12: u32 = 0x1400_0003; // b #12
    // (f0 at 0; the stub at +12, its slot at +0x38 holding the function at +28)
    let program = |first: u32| {
        let mut words = vec![first, RET, RET, ADRP_X16, LDR_X17_38, ADD_X16_38, BR_X17, RET];
        words.resize(0x38 / 4, 0);
        words.extend([(BASE + 28) as u32, 0]);
        image(&words)
    };
    let discovered = |img: &Image, entries: &[u64]| {
        let inputs = cfg::Inputs { entries: entries.iter().map(|e| BASE + e).collect(), ..Default::default() };
        cfg::discover(img, inputs)
    };
    let loads = |f: &Function| f.to_string().contains("load");

    let img = program(BL_12);
    let p = discovered(&img, &[0, 12, 28]);
    assert_eq!(p.plt.get(&(BASE + 12)).map(|s| (s.target, s.slot)), Some((BASE + 28, BASE + 0x38)));
    let caller = lifted(&img, &p, &NONE, BASE).body;
    assert!(caller.to_string().contains(&format!("call f_{:08x}", BASE + 28)) && !loads(&caller), "{caller}");
    let stub = lifted(&img, &p, &NONE, BASE + 12).body;
    assert!(!loads(&stub), "the stub itself, called through a pointer: {stub}");

    let img = program(B_12);
    let p = discovered(&img, &[0, 28]);
    assert!(p.plt.is_empty());
    let f = lifted(&img, &p, &NONE, BASE).body;
    assert!(loads(&f) && !f.to_string().contains(&format!("f_{:08x}", BASE + 28)), "{f}");
    // (and hands X16 and X17 on where a mod may change the slot)
    let live = Plan { live_slots: true, ..p.clone() };
    assert_eq!([&p, &live].map(|p| lifted(&img, p, &NONE, BASE).body.hands_on_ip), [false, true]);
    assert_ne!(Program::new(&img, &p, &NONE).inputs(BASE), Program::new(&img, &live, &NONE).inputs(BASE));
}

/// The C harness of [`with_a_mods_module_a_call_goes_where_the_import_slot_points`]: guest memory a mapping of its own,
/// the import slot in it, and the functions the lift made.
const SLOT_HARNESS: &str = r#"
#define _GNU_SOURCE
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
typedef struct { uint64_t x[32], pc; uint8_t nzcv[4]; int halted; uint64_t v[32][2]; uint8_t rest[864 - 784]; } Ctx;
#define IN(c) ((Ctx *)((char *)(c) + 128))   /* (a lifted function's argument: rt/a64.h a64_ctx_bias) */
uint8_t a64_dirty[4096 + 4096 / 256];
void f_80000000(Ctx *); void f_80000008(Ctx *); void f_8000000c(Ctx *); void f_80000014(Ctx *);
void f_80000024(Ctx *); void f_80000040(Ctx *); void f_80000048(Ctx *); void f_80000054(Ctx *);
void *a64_lookup(uint64_t t) {
    return t == 0x80000014 ? (void *)f_80000014 : t == 0x80000024 ? (void *)f_80000024
         : t == 0x80000040 ? (void *)f_80000040 : t == 0x80000048 ? (void *)f_80000048 : (void *)0;
}
/* (a site's c is its lifted caller's own argument, handed on as it is) */
static int misses;
static void go(Ctx *c, uint64_t t, uint64_t *site) {
    void *f = a64_lookup(t);
    misses++;
    *site = t << 32 | (uint32_t)((intptr_t)f - (intptr_t)&a64_lookup);   /* (rt/a64_rt.c: the site calls it itself next time) */
    ((void (*)(Ctx *))f)(c);
}
void a64_icall_site(Ctx *c, uint64_t t, uint64_t *site) { go(c, t, site); }
void a64_ijump_site(Ctx *c, uint64_t t, uint64_t *site) { go(c, t, site); }
static int bad;
static void check(const char *what, void (*f)(Ctx *), uint64_t want) {
    Ctx c; memset(&c, 0, sizeof c); c.x[8] = 0x80000014; c.x[16] = c.x[17] = 0xbad;   /* (the blr's register: the stub) */
    f(IN(&c));
#ifndef SLIM   /* (which leaves out a store that no one reads) */
    if (c.x[16] != 0x80000038) { printf("FAIL %s: x16 is not the slot\n", what); bad = 1; }
#endif
    if (c.x[0] != want) { printf("FAIL %s: x0 %d, not %d\n", what, (int)c.x[0], (int)want); bad = 1; }
}
static void all(uint64_t want) {
    for (int again = 0; again < 2; again++) {
        int before = misses;
        check("bl", f_80000000, want); check("b", f_80000008, want); check("blr", f_8000000c, want);
        check("the stub, through a pointer", f_80000014, want);
        if (again && misses != before) { puts("FAIL the second time, a site asked again"); bad = 1; }
    }
}
int main(void) {
    char *mem = mmap((void *)0x200080000000, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    if (mem == MAP_FAILED) { puts("FAIL no memory"); return 1; }
    uint64_t *slot = (uint64_t *)(mem + 0x38);
    *slot = 0x80000024; all(1);    /* as the game was built: its own function */
    *slot = 0x80000040; all(10);   /* the mod's */
    *slot = 0x80000048; all(0x70); /* another of the mod's, which tells its slots apart by x16 (and reads x17) */
    /* (and reached through a veneer that sets x17 alone: the x16 is its caller's) */
    Ctx c; memset(&c, 0, sizeof c); c.x[16] = c.x[17] = 0xbad;
    f_80000054(IN(&c));
    if (c.x[0] != 41 - 0x80000048ull + 0x80) { printf("FAIL a veneer: x0 %#llx\n", (unsigned long long)c.x[0]); bad = 1; }
    *slot = 0x80000024; all(1);    /* and put back */
    return bad;
}
"#;

/// A mod's code module points an import slot of the game at a function of its own: every way through the stub goes there
/// from then on, as on the console (#4410).
#[test]
fn with_a_mods_module_a_call_goes_where_the_import_slot_points() {
    const ADD_X0_10: u32 = 0x9100_2800; // add x0, x0, #10
    // (a bl, a b and a blr of the stub at +0x14; the game's function at +0x24, the slot at +0x38; the mod's at +0x40)
    let words = [
        0x9400_0005, // 0x00: bl #0x14
        RET,
        0x1400_0003, // 0x08: b #0xc
        BLR_X8,      // 0x0c
        RET,
        0x9000_0010, // 0x14: adrp x16, the page
        0xf940_1e11, // ldr x17, [x16, #0x38]
        0x9100_e210, // add x16, x16, #0x38
        0xd61f_0220, // br x17
        ADD_X0_1,    // 0x24
        RET,
        0,
        0,
        0,
        (BASE + 0x24) as u32, // 0x38
        0,
        ADD_X0_10, // 0x40
        RET,
        0xcb11_0200, // 0x48: sub x0, x16, x17
        0x9102_0000, // add x0, x0, #0x80
        RET,
        0xd280_0530, // 0x54: mov x16, #41
        0x9400_0002, // bl #8
        RET,
        0x9000_0011, // 0x60: a veneer: adrp x17, the page
        0xf940_1e31, // ldr x17, [x17, #0x38]
        0xd61f_0220, // br x17
    ];
    let mem: Vec<u8> = words.iter().flat_map(|w: &u32| w.to_le_bytes()).collect();
    let module = |name: &str, base: u64, size: u64| Module {
        name: name.into(),
        base,
        size,
        build_id: String::new(),
        segments: vec![Segment { name: ".text".into(), addr: base, size }],
    };
    let modules = vec![module("main", BASE, 0x40), module("mod0.subsdk9", BASE + 0x40, 0x2c)];
    let img = Image::new(BASE, mem, modules).unwrap();
    let entries = [0u64, 8, 0xc, 0x14, 0x24, 0x40, 0x48, 0x54, 0x60].map(|e| BASE + e);
    let mut p = cfg::discover(&img, cfg::Inputs { entries: entries.into(), ..Default::default() });
    assert!(p.plt.contains_key(&(BASE + 0x14)), "a stub of its own");
    // (a unit made with the callers going past the stub is not taken for one with them going through it)
    let built = Plan { live_slots: false, ..p.clone() };
    for (e, same) in [(0, false), (8, false), (0x14, false), (0x24, true)] {
        let key = |p: &Plan| Program::new(&img, p, &NONE).inputs(BASE + e);
        assert_eq!(key(&p) == key(&built), same, "{e:#x}: {}", key(&p));
    }
    // (a stub whose slot holds another stub goes to that one, which reads its own)
    let mut chain = p.clone();
    chain.plt.insert(BASE + 0x24, cfg::plan::Plt { target: BASE + 0x40, slot: BASE + 0x30 });
    let f = lifted(&img, &chain, &NONE, BASE + 0x14).body;
    assert!(f.to_string().contains(&format!("tail f_{:08x}", BASE + 0x24)), "{f}");
    p.devirt.insert(BASE + 0xc, BASE + 0x14);
    let opts = llvm::Options {
        polls: false,
        mark_bitmap: false,
        dirty_pages: 4096,
        memory_base: 0x2000_0000_0000,
        ..llvm::Options::default()
    };
    for e in entries {
        let text = lifted(&img, &p, &NONE, e).body.to_string();
        let direct = format!("f_{:08x}", BASE + 0x24);
        assert!(!text.contains(&direct) || e >= BASE + 0x14, "goes past the slot: {text}");
    }
    runs(&img, &p, &entries, opts, "import-slot", SLOT_HARNESS);
}

/// The functions at `entries` with the C program `c`, which finds nothing: as every register is stored where the state
/// leaves a function, and as the build does it (LONGSHOT_SLIM's parts, with the functions' summaries), with no profile,
/// as hot code made for size, as the busiest and as code that never ran.
fn runs(img: &Image, p: &Plan, entries: &[u64], opts: llvm::Options, name: &str, c: &str) {
    let ways = ["plain", "slim", "small", "busiest", "cold"];
    for (way, slim) in ways.map(|way| (way, if way == "plain" { llvm::Slim::default() } else { llvm::Slim::ON })) {
        let hot = matches!(way, "small" | "busiest");
        let mut m = llvm::Module::new(llvm::Options { slim, ..opts });
        let made = |&e: &u64| {
            let mut f = lifted(img, p, &NONE, e).body;
            passes::simplify(&mut f);
            f.verify().unwrap();
            f
        };
        let made: Vec<Function> = entries.iter().map(made).collect();
        if slim.summaries {
            let shapes = made.iter().map(|f| (f.entry, llvm::Shape::of(f, true))).collect();
            m.set_summaries(llvm::summarize_all(&shapes, &BTreeMap::new()).into());
        }
        if hot {
            m.split_cold(BTreeSet::new());
            m.share_helpers(true, 1 << 20, slim.cold_sites);
        }
        if way == "busiest" {
            m.set_speed_hot(entries.iter().copied().collect());
        }
        for f in &made {
            let blocks = f.blocks().filter(|(_, b)| b.guest_start).map(|(_, b)| (b.pc, 1000)).collect();
            let counts = profile::Function { entries: 1000, blocks, ..Default::default() };
            m.add(f, llvm::Runs { hash: 0, counts: hot.then_some(&counts), cold: way == "cold" });
        }
        if cfg!(all(target_arch = "x86_64", target_os = "linux"))
            && let Some(h) = Harness::new(&format!("{name}-{way}"), c, &(m.finish(), Vec::new()))
        {
            h.run(&["-O1", "-pthread", if slim.summaries { "-DSLIM" } else { "-DPLAIN" }]);
        }
    }
}

/// The C harness of [`a_setjmp_owner_put_in_an_import_slot_has_its_longjmps_come_back`], before and after the game's own
/// host/hos_setjmp.c. The guest's setjmp keeps X30 at X1, and its longjmp jumps back there with 1.
const SETJMP_HARNESS: [&str; 2] = [
    r#"
#define _GNU_SOURCE
#include <pthread.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
typedef struct { uint64_t x[32], pc; uint8_t nzcv[4]; int halted; uint64_t v[32][2]; uint8_t rest[864 - 784]; } Ctx;
#define IN(c) ((Ctx *)((char *)(c) + 128))   /* (a lifted function's argument: rt/a64.h a64_ctx_bias) */
#define OUT(c) ((Ctx *)((char *)(c) - 128))
typedef int32_t LONG;
#define InterlockedIncrement(p) __atomic_add_fetch(p, 1, __ATOMIC_SEQ_CST)
typedef pthread_rwlock_t SRWLOCK;
#define SRWLOCK_INIT PTHREAD_RWLOCK_INITIALIZER
#define AcquireSRWLockShared pthread_rwlock_rdlock
#define ReleaseSRWLockShared pthread_rwlock_unlock
#define AcquireSRWLockExclusive pthread_rwlock_wrlock
#define ReleaseSRWLockExclusive pthread_rwlock_unlock
#define hos_log(...) ((void)0)
void a64_ijump_hook(Ctx *c, uint64_t target);
"#,
    r#"
uint8_t a64_dirty[4096 + 4096 / 256];
#define FNS(X) X(80000000) X(8000000c) X(80000014) X(80000024) X(80000030) X(80000038) X(80000040) X(80000048)     X(80000060) X(80000064) \
    X(800000c0) X(800000cc) X(800000d0)
#define DECLARE(a) void f_##a(Ctx *);
FNS(DECLARE)
void *a64_lookup(uint64_t t) {
#define IS(a) if (t == 0x##a) return (void *)f_##a;
    FNS(IS)
    return 0;
}
void a64_icall(Ctx *c, uint64_t t) {
    void (*f)(Ctx *) = (void (*)(Ctx *))a64_lookup(t);
    if (f) { f(IN(c)); return; }
    printf("FAIL a jump to %#llx\n", (unsigned long long)t); exit(1);
}
void a64_icall_site(Ctx *c, uint64_t t, uint64_t *site) { (void)site; a64_icall(OUT(c), t); }
void a64_ijump_site(Ctx *c, uint64_t t, uint64_t *site) { (void)site; a64_ijump_hook(OUT(c), t); a64_icall(OUT(c), t); }
static int traps, bad;
void a64_trap(Ctx *c, uint64_t pc, uint32_t insn) {
    (void)c;
    if (pc == 0x80000020 && insn == 0xd61f0220) { traps++; return; }   /* (the stub's br) */
    printf("FAIL the guest stopped at %#llx\n", (unsigned long long)pc); bad = 1;   /* (after its bl longjmp) */
}
static void check(const char *what, void (*f)(Ctx *), uint64_t want) {
    Ctx c; memset(&c, 0, sizeof c); c.x[1] = 0x80000100; c.x[8] = 0x80000014; c.x[19] = 5;
    f(IN(&c));
    if (c.x[0] != want) { printf("FAIL %s: x0 %d, not %d\n", what, (int)c.x[0], (int)want); bad = 1; }
    if (hos_setjmp_depth(&c)) { printf("FAIL %s: a slot is left\n", what); bad = 1; }
}
int main(void) {
    char *mem = mmap((void *)0x200080000000, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    if (mem == MAP_FAILED) { puts("FAIL no memory"); return 1; }
    uint64_t *slot = (uint64_t *)(mem + 0xf8);
    /* (the function's own 5 in x19 + 7 once its longjmp came back, then the caller's + 100 once) */
    *slot = BUILT; check("a bl, as built", f_80000000, BUILT_GIVES);
    *slot = LATER; check("a bl", f_80000000, LATER_GIVES);
    if (traps != TRAPS) { printf("FAIL %d traps\n", traps); bad = 1; }
    if (!TRAPS) { check("a blr", f_8000000c, LATER_GIVES); check("the stub", f_80000014, LATER_GIVES - 100); }
    if (!TRAPS) check("a b of a stub that is only branched into", f_800000c0, LATER_GIVES);
    *slot = BUILT; check("put back", f_80000000, BUILT_GIVES);
    return bad;
}
"#,
];

/// A function that calls setjmp put in an import slot as the game runs: its longjmps come back to it, in the frame of
/// its own call, as those of the one the slot held at the build do, and of no other.
#[test]
fn a_setjmp_owner_put_in_an_import_slot_has_its_longjmps_come_back() {
    const ADD_X0_100: u32 = 0x9101_9000; // add x0, x0, #100
    // (an owner: bl setjmp; cbnz x0, #12; bl longjmp; udf; add x0, x19, #7; ret)
    let owner = |at: u32| {
        let bl = |from: u32, to: u32| 0x9400_0000 | (to.wrapping_sub(from) >> 2 & 0x3ff_ffff);
        [bl(at, 0x30), 0xb500_0060, bl(at + 8, 0x38), 0, 0x9100_1e60, RET]
    };
    let mut words = vec![
        0x9400_0005, // 0x00: bl #0x14
        ADD_X0_100,
        RET,
        BLR_X8, // 0x0c
        ADD_X0_100,
    ];
    words[4] = 0x17ff_fffd; // 0x10: b #-12 (the add at +4)
    words.extend([
        0x9000_0010, // 0x14: adrp x16, the page
        0xf940_7e11, // ldr x17, [x16, #0xf8]
        0x9103_e210, // add x16, x16, #0xf8
        0xd61f_0220, // br x17
        ADD_X0_1,    // 0x24: a plain function
        RET,
        0,
        0xf900_003e, // 0x30: setjmp: str x30, [x1]
        0x1400_0003, // b #12 (0x40)
        0xf940_003e, // 0x38: longjmp: ldr x30, [x1]
        0x1400_0003, // b #12 (0x48)
        0xd280_0000, // 0x40: mov x0, #0
        RET,
        0xd280_0020, // 0x48: mov x0, #1
        0xd61f_03c0, // br x30
        0,
        0,
        0,
        0,
    ]);
    words.extend(owner(0x60));
    words.resize(0xc0 / 4, 0);
    words.extend([
        0x9400_0003, // 0xc0: bl #12
        ADD_X0_100,
        RET,
        0x1400_0001, // 0xcc: b #4
        0x9000_0010, // 0xd0: another stub of that slot, no call's target
        0xf940_7e11,
        0x9103_e210,
        0xd61f_0220,
    ]);
    words.resize(0xf8 / 4, 0);
    let module = |name: &str, base: u64, size: u64| Module {
        name: name.into(),
        base,
        size,
        build_id: String::new(),
        segments: vec![Segment { name: ".text".into(), addr: base, size }],
    };
    let modules = |owner_is_mods: bool| {
        let main = if owner_is_mods { 0x60 } else { 0x78 };
        vec![module("main", BASE, main), module("mod0.subsdk9", BASE + main, 0x100 - main)]
    };
    let entries = [0u64, 0xc, 0x14, 0x24, 0x30, 0x38, 0x40, 0x48, 0x60, 0xc0, 0xcc].map(|e| BASE + e);
    let names = std::collections::HashMap::from([(BASE + 0x30, "setjmp".to_string())]);
    let opts = llvm::Options {
        polls: false,
        mark_bitmap: false,
        dirty_pages: 4096,
        memory_base: 0x2000_0000_0000,
        ..llvm::Options::default()
    };
    // (the host's own code, without the headers the harness stands in for)
    let host = include_str!("../../../../host/hos_setjmp.c");
    let host: String = host.lines().filter(|l| !l.starts_with("#include")).map(|l| format!("{l}\n")).collect();
    // (the owner a mod's, put in the slot later; the game's own, there as built, with the plain one put there later; and
    // the game's own put there later, which the stub stops at)
    for (name, mods, built, later, traps) in
        [("mods", true, 0x24u32, 0x60u32, 0), ("built", false, 0x60, 0x24, 0), ("games", false, 0x24, 0x60, 1)]
    {
        let mut words = words.clone();
        words.extend([BASE as u32 + built, 0]);
        let mem: Vec<u8> = words.iter().flat_map(|w: &u32| w.to_le_bytes()).collect();
        let img = Image::new(BASE, mem, modules(mods)).unwrap();
        let p =
            cfg::discover(&img, cfg::Inputs { entries: entries.into(), names: names.clone(), ..Default::default() });
        assert_eq!(p.setjmp_owners, BTreeMap::from([(BASE + 0x60, vec![BASE + 0x64])]));
        assert_eq!((p.live_slots, p.mod_setjmp), (true, mods));
        let key = |p: &Plan| Program::new(&img, p, &NONE).inputs(BASE + 0x14);
        assert_ne!(key(&p), key(&Plan { mod_setjmp: !mods, ..p.clone() }), "the stub's code follows it");
        assert_ne!(key(&p), key(&Plan { setjmp_owners: BTreeMap::new(), ..p.clone() }), "and the owners");
        let gives = |at: u32| if at == 0x60 { if traps == 1 { 100 } else { 112 } } else { 101 };
        let defines = format!(
            "#define BUILT {:#x}\n#define LATER {:#x}\n#define BUILT_GIVES {}\n#define LATER_GIVES {}\n#define TRAPS \
             {traps}\n",
            BASE as u32 + built,
            BASE as u32 + later,
            gives(built),
            gives(later)
        );
        let c = format!("{}{host}{defines}{}", SETJMP_HARNESS[0], SETJMP_HARNESS[1]);
        let all: Vec<u64> = p.functions.keys().copied().collect();
        runs(&img, &p, &all, opts, &format!("setjmp-slot-{name}"), &c);
    }
}

/// The C harness of [`a_jump_to_a_setjmp_owner_has_its_longjmps_come_back`], after [`SETJMP_HARNESS`]'s start and
/// host/hos_setjmp.c. FNS stands for the functions' addresses, LIVE for whether the stub reads its slot.
const SETJMP_JUMPS_HARNESS: &str = r#"
uint8_t a64_dirty[4096 + 4096 / 256];
#define DECLARE(a) void f_##a(Ctx *);
FNS(DECLARE)
void *a64_lookup(uint64_t t) {
#define IS(a) if (t == 0x##a) return (void *)f_##a;
    FNS(IS)
    return 0;
}
static int bad;
void a64_icall(Ctx *c, uint64_t t) {
    void (*f)(Ctx *) = (void (*)(Ctx *))a64_lookup(t);
    if (f) { f(IN(c)); return; }
    printf("FAIL a jump to %#llx\n", (unsigned long long)t); exit(1);
}
void a64_icall_site(Ctx *c, uint64_t t, uint64_t *site) { (void)site; a64_icall(OUT(c), t); }
void a64_ijump_site(Ctx *c, uint64_t t, uint64_t *site) { (void)site; a64_ijump_hook(OUT(c), t); a64_icall(OUT(c), t); }
void a64_trap(Ctx *c, uint64_t pc, uint32_t insn) {
    (void)c, (void)insn;
    printf("FAIL the guest stopped at %#llx\n", (unsigned long long)pc); bad = 1;   /* (after its bl longjmp) */
}
/* (the owner gives its x19, 7, once its longjmp came back; the caller adds its own, 5) */
static void check(const char *what, void (*f)(Ctx *), uint64_t x0) {
    Ctx c; memset(&c, 0, sizeof c);
    c.x[0] = x0; c.x[1] = 0x80000800; c.x[8] = 0x80000014; c.x[19] = 77; c.x[31] = 0x80000f00;
    f(IN(&c));
    if (c.x[0] != 12) { printf("FAIL %s: x0 %d, not 12\n", what, (int)c.x[0]); bad = 1; }
    if (hos_setjmp_depth(&c)) { printf("FAIL %s: a slot is left\n", what); bad = 1; }
}
int main(void) {
    char *mem = mmap((void *)0x200080000000, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    if (mem == MAP_FAILED) { puts("FAIL no memory"); return 1; }
    uint64_t *slot = (uint64_t *)(mem + 0x1f8);
    check("a bl", f_80000070, 0);
    check("a bl of a b", f_80000080, 0);
    check("a bl of code that ends in a b", f_80000090, 0);
    check("a bl of a cbz", f_800000a0, 0);
    check("a bl of code that runs on into it", f_800000b0, 0);
    check("a loop of jumps between two functions, longer than the host's stack", f_800000c0, 3000000);
    if (!LIVE) return bad;
    static const uint64_t held[] = {0x80000100, 0x80000140, 0x80000148};
    for (int i = 0; i < 3; i++) {
        *slot = held[i];
        printf("the slot holds %#llx\n", (unsigned long long)held[i]);
        check("a bl of the stub", f_80000060, 0);
        check("a blr of the stub", f_80000050, 0);
    }
    return bad;
}
"#;

/// A function that jumps to one that calls setjmp, as compiled code ends in a call: its longjmps come back to it, with
/// a mod's module or without, and where an import slot holds the function that jumps.
#[test]
fn a_jump_to_a_setjmp_owner_has_its_longjmps_come_back() {
    const X19_5: u32 = 0xd280_00b3; // mov x19, #5
    const ADD_X0_X19: u32 = 0x8b13_0000; // add x0, x0, x19
    const X9_0: u32 = 0xd280_0009; // mov x9, #0
    let b = |from: u32, to: u32| 0x1400_0000 | (to.wrapping_sub(from) >> 2 & 0x3ff_ffff);
    let bl = |from: u32, to: u32| b(from, to) | 0x8000_0000;
    let caller = |at: u32, to: u32| [X19_5, bl(at + 4, to), ADD_X0_X19, RET];
    let mut words = vec![0u32; 0x200 / 4];
    let mut put = |at: u32, code: &[u32]| words[at as usize / 4..][..code.len()].copy_from_slice(code);
    put(0x14, &[0x9000_0010, 0xf940_fe11, 0x9107_e210, 0xd61f_0220]); // an import stub of the slot at 0x1f8
    put(0x24, &[ADD_X0_1, RET]);
    put(0x30, &[0xa900_7833, 0xd280_0000, RET]); // setjmp: stp x19, x30, [x1]; mov x0, #0; ret
    put(0x40, &[0xa940_7833, 0xd280_0020, 0xd61f_03c0]); // longjmp: ldp x19, x30, [x1]; mov x0, #1; br x30
    put(0x50, &[X19_5, BLR_X8, ADD_X0_X19, RET]);
    put(0x60, &caller(0x60, 0x14));
    put(0x70, &caller(0x70, 0x100));
    put(0x80, &caller(0x80, 0x140));
    put(0x90, &caller(0x90, 0x148));
    put(0xa0, &caller(0xa0, 0x150));
    put(0xb0, &caller(0xb0, 0xfc));
    put(0xc0, &caller(0xc0, 0x180));
    put(0xfc, &[X9_0]); // (into the owner)
    // the owner: stp x19, x30, [sp, #-16]!; mov x19, #7; bl setjmp; cbnz x0, #12; bl longjmp; udf; mov x0, x19;
    // ldp x19, x30, [sp], #16; ret
    let (setjmp, longjmp) = (bl(0x108, 0x30), bl(0x110, 0x40));
    put(0x100, &[0xa9bf_7bf3, 0xd280_00f3, setjmp, 0xb500_0060, longjmp, 0, 0xaa13_03e0, 0xa8c1_7bf3, RET]);
    put(0x140, &[b(0x140, 0x100)]);
    put(0x148, &[X9_0, b(0x14c, 0x100)]);
    put(0x150, &[0xb4ff_fd80, RET]); // cbz x0, the owner
    // an owner that jumps round to its caller X0 times: sub x0, x0, #1; cbz x0, #8; b the caller; mov x9, x30;
    // bl setjmp; mov x30, x9; mov x0, #7; ret
    let (keep, back) = (0xaa1e_03e9, 0xaa09_03fe);
    put(0x160, &[0xd100_0400, 0xb400_0040, b(0x168, 0x180), keep, bl(0x170, 0x30), back, 0xd280_00e0, RET]);
    put(0x180, &[b(0x180, 0x160)]);
    words[0x1f8 / 4] = BASE as u32 + 0x24;
    let mem: Vec<u8> = words.iter().flat_map(|w: &u32| w.to_le_bytes()).collect();
    let module = |name: &str, base: u64, size: u64| Module {
        name: name.into(),
        base,
        size,
        build_id: String::new(),
        segments: vec![Segment { name: ".text".into(), addr: base, size }],
    };
    let entries: [u64; 19] = [
        0x14, 0x24, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80, 0x90, 0xa0, 0xb0, 0xc0, 0xfc, 0x100, 0x140, 0x148, 0x150,
        0x160, 0x180,
    ];
    let entries = entries.map(|e| BASE + e);
    let names = std::collections::HashMap::from([(BASE + 0x30, "setjmp".to_string())]);
    let opts = llvm::Options {
        polls: false,
        mark_bitmap: false,
        dirty_pages: 4096,
        memory_base: 0x2000_0000_0000,
        ..llvm::Options::default()
    };
    let host = include_str!("../../../../host/hos_setjmp.c");
    let host: String = host.lines().filter(|l| !l.starts_with("#include")).map(|l| format!("{l}\n")).collect();
    for live in [false, true] {
        let modules = match live {
            true => vec![module("main", BASE, 0xf0), module("mod0.subsdk9", BASE + 0xf0, 0x110)],
            false => vec![module("main", BASE, 0x200)],
        };
        let img = Image::new(BASE, mem.clone(), modules).unwrap();
        let p =
            cfg::discover(&img, cfg::Inputs { entries: entries.into(), names: names.clone(), ..Default::default() });
        assert_eq!(
            p.setjmp_owners,
            BTreeMap::from([(BASE + 0x100, vec![BASE + 0x10c]), (BASE + 0x160, vec![BASE + 0x174])])
        );
        assert_eq!((p.live_slots, p.mod_setjmp), (live, live));
        let all: Vec<u64> = p.functions.keys().copied().collect();
        let fns: String = all.iter().map(|a| format!(" X({a:08x})")).collect();
        let defines = format!("#define LIVE {}\n#define FNS(X){fns}\n", u8::from(live));
        let c = format!("{}{host}{defines}{SETJMP_JUMPS_HARNESS}", SETJMP_HARNESS[0]);
        runs(&img, &p, &all, opts, &format!("setjmp-jumps-{live}"), &c);
    }
}

/// An owner's code that comes round to its start keeps the host setjmp it runs in, and a function the owner may jump
/// round to takes none, as far as the lift can tell; another function's jump there takes one. The functions' keys tell
/// them apart.
#[test]
fn an_owners_own_jump_to_its_start_takes_no_second_setjmp() {
    // 0x00: bl setjmp (0x10); 0x04: cbz x0, #-4; 0x08: ret; 0x0c: b 0x00; 0x10: ret
    let img = image(&[0x9400_0004, 0xb4ff_ffe0, RET, 0x17ff_fffd, RET]);
    let mut p = plan(&[(BASE, 3), (BASE + 4, 2), (BASE + 0xc, 1), (BASE + 0x10, 1)]);
    p.setjmp_owners.insert(BASE, vec![BASE + 4]);
    let taken = |e: u64| lifted(&img, &p, &NONE, BASE + e).body.to_string().contains("setjmp");
    assert!(!taken(4), "the owner's own code");
    assert!(taken(0xc), "another function");
    let key = |p: &Plan| Program::new(&img, p, &NONE).inputs(BASE + 4);
    let mut apart = p.clone();
    apart.functions.insert(BASE, cfg::plan::Function::from_pcs([BASE + 0x10], BTreeSet::new()));
    assert_ne!(key(&p), key(&apart), "whether it is the owner's is in its inputs");
    let round = |ends: u32, live: bool, switched: &BTreeSet<u64>| {
        // 0x00: bl setjmp (0x14); 0x04: what the owner ends in; 0x08: ret; 0x0c: b 0x00; 0x10: b 0x0c; 0x14: ret
        let img = image(&[0x9400_0005, ends, RET, 0x17ff_fffd, B_BACK_4, RET]);
        let mut p = plan(&[(BASE, 3), (BASE + 8, 1), (BASE + 0xc, 1), (BASE + 0x10, 1), (BASE + 0x14, 1)]);
        p.setjmp_owners.insert(BASE, vec![BASE + 4]);
        p.live_slots = live;
        p.jump_tables.insert(BASE + 4, vec![BASE + 8]);
        if live {
            p.plt.insert(BASE + 0x10, cfg::plan::Plt { target: BASE + 0x14, slot: BASE + 0x20 });
        }
        let program = Program::new(&img, &p, &NONE).switching(switched);
        let taken = program.lift(BASE + 0xc).unwrap().body.to_string().contains("setjmp");
        assert_eq!(program.inputs(BASE + 0xc).contains(":plain"), !taken, "its key says so");
        taken
    };
    let none = BTreeSet::new();
    assert!(round(RET, false, &none));
    assert!(round(0x1400_0004, false, &none), "b 0x14, which returns");
    assert!(!round(B_FWD_8, false, &none), "b 0x0c: round at once");
    assert!(!round(0xb400_0060, false, &none), "cbz x0, 0x10: round through another");
    assert!(!round(0xd61f_0100, false, &none), "br x8: anywhere, whatever table it has");
    assert!(!round(0x1400_0003, true, &none), "b 0x10, a stub that reads its slot");
    assert!(!round(0x1400_0004, false, &BTreeSet::from([BASE + 0x14])), "b 0x14, which a mod's switch changes");
    p.setjmp_owners.insert(BASE, vec![BASE + 4; mir::SETJMP_RETS + 1]);
    assert!(Program::new(&img, &p, &NONE).lift(BASE + 0xc).is_err(), "more returns than a slot holds");
}

#[test]
fn a_replaced_blr_sets_its_return_address() {
    let img = image(&[BLR_X8, RET]);
    let p = plan(&[(BASE, 2)]);
    let e = edits_of(
        &img,
        &p,
        vec![site("t.icall", BASE, Point::Replace { pc: BASE, callee: None }, Hook::Callback, vec![])],
        &[],
    );
    let f = lifted(&img, &p, &e, BASE).body;
    assert_eq!(f.to_string().matches("set x30").count(), 2, "on: the hook's, off: the blr's own: {f}");
}

#[test]
fn a_branch_site_takes_the_branch_on_its_answer_before_the_branch_s_own_test() {
    let img = image(&[CBZ_X0_8, ADD_X0_1, RET]);
    let p = plan(&[(BASE, 3)]);
    let e = edits_of(&img, &p, vec![site("t.take", BASE, Point::Branch { pc: BASE }, Hook::Callback, vec![])], &[]);
    let f = lifted(&img, &p, &e, BASE).body;
    let target = f.blocks().find(|(_, b)| b.pc == BASE + 8 && b.guest_start).map(|(id, _)| id).unwrap();
    // (the answer's yes goes to the branch's target, as the branch's own test does; the add falls through to it too)
    let to_target =
        f.blocks().flat_map(|(_, b)| b.term.as_ref().unwrap().edges()).filter(|e| e.to == Dest::Block(target)).count();
    assert_eq!(to_target, 3, "{f}");
    assert_eq!(hooks(&f, "t_take"), (1, 1));
    // (the hook's tests are no guest branch: a profile does not count them)
    let guest_branches =
        f.blocks().filter(|(_, b)| b.guest_term && matches!(b.term, Some(Term::Branch { .. }))).count();
    assert_eq!(guest_branches, 1, "{f}");
}

#[test]
fn an_allow_site_is_asked_only_when_the_branch_s_own_test_holds() {
    let img = image(&[CBZ_X0_8, ADD_X0_1, RET]);
    let p = plan(&[(BASE, 3)]);
    let e = edits_of(&img, &p, vec![site("t.may", BASE, Point::Allow { pc: BASE }, Hook::Callback, vec![])], &[]);
    let f = lifted(&img, &p, &e, BASE).body;
    // (the guest's branch first: its then goes to the site's check, its else on, as the branch's own)
    let Some(Term::Branch { then, .. }) = &f.block(BlockId(0)).term else { panic!("{f}") };
    let Dest::Block(check) = then.to else { panic!("{f}") };
    assert!(!f.block(check).guest_start, "{f}");
    assert!(f.block(check).insts.iter().any(|&v| matches!(f.inst(v).op, Op::HostLoad { .. })), "{f}");
    assert_eq!(hooks(&f, "t_may"), (1, 1));
}

#[test]
fn a_jump_site_goes_to_its_target_which_starts_a_block() {
    // (add at +0, add at +4, ret at +8: the jump site before +4 goes to +8, which starts a block for it)
    let img = image(&[ADD_X0_1, ADD_X0_1, RET]);
    let p = plan(&[(BASE, 3)]);
    let e = edits_of(
        &img,
        &p,
        vec![site("t.skip", BASE, Point::Jump { pc: BASE + 4, to: BASE + 8 }, Hook::Callback, vec![])],
        &[(BASE, BASE + 8)],
    );
    let f = lifted(&img, &p, &e, BASE).body;
    let target = f.blocks().find(|(_, b)| b.pc == BASE + 8 && b.guest_start).map(|(id, _)| id);
    let target = target.expect("+8 starts a block");
    let jumps = f.blocks().flat_map(|(_, b)| b.term.as_ref().unwrap().edges()).filter(|e| e.to == Dest::Block(target));
    assert_eq!(jumps.count(), 2, "the fall-through and the site's jump: {f}");
}

#[test]
fn code_after_an_instruction_that_ends_its_block_stops_the_lift() {
    // (after code on a ret would never run: an edit with one is refused, not dropped)
    let img = image(&[ADD_X0_1, RET]);
    let p = plan(&[(BASE, 2)]);
    let mut e = Edits::new();
    e.entry(BASE).or_default().after.insert(BASE + 4, vec![Stmt::Set(mir::Loc::X(1), edits::Expr::k64(1))]);
    match Program::new(&img, &p, &e).lift(BASE) {
        Err(Skip::Edit { pc, .. }) => assert_eq!(pc, BASE + 4),
        other => panic!("refused, not {other:?}"),
    }
}

#[test]
fn whether_an_edit_s_goto_target_is_an_entry_is_in_the_function_s_inputs() {
    // (the jump site's target, +0x10, past the function's own instructions: whether it is an entry decides its edge,
    // so the function's key changes with it though none of its own instructions goes there)
    let img = image(&[ADD_X0_1, ADD_X0_1, RET, RET, RET]);
    let p = plan(&[(BASE, 3)]);
    let e = edits_of(
        &img,
        &p,
        vec![site("t.skip", BASE, Point::Jump { pc: BASE + 4, to: BASE + 0x10 }, Hook::Callback, vec![])],
        &[(BASE, BASE + 0x10)],
    );
    let mut q = p.clone();
    q.entries.insert(BASE + 0x10);
    let (before, after) = (Program::new(&img, &p, &e).inputs(BASE), Program::new(&img, &q, &e).inputs(BASE));
    assert_ne!(before, after, "the target's entry status");
}

#[test]
fn the_rules_are_inline_with_their_value_read_once() {
    let img = image(&[ADD_X0_1, ADD_X0_1, ADD_X0_1, RET]);
    let p = plan(&[(BASE, 4)]);
    let rule = |rule, value: &str| Hook::Rule { rule, value: value.into(), symbol: format!("hos_{value}") };
    let e = edits_of(
        &img,
        &p,
        vec![
            site(
                "t.mul",
                BASE,
                Point::After { pc: BASE },
                rule(Rule::MulF32, "mul"),
                vec![arg(RegClass::S, 0, ArgType::F32, "out"), arg(RegClass::S, 1, ArgType::F32, "in")],
            ),
            site(
                "t.scale",
                BASE,
                Point::After { pc: BASE + 4 },
                rule(Rule::ScaleF32, "scale"),
                vec![arg(RegClass::S, 2, ArgType::F32, "out")],
            ),
            site(
                "t.note",
                BASE,
                Point::Before { pc: BASE + 8 },
                rule(Rule::NoteU64, "note"),
                vec![arg(RegClass::X, 3, ArgType::U64, "what")],
            ),
            site(
                "t.or",
                BASE,
                Point::Before { pc: BASE + 12 },
                rule(Rule::OrU32, "or"),
                vec![arg(RegClass::W, 4, ArgType::U32, "out")],
            ),
        ],
        &[],
    );
    let f = lifted(&img, &p, &e, BASE).body;
    let text = f.to_string();
    for g in ["hos_mul", "hos_scale", "hos_or"] {
        assert_eq!(text.matches(&format!("host load i32 @{g}")).count(), 1, "{g} read once: {f}");
    }
    assert!(text.contains("host load i32 @hos_or Relaxed"), "or_u32's value read atomically: {f}");
    assert!(text.contains("host store @hos_note"), "{f}");
    assert!(!text.contains("host call"), "no callback: {f}");
    assert!(text.contains("fmul"), "{f}");
    assert_eq!(f.block_count(), 1, "straight-line, no branch: {f}");
}

#[test]
fn hooks_in_code_two_functions_share_go_in_each() {
    // (f0 runs into f1's body: the add at +4 is in both)
    let img = image(&[ADD_X0_1, ADD_X0_1, RET]);
    let mut p = plan(&[(BASE + 4, 2)]);
    p.entries.insert(BASE);
    p.functions.insert(BASE, cfg::plan::Function::from_pcs([BASE, BASE + 4, BASE + 8], BTreeSet::new()));
    let mut s = site("t.shared", BASE + 4, Point::After { pc: BASE + 4 }, Hook::Callback, vec![]);
    s.holders = vec![BASE, BASE + 4];
    let e = edits_of(&img, &p, vec![s], &[]);
    for entry in [BASE, BASE + 4] {
        let f = lifted(&img, &p, &e, entry).body;
        assert_eq!(hooks(&f, "t_shared"), (1, 1), "{f}");
    }
}

#[test]
fn a_wrap_site_lifts_its_function_under_the_host_s_wrapper() {
    // (the gameplay HUD's: the wrapper f_<entry> calls the host's function with the body f_1<entry>, which keeps the
    // function's own sites)
    let img = image(&[ADD_X0_1, ADD_X0_1, RET]);
    let p = plan(&[(BASE, 3)]);
    let wrap = site("t.wrap", BASE, Point::Wrap, Hook::Wrapper { host: "hos_test_wrap".into() }, vec![]);
    let entry = site("t.entry", BASE, Point::Entry { can_return: false }, Hook::Callback, vec![]);
    let e = edits_of(&img, &p, vec![wrap, entry], &[]);
    let l = lifted(&img, &p, &e, BASE);
    let w = l.wrapper.expect("a wrapper");
    assert!(w.to_string().contains(&format!("host call hos_test_wrap(ctx, @f_1{BASE:08x})")), "{w}");
    assert_eq!(hooks(&l.body, "t_entry"), (1, 1), "{}", l.body);
}

#[test]
fn an_entry_hook_asks_the_host_first_from_its_size_on() {
    let img = image(&[ADD_X0_1, RET]);
    let p = plan(&[(BASE, 2)]);
    let mut e = Edits::new();
    let hook = edits::entry_hooks::EntryHook { symbol: "memset".into(), least: 8 };
    e.entry(BASE).or_default().entry = edits::entry_hooks::code(&hook);
    let f = lifted(&img, &p, &e, BASE).body;
    let text = f.to_string();
    let gate = text.find("cmp uge").expect("the size gate");
    let call = text.find("host call entry_sym_memset(ctx)").expect("the hook");
    assert!(gate < call, "{f}");
}

/// The C harness of [`the_hooks_behave_as_the_old_c_did`]: the host's side of each site (flag, slot, a callback
/// that counts its calls and answers what the test says), and the checks, run against the lifted functions.
const HARNESS: &str = r#"
#include <stdint.h>
#include <stdio.h>
#include <string.h>
typedef struct { uint64_t x[32], pc; uint8_t nzcv[4]; int halted; uint64_t v[32][2]; uint8_t rest[864 - 784]; } Ctx;
uint8_t a64_dirty[4096 + 4096 / 256];   /* (the marks and their summary: rt/a64.h A64_DIRTY_BYTES) */
static int answer, calls;
static uint64_t seen;
static int cb(Ctx *c) { calls++; seen = c->x[0]; return answer; }
static int cb_set(Ctx *c) { calls++; c->x[0] = 100; return 0; }
#define SITE(id, fn) volatile uint8_t hos_site_on_##id; int (*volatile hos_site_fn_##id)(Ctx *) = fn;
SITE(t_skip, cb) SITE(t_may, cb) SITE(t_take, cb) SITE(t_swap, cb_set) SITE(t_jump, cb) SITE(t_ret, cb)
volatile uint32_t hos_mul;
#define IN(c) ((Ctx *)((char *)(c) + 128))   /* (a lifted function's argument: rt/a64.h a64_ctx_bias) */
void f_80000000(Ctx *); void f_80000008(Ctx *); void f_80000014(Ctx *); void f_80000020(Ctx *);
void f_80000028(Ctx *); void f_80000034(Ctx *); void f_8000003c(Ctx *);
static int bad;
#define CHECK(what, cond) do { if (!(cond)) { printf("FAIL %s\n", what); bad = 1; } } while (0)
static uint64_t run(void (*f)(Ctx *), uint64_t x0, int on, int yes) {
    Ctx c; memset(&c, 0, sizeof c); c.x[0] = x0; calls = 0; answer = yes; seen = ~0ull;
    hos_site_on_t_skip = hos_site_on_t_may = hos_site_on_t_take = on;
    hos_site_on_t_swap = hos_site_on_t_jump = hos_site_on_t_ret = on;
    f(IN(&c)); return c.x[0];
}
int main(void) {
    /* entry, can_return: if (on && fn(c)) return; */
    CHECK("entry yes", run(f_80000000, 5, 1, 1) == 5 && calls == 1);
    CHECK("entry no", run(f_80000000, 5, 1, 0) == 6 && calls == 1);
    CHECK("entry off", run(f_80000000, 5, 0, 1) == 6 && calls == 0);
    /* allow at cbz x0: if (x0 == 0 && (!on || fn(c))) goto ret; */
    CHECK("allow asked, yes", run(f_80000008, 0, 1, 1) == 0 && calls == 1);
    CHECK("allow asked, no", run(f_80000008, 0, 1, 0) == 1 && calls == 1);
    CHECK("allow off", run(f_80000008, 0, 0, 0) == 0 && calls == 0);
    CHECK("allow not asked", run(f_80000008, 5, 1, 1) == 6 && calls == 0);
    /* branch at cbz x0: if (on && fn(c)) goto ret; then its own test */
    CHECK("branch yes", run(f_80000014, 5, 1, 1) == 5 && calls == 1);
    CHECK("branch no", run(f_80000014, 5, 1, 0) == 6 && calls == 1);
    CHECK("branch no, own test", run(f_80000014, 0, 1, 0) == 0 && calls == 1);
    /* replace the add: if (on) fn(c); else add */
    CHECK("replace on", run(f_80000020, 5, 1, 0) == 100 && calls == 1);
    CHECK("replace off", run(f_80000020, 5, 0, 0) == 6 && calls == 0);
    /* jump before the second add to the ret */
    CHECK("jump yes", run(f_80000028, 5, 1, 1) == 6 && calls == 1);
    CHECK("jump no", run(f_80000028, 5, 1, 0) == 7 && calls == 1);
    /* return: the hook after the body, seeing its result */
    CHECK("return", run(f_80000034, 5, 1, 0) == 6 && calls == 1 && seen == 6);
    /* mul_f32 after the add: s0 = s1 * value, unless the value is 0 */
    {
        Ctx c; memset(&c, 0, sizeof c); float three = 3.0f, two = 2.0f, out; uint32_t k;
        memcpy(&c.v[1][0], &three, 4); c.v[0][1] = 7; memcpy(&k, &two, 4); hos_mul = k;
        f_8000003c(IN(&c)); memcpy(&out, &c.v[0][0], 4);
        CHECK("mul on", out == 6.0f && c.v[0][1] == 0 && (c.v[0][0] >> 32) == 0);
        memset(&c, 0, sizeof c); c.v[0][0] = 0x1234; hos_mul = 0; f_8000003c(IN(&c));
        CHECK("mul off", c.v[0][0] == 0x1234);
    }
    return bad;
}
"#;

#[test]
fn the_hooks_behave_as_the_old_c_did() {
    let Some(clang) = clang() else { return };
    if !(cfg!(target_arch = "x86_64") && cfg!(target_os = "linux")) {
        return;
    }
    let words = [
        ADD_X0_1, RET, // f1: entry can_return
        CBZ_X0_8, ADD_X0_1, RET, // f2: allow
        CBZ_X0_8, ADD_X0_1, RET, // f3: branch
        ADD_X0_1, RET, // f4: replace
        ADD_X0_1, ADD_X0_1, RET, // f5: jump
        ADD_X0_1, RET, // f6: return
        ADD_X0_1, RET, // f7: mul_f32
    ];
    let img = image(&words);
    let f = [BASE, BASE + 8, BASE + 0x14, BASE + 0x20, BASE + 0x28, BASE + 0x34, BASE + 0x3c];
    let p = plan(&[(f[0], 2), (f[1], 3), (f[2], 3), (f[3], 2), (f[4], 3), (f[5], 2), (f[6], 2)]);
    let mul = Hook::Rule { rule: Rule::MulF32, value: "mul".into(), symbol: "hos_mul".into() };
    let e = edits_of(
        &img,
        &p,
        vec![
            site("t.skip", f[0], Point::Entry { can_return: true }, Hook::Callback, vec![]),
            site("t.may", f[1], Point::Allow { pc: f[1] }, Hook::Callback, vec![]),
            site("t.take", f[2], Point::Branch { pc: f[2] }, Hook::Callback, vec![]),
            site("t.swap", f[3], Point::Replace { pc: f[3], callee: None }, Hook::Callback, vec![]),
            site("t.jump", f[4], Point::Jump { pc: f[4] + 4, to: f[4] + 8 }, Hook::Callback, vec![]),
            site("t.ret", f[5], Point::Return, Hook::Callback, vec![]),
            site(
                "t.mul",
                f[6],
                Point::After { pc: f[6] },
                mul,
                vec![arg(RegClass::S, 0, ArgType::F32, "out"), arg(RegClass::S, 1, ArgType::F32, "in")],
            ),
        ],
        &[(f[4], f[4] + 8)],
    );
    let opts = llvm::Options { polls: false, mark_bitmap: false, dirty_pages: 4096, ..llvm::Options::default() };
    let mut m = llvm::Module::new(opts);
    for &entry in &f {
        let mut l = Program::new(&img, &p, &e).lift(entry).unwrap();
        for g in l.functions_mut() {
            passes::simplify(g);
            g.verify().unwrap();
        }
        for g in l.functions() {
            m.add(g, llvm::Runs::default());
        }
    }
    let dir = std::env::temp_dir().join(format!("longshot-builder-run-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("f.ll"), m.finish()).unwrap();
    std::fs::write(dir.join("h.c"), HARNESS).unwrap();
    let exe = dir.join("t");
    let built = std::process::Command::new(clang)
        .args(["-O1", "-Wno-override-module"])
        .arg(dir.join("h.c"))
        .arg(dir.join("f.ll"))
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let ran = std::process::Command::new(&exe).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stdout));
}

// ---- a function split into pieces behaves as the whole function ----

/// The C harness of [`a_split_function_runs_as_the_whole_one`]: the whole function and its split copies run from the
/// same registers, and every register and flag compared after.
const SPLIT_HARNESS: &str = r#"
#include <stdint.h>
#include <stdio.h>
#include <string.h>
typedef struct { uint64_t x[32], pc; uint8_t nzcv[4]; int halted; uint64_t v[32][2]; uint8_t rest[856 - 784]; uint32_t poll, piece; } Ctx;
uint8_t a64_dirty[4096 + 4096 / 256];   /* (the marks and their summary: rt/a64.h A64_DIRTY_BYTES) */
void a64_poll_cur(void) {}
void f_80000000(Ctx *);
SPLITS
int main(void) {
    int bad = 0;
    for (unsigned k = 0; k < sizeof splits / sizeof *splits; k++)
        for (uint64_t x0 = 0; x0 < 9; x0++)
            for (uint64_t x1 = 0; x1 < 3; x1++) {
                Ctx a, b; memset(&a, 0, sizeof a); a.x[0] = x0; a.x[1] = x1; a.x[3] = 100; b = a;
                f_80000000(IN(&a)); splits[k](IN(&b)); a.piece = b.piece = 0;
                if (memcmp(&a, &b, sizeof a)) { printf("FAIL split %u x0=%llu x1=%llu\n", k, (unsigned long long)x0, (unsigned long long)x1); bad = 1; }
            }
    return bad;
}
"#;

#[test]
fn a_split_function_runs_as_the_whole_one() {
    // (cbz x0 to the end; a loop of three blocks: add x1, x1, #1; tbz x1, #0 over an add x3, x3, #1; subs x0, x0, #1;
    // b.ne back; then add x2, x2, x1; ret)
    let words = [0xb400_00c0, 0x9100_0421, 0x3600_0041, 0x9100_0463, 0xf100_0400, 0x54ff_ff81, 0x8b01_0042, RET];
    let img = image(&words);
    let p = plan(&[(BASE, 8)]);
    let mut whole = Program::new(&img, &p, &NONE).lift(BASE).unwrap().body;
    passes::simplify(&mut whole);
    // (cut at every size from a block a piece to a few: pieces entered at one block and at several)
    let opts = llvm::Options { polls: true, mark_bitmap: false, dirty_pages: 4096, ..llvm::Options::default() };
    let mut m = llvm::Module::new(opts);
    m.add(&whole, llvm::Runs::default());
    let (mut names, mut multi, mut most) = (Vec::new(), false, 0);
    for size in 1..=12 {
        let mut copy = whole.clone();
        copy.hands_on_ip = true;
        copy.set_symbol(format!("t_split{size}"));
        let pieces = passes::split(copy, passes::SplitOptions { over: 1, piece: size });
        for f in &pieces {
            f.verify().unwrap_or_else(|e| panic!("{e}\n{f}"));
            assert!(f.hands_on_ip, "a piece's jumps hand on what the whole function's do: {f}");
            m.add(f, llvm::Runs::default());
        }
        multi |= pieces.iter().any(|f| f.entries.len() > 1);
        most = most.max(pieces.len());
        names.push(format!("t_split{size}"));
    }
    assert!(
        most >= 6 && multi,
        "a piece a block ({most} functions at most), and a piece entered at two blocks ({multi})"
    );
    let text = m.finish();
    assert!(text.contains("define internal void @t_split1.p1(") && text.contains("musttail call void @t_split1.p"));
    let decls: String = names.iter().map(|n| format!("void {n}(Ctx *);\n")).collect();
    let table = format!("{}{decls}static void (*const splits[])(Ctx *) = {{{}}};", biased_in(), names.join(", "));
    let harness = SPLIT_HARNESS.replace("SPLITS", &table);
    let Some(clang) = clang() else { return };
    if !(cfg!(target_arch = "x86_64") && cfg!(target_os = "linux")) {
        return;
    }
    let dir = std::env::temp_dir().join(format!("longshot-builder-split-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("f.ll"), text).unwrap();
    std::fs::write(dir.join("h.c"), harness).unwrap();
    let exe = dir.join("t");
    let built = std::process::Command::new(clang)
        .args(["-O1", "-Wno-override-module"])
        .arg(dir.join("h.c"))
        .arg(dir.join("f.ll"))
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let ran = std::process::Command::new(&exe).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stdout));
}

// ---- instructions whose lowering is not their pseudocode's word for word, run against it: CRC32 (by bytes) ----

/// The C harness of [`lowered_instructions_run_as_the_arm_arm_says`]: each function one instruction and a RET, run on
/// operands from a fixed generator (and the edge values), its result against the Arm ARM's definition written out here.
const LOWERED_HARNESS: &str = r#"
#include <stdint.h>
#include <stdio.h>
#include <string.h>
typedef struct { uint64_t x[32], pc; uint8_t nzcv[4]; int halted; uint64_t v[32][2]; uint8_t rest[864 - 784]; } Ctx;
uint8_t a64_dirty[4096 + 4096 / 256];
void a64_poll_cur(void) {}
FUNCTIONS
static uint64_t state = 0x9e3779b97f4a7c15ull;
static uint64_t next(void) { state ^= state << 13; state ^= state >> 7; state ^= state << 17; return state; }
/* CRC32 (the Arm ARM's, bit by bit): each of the data's `bits` bits, low first, added in and shifted out */
static uint32_t crc_ref(uint32_t crc, uint64_t data, int bits, uint32_t poly) {
    for (int i = 0; i < bits; i++) {
        crc ^= (uint32_t)(data >> i) & 1;
        crc = (crc >> 1) ^ ((crc & 1) ? poly : 0);
    }
    return crc;
}
int main(void) {
    int bad = 0;
    static const uint64_t edge[] = {0, 1, 0xff, 0x80, 0xffffffffull, 0x80000000ull, ~0ull, 0x8000000000000000ull};
    for (int k = 0; k < 8; k++) {
        int bits = 8 << (k & 3);
        uint32_t poly = k & 4 ? 0x82f63b78u : 0xedb88320u;
        for (int n = 0; n < 20000; n++) {
            Ctx c; memset(&c, 0, sizeof c);
            c.x[1] = n < 64 ? edge[n % 8] : next();
            c.x[2] = n < 64 ? edge[n / 8] : next();
            c.x[0] = 0x5555;
            uint32_t want = crc_ref((uint32_t)c.x[1], bits == 64 ? c.x[2] : c.x[2] & ((1ull << bits) - 1), bits, poly);
            crcs[k](IN(&c));
            if (c.x[0] != want) {
                printf("FAIL crc32%s%c x1=%llx x2=%llx: %llx, not %x\n", k & 4 ? "c" : "", "bhwx"[k & 3],
                       (unsigned long long)c.x[1], (unsigned long long)c.x[2], (unsigned long long)c.x[0], want);
                bad = 1;
                break;
            }
        }
    }
    return bad;
}
"#;

#[test]
fn lowered_instructions_run_as_the_arm_arm_says() {
    // (crc32{b,h,w,x} and crc32c{b,h,w,x} w0, w1, w2/x2: each a function of it and a RET)
    let crc = |c: u32, sz: u32| 0x1ac2_4020 | c << 12 | sz << 10 | u32::from(sz == 3) << 31;
    let insns: Vec<u32> = (0..8).map(|k| crc(k >> 2, k & 3)).collect();
    let words: Vec<u32> = insns.iter().flat_map(|&w| [w, RET]).collect();
    let img = image(&words);
    let entries: Vec<u64> = (0..insns.len() as u64).map(|i| BASE + 8 * i).collect();
    let p = plan(&entries.iter().map(|&e| (e, 2)).collect::<Vec<_>>());
    let opts = llvm::Options { polls: false, mark_bitmap: false, dirty_pages: 4096, ..llvm::Options::default() };
    let mut m = llvm::Module::new(opts);
    for &e in &entries {
        let mut f = Program::new(&img, &p, &NONE).lift(e).unwrap().body;
        passes::simplify(&mut f);
        f.verify().unwrap();
        m.add(&f, llvm::Runs::default());
    }
    let text = m.finish();
    // (CRC32 by bytes: one lookup a byte, no bit-by-bit step left)
    assert!(text.contains("@lifter.crc32 = private") && text.contains("@lifter.crc32c = private"));
    let bit_steps =
        text.lines().filter(|l| l.starts_with("  %") && (l.contains("-306674912") || l.contains("-2097792136")));
    assert_eq!(bit_steps.count(), 0, "a CRC32 step of a bit (an and with the polynomial) is left");
    let names: Vec<String> = entries.iter().map(|e| format!("f_{e:x}")).collect();
    let decls: String = names.iter().map(|n| format!("void {n}(Ctx *);\n")).collect();
    let table = format!("{}{decls}static void (*const crcs[])(Ctx *) = {{{}}};", biased_in(), names.join(", "));
    let harness = LOWERED_HARNESS.replace("FUNCTIONS", &table);
    let Some(clang) = clang() else { return };
    if !(cfg!(target_arch = "x86_64") && cfg!(target_os = "linux")) {
        return;
    }
    let dir = std::env::temp_dir().join(format!("longshot-builder-lowered-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("f.ll"), text).unwrap();
    std::fs::write(dir.join("h.c"), harness).unwrap();
    let exe = dir.join("t");
    let built = std::process::Command::new(clang)
        .args(["-O1", "-Wno-override-module"])
        .arg(dir.join("h.c"))
        .arg(dir.join("f.ll"))
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let ran = std::process::Command::new(&exe).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stdout));
}

/// The C harness of [`float_checks_left_out_change_no_result`]: each function one instruction and a RET (in `kinds`'
/// order), run with FPCR.FZ and FPCR.DN each off and on over the edge values (zeros, subnormals, the smallest normals,
/// halves, NaNs, infinities) and random bits, against the Arm ARM's result written out here, a NaN's bits included.
/// Each FZ case runs twice: with the host's MXCSR as it is, and with FTZ and DAZ set, as a build's (`LONGSHOT_FP_NATIVE`)
/// is wherever FPCR has FZ.
const FP_HARNESS: &str = r#"
#include <math.h>
#include <xmmintrin.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
typedef struct { uint64_t x[32], pc; uint8_t nzcv[4]; int halted; uint64_t v[32][2]; uint64_t tpidr[2], fpcr, fpsr; uint8_t rest[864 - 816]; } Ctx;
uint8_t a64_dirty[4096 + 4096 / 256];
void a64_poll_cur(void) {}
FUNCTIONS
enum { ZS, NS, AS, MS, ZSD, NSD, MAX, MIN, MAXNM, MINNM, MAXD, CVTSD, CVTDS, RZ, RN, RA, RM, RZD, KINDS };
static const int dbl[KINDS] = {[ZSD] = 1, [NSD] = 1, [MAXD] = 1, [CVTSD] = 1, [RZD] = 1};
static uint64_t state = 0x2545f4914f6cdd1dull;
static uint64_t next(void) { state ^= state << 13; state ^= state >> 7; state ^= state << 17; return state; }
static float f32(uint32_t b) { float f; memcpy(&f, &b, 4); return f; }
static double f64(uint64_t b) { double d; memcpy(&d, &b, 8); return d; }
static uint32_t b32(float f) { uint32_t b; memcpy(&b, &f, 4); return b; }
static uint64_t b64(double d) { uint64_t b; memcpy(&b, &d, 8); return b; }
/* FZ's flush: a subnormal to the zero of its sign */
static double fl32(uint32_t b, int fz) { return f32(fz && !(b & 0x7f800000) ? b & 0x80000000 : b); }
static double fl64(uint64_t b, int fz) { return f64(fz && !(b & 0x7ff0000000000000ull) ? b & 0x8000000000000000ull : b); }
static int snan32(uint32_t b) { return (b & 0x7fc00000) == 0x7f800000 && (b & 0x3fffff); }
static int snan64(uint64_t b) { return (b & 0x7ff8000000000000ull) == 0x7ff0000000000000ull && (b & 0x7ffffffffffffull); }
/* a NaN result as the Arm ARM gives it: the default NaN under DN; else the first signalling operand, else the first
   quiet one, quieted and converted to the result's size */
static uint64_t nan_result(int k, uint64_t p, uint64_t q, int two, int dn) {
    int d = dbl[k], outd = k == CVTDS || (d && k != CVTSD);
    if (dn) return outd ? 0x7ff8000000000000ull : 0x7fc00000;
    int np = d ? (p & 0x7fffffffffffffffull) > 0x7ff0000000000000ull : (p & 0x7fffffff) > 0x7f800000;
    uint64_t b = (d ? snan64(p) : snan32((uint32_t)p)) ? p : two && (d ? snan64(q) : snan32((uint32_t)q)) ? q : np ? p : q;
    uint64_t sign = d ? b >> 63 : (b >> 31) & 1, mant = d ? b & 0xfffffffffffffull : b & 0x7fffff;
    if (d && !outd) mant >>= 29;
    if (!d && outd) mant <<= 29;
    return outd ? sign << 63 | 0x7ff8000000000000ull | mant : sign << 31 | 0x7fc00000 | mant;
}
static int64_t sat32(double r) { return r != r ? 0 : r >= 2147483648.0 ? 2147483647 : r < -2147483648.0 ? -2147483648ll : (int64_t)r; }
/* FPMax, FPMin (nm: FPMaxNum, FPMinNum: a quiet NaN against a number taken as the infinity that loses) */
static double minmax(double a, double b, int sa, int sb, int max, int nm) {
    if (nm && a != a && !sa && b == b) a = max ? -INFINITY : INFINITY;
    if (nm && b != b && !sb && a == a) b = max ? -INFINITY : INFINITY;
    if (a != a || b != b) return NAN;
    if (a == 0 && b == 0) return (max ? signbit(a) && signbit(b) : signbit(a) || signbit(b)) ? -0.0 : 0.0;
    return max ? (a > b ? a : b) : (a < b ? a : b);
}
/* the expected result's bits (a float's in the low 32), *nan: it is a NaN */
static uint64_t want(int k, uint64_t p, uint64_t q, int fz, int *nan) {
    uint32_t p32 = (uint32_t)p, q32 = (uint32_t)q;
    double a = dbl[k] ? fl64(p, fz) : fl32(p32, fz), b = dbl[k] ? fl64(q, fz) : fl32(q32, fz), r = 0;
    int sa = dbl[k] ? snan64(p) : snan32(p32), sb = dbl[k] ? snan64(q) : snan32(q32);
    *nan = 0;
    switch (k) {
    case ZS: case ZSD: return (uint32_t)sat32(trunc(a));
    case NS: case NSD: return (uint32_t)sat32(nearbyint(a));
    case AS: return (uint32_t)sat32(round(a));
    case MS: return (uint32_t)sat32(floor(a));
    case MAX: case MIN: case MAXNM: case MINNM:
        r = minmax(a, b, sa, sb, k == MAX || k == MAXNM, k >= MAXNM); break;
    case MAXD: r = minmax(a, b, sa, sb, 1, 0); *nan = r != r; return b64(r);
    case CVTSD: r = fl32(b32((float)a), fz); break;
    case CVTDS: *nan = a != a; return b64(a);
    case RZ: r = trunc(a); break;
    case RN: r = nearbyint(a); break;
    case RA: r = round(a); break;
    case RM: r = floor(a); break;
    case RZD: r = trunc(a); *nan = r != r; return b64(r);
    }
    *nan = r != r;
    return b32((float)r);
}
static const uint64_t edge32[] = {0, 0x80000000, 1, 0x80000001, 0x7fffff, 0x807fffff, 0x800000, 0x80800000, 0x3f000000,
    0xbf000000, 0x3f800000, 0xbf800000, 0x3fc00000, 0x40200000, 0x4f000000, 0xcf000001, 0x7f800000, 0xff800000,
    0x7fc00000, 0x7f800001, 0xffc00001, 0x00400000};
static const uint64_t edge64[] = {0, 0x8000000000000000ull, 1, 0x8000000000000001ull, 0xfffffffffffffull, 0x10000000000000ull,
    0x3fe0000000000000ull, 0xbfe0000000000000ull, 0x3ff8000000000000ull, 0x41e0000000000000ull, 0xc1e0000000200000ull,
    0x36a0000000000000ull, 0xb6a0000000000000ull, 0x7ff0000000000000ull, 0x7ff8000000000000ull, 0x7ff0000000000001ull};
int main(void) {
    int bad = 0;
    for (int f = 0; f < KINDS + 4; f++)
        for (int m = 0; m < 8; m++)
            for (int n = 0; n < 30000; n++) {
                static const int vector[4] = {MAX, MIN, CVTDS, CVTSD};
                int k = f < KINDS ? f : vector[f - KINDS];
                int fz = m & 1, dn = (m >> 1) & 1, native = m >> 2;
                if (NATIVE_LIFT ? native != fz : native && !fz) break;
                /* the same random operands with the host's MXCSR as it is and with FTZ and DAZ */
                if (n == 0) state = 0x2545f4914f6cdd1dull ^ (uint64_t)(k * 4 + (m & 3)) << 32;
                int ne = dbl[k] ? 16 : 22;
                const uint64_t *e = dbl[k] ? edge64 : edge32;
                uint64_t p = n < ne * ne ? e[n % ne] : next(), q = n < ne * ne ? e[n / ne] : next();
                if (!dbl[k]) p = (uint32_t)p, q = (uint32_t)q;
                /* a vector form's other lanes: other operands, each lane's result its own (4 singles, or 2 of a conversion) */
                int lanes = f < KINDS ? 1 : k == MAX || k == MIN ? 4 : 2;
                uint64_t ps[4] = {p}, qs[4] = {q};
                for (int i = 1; i < lanes; i++) {
                    ps[i] = n < ne * ne ? e[(n + 7 * i) % ne] : next(), qs[i] = n < ne * ne ? e[(n / ne + 5 * i) % ne] : next();
                    if (!dbl[k]) ps[i] = (uint32_t)ps[i], qs[i] = (uint32_t)qs[i];
                }
                Ctx c; memset(&c, 0, sizeof c);
                c.x[0] = 0x5555; c.fpcr = (fz ? 1u << 24 : 0) | (dn ? 1u << 25 : 0);
                /* (a register never written is all ones: a lane or an upper half left as it was shows) */
                c.v[0][0] = c.v[0][1] = ~0ull;
                if (dbl[k]) { c.v[1][0] = ps[0]; c.v[1][1] = ps[1]; c.v[2][0] = qs[0]; c.v[2][1] = qs[1]; }
                else {
                    c.v[1][0] = ps[0] | ps[1] << 32; c.v[1][1] = ps[2] | ps[3] << 32;
                    c.v[2][0] = qs[0] | qs[1] << 32; c.v[2][1] = qs[2] | qs[3] << 32;
                }
                unsigned csr = _mm_getcsr();
                if (native) _mm_setcsr(csr | 0x8040); /* FTZ and DAZ */
                fns[f < KINDS ? f : f + 2](IN(&c));
                _mm_setcsr(csr);
                int wide = k == MAXD || k == CVTDS || k == RZD, failed = 0;
                /* (the bits past the result are zero: a scalar's rest of the register, a narrowing's upper half) */
                uint64_t used = wide ? 64ull * lanes : 32ull * lanes;
                if (k > NSD && (used < 64 ? c.v[0][0] >> used || c.v[0][1] : used < 128 && c.v[0][1])) {
                    printf("FAIL function %d fz %d dn %d native %d p=%llx q=%llx: bits left past the result (%llx %llx)\n", f, fz, dn,
                           native, (unsigned long long)p, (unsigned long long)q, (unsigned long long)c.v[0][1], (unsigned long long)c.v[0][0]);
                    failed = 1;
                }
                for (int i = 0; i < lanes && !failed; i++) {
                    int nan; uint64_t w = want(k, ps[i], qs[i], fz, &nan);
                    if (nan) w = nan_result(k, ps[i], qs[i], k >= MAX && k <= MAXD, dn);
                    uint64_t got = k <= NSD ? c.x[0] : wide ? c.v[0][i] : (c.v[0][i / 2] >> 32 * (i & 1)) & 0xffffffff;
                    if (NATIVE_LIFT && nan && (wide ? got << 1 > 0xffe0000000000000ull : (got & 0x7fffffff) > 0x7f800000)) {
                        /* (any NaN for a NaN, but a quiet one of a maximum or minimum: FMAXNM and FMINNM tell them apart) */
                        if ((k == MAX || k == MIN || k == MAXD) && !(got & (wide ? 1ull << 51 : 1ull << 22))) {
                            printf("FAIL function %d lane %d fz %d dn %d p=%llx q=%llx: %llx, a signalling NaN\n", f, i, fz, dn,
                                   (unsigned long long)ps[i], (unsigned long long)qs[i], (unsigned long long)got);
                            failed = 1;
                        }
                        continue;
                    }
                    if (got != w) {
                        printf("FAIL function %d lane %d fz %d dn %d native %d p=%llx q=%llx: %llx, not %llx%s\n", f, i, fz, dn, native,
                               (unsigned long long)ps[i], (unsigned long long)qs[i], (unsigned long long)got, (unsigned long long)w,
                               nan ? " (a NaN)" : "");
                        failed = 1;
                    }
                }
                if (failed) {
                    bad = 1;
                    break;
                }
            }
    return bad;
}
"#;

/// [`FP_HARNESS`]'s instructions, in its kinds' order, then two it does not run, then its vector forms; the operands in
/// v1 and v2, the result in w0 or v0.
const FP_INSNS: [u32; 24] = [
    0x1e38_0020, // fcvtzs w0, s1
    0x1e20_0020, // fcvtns w0, s1
    0x1e24_0020, // fcvtas w0, s1
    0x1e30_0020, // fcvtms w0, s1 (floor: its operand still tested)
    0x1e78_0020, // fcvtzs w0, d1
    0x1e60_0020, // fcvtns w0, d1
    0x1e22_4820, // fmax s0, s1, s2
    0x1e22_5820, // fmin s0, s1, s2
    0x1e22_6820, // fmaxnm s0, s1, s2
    0x1e22_7820, // fminnm s0, s1, s2
    0x1e62_4820, // fmax d0, d1, d2
    0x1e62_4020, // fcvt s0, d1
    0x1e22_c020, // fcvt d0, s1
    0x1e25_c020, // frintz s0, s1
    0x1e24_4020, // frintn s0, s1
    0x1e26_4020, // frinta s0, s1
    0x1e25_4020, // frintm s0, s1 (floor: its operand still tested)
    0x1e65_c020, // frintz d0, d1
    0x1ee2_4820, // fmax h0, h1, h2 (half precision, which FZ leaves alone: its NaN alone; not in FP_HARNESS)
    0x1e23_c020, // fcvt h0, s1 (narrowing to half: its NaN alone; not in FP_HARNESS)
    0x4e22_f420, // fmax v0.4s, v1.4s, v2.4s
    0x4ea2_f420, // fmin v0.4s, v1.4s, v2.4s
    0x0e61_7820, // fcvtl v0.2d, v1.2s
    0x0e61_6820, // fcvtn v0.2s, v1.2d
];

#[test]
fn float_checks_left_out_change_no_result() {
    let mut tests = Vec::new();
    let module = module_of(&FP_INSNS.map(|w| [w]), false, |f| {
        passes::simplify(f);
        // (each test of the fast path: what it tests for, and whether of an operand or of the value computed)
        let of = |x: mir::Value| match f.inst(x).op {
            mir::Op::FBin(..) | mir::Op::FUn(..) | mir::Op::FCast(..) | mir::Op::Fma(..) => "result",
            _ => "operand",
        };
        let mut these = Vec::new();
        for (_, b) in f.blocks() {
            for &v in &b.insts {
                match f.inst(v).op {
                    mir::Op::FClass(mir::FClass::Subnormal, x) => these.push(format!("subnormal {}", of(x))),
                    mir::Op::FClass(mir::FClass::NanOrSubnormal, x) => {
                        these.push(format!("nan or subnormal {}", of(x)))
                    }
                    mir::Op::FCmp(mir::FPred::Uno, x, y) if x == y => these.push(format!("nan {}", of(x))),
                    mir::Op::FCmp(mir::FPred::Uno, x, y) => these.push(format!("nan {} or {}", of(x), of(y))),
                    _ => {}
                }
            }
        }
        tests.push(these.join(", "));
    });
    let text = &module.0;
    // (the tests of each fast path, in `insns`' order: towards zero or to nearest none, floor its operand; a max or
    // min its result alone; a narrowing conversion its result, a widening one its operand; an integral value towards
    // zero or to nearest its result's NaN alone, floor its operand too)
    let (none, max, nan) = ("", "nan or subnormal result", "nan result");
    let want = [
        none,
        none,
        none,
        "subnormal operand",
        none,
        none,
        max,
        max,
        max,
        max,
        max,
        "nan or subnormal result",
        "nan or subnormal operand",
        nan,
        nan,
        nan,
        "subnormal operand, nan result",
        nan,
        nan,
        nan,
        max,
        max,
        "nan or subnormal operand",
        "nan or subnormal result",
    ];
    assert_eq!(tests, want);
    // (to an integer towards zero and to nearest: no check at all; floor keeps its own)
    for gone in ["toint.i32.s.0.zero", "toint.i32.s.0.roundeven", "toint.i32.s.0.round."] {
        assert!(!text.contains(&format!("lifter.fp.{gone}")), "{gone} is still checked");
    }
    for kept in ["toint.i32.s.0.floor", "rint.floor", "lifter.fp.max", "lifter.fp.cvt"] {
        assert!(text.contains(kept), "{kept}'s check is gone");
    }
    run_fp_harness(&module, "-DNATIVE_LIFT=0");
}

#[test]
#[cfg(target_arch = "x86_64")]
fn native_float_operations_are_the_arm_arm_s_under_ftz_and_daz() {
    // (sem::native's: FTZ and DAZ exactly when FPCR.FZ, and any NaN for a NaN)
    let mut plain = Vec::new();
    let module = module_of(&FP_INSNS.map(|w| [w]), true, |f| {
        plain.push(sem::native(f, false).plain);
        passes::simplify(f);
    });
    // (fmax and fmin, fcvt between single and double, their vector forms; fmax of halves)
    assert_eq!(plain, [0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 1, 1, 1, 0, 0, 0, 0, 0, 1, 0, 1, 1, 1, 1]);
    // (a group no line defines is no error to LLVM: the call has none of its attributes)
    let text = &module.0;
    for g in text.split_whitespace().filter(|w| w.strip_prefix('#').is_some_and(|n| n.parse::<u32>().is_ok())) {
        assert!(text.contains(&format!("\nattributes {g} = ")), "{g} is not defined");
    }
    run_fp_harness(&module, "-DNATIVE_LIFT=1");
}

/// [`FP_HARNESS`] run over these functions, if this host can.
fn run_fp_harness(module: &(String, Vec<String>), define: &str) {
    let Some(h) = Harness::new(&format!("fp{define}"), FP_HARNESS, module) else { return };
    if cfg!(all(target_arch = "x86_64", target_os = "linux")) {
        // (x86-64-v2, the oldest level a build is made for: SSE4.1's rounding, not a libm call)
        h.run(&["-O1", "-march=x86-64-v2", define, "-lm"]);
    }
}

/// The C harness of [`native_float_compares_are_the_arm_arm_s_under_daz`]: each function one compare and a RET (in
/// `insns`' order), run with FPCR.FZ off and on, the host's MXCSR with FTZ and DAZ exactly when FZ is on (as
/// `LONGSHOT_FP_NATIVE` keeps it), over the edge values (zeros, subnormals, the smallest normals, NaNs, infinities) and
/// random bits, subnormals among them, against the Arm ARM's compare of the operands FZ flushes.
#[cfg(target_arch = "x86_64")]
const CMP_HARNESS: &str = r#"
#include <xmmintrin.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
typedef struct { uint64_t x[32], pc; uint8_t nzcv[4]; int halted; uint64_t v[32][2]; uint64_t tpidr[2], fpcr, fpsr; uint8_t rest[864 - 816]; } Ctx;
uint8_t a64_dirty[4096 + 4096 / 256];
void a64_poll_cur(void) {}
FUNCTIONS
static uint64_t state = 0x2545f4914f6cdd1dull;
static uint64_t next(void) { state ^= state << 13; state ^= state >> 7; state ^= state << 17; return state; }
static double f32(uint32_t b) { float f; memcpy(&f, &b, 4); return f; }
static double f64(uint64_t b) { double d; memcpy(&d, &b, 8); return d; }
static double fl32(uint32_t b, int fz) { return f32(fz && !(b & 0x7f800000) ? b & 0x80000000 : b); }
static double fl64(uint64_t b, int fz) { return f64(fz && !(b & 0x7ff0000000000000ull) ? b & 0x8000000000000000ull : b); }
/* FPCompare's NZCV: unordered 0011, equal 0110, less 1000, greater 0010 */
static int nzcv(double a, double b) { return a != a || b != b ? 3 : a == b ? 6 : a < b ? 8 : 2; }
static int flags(const Ctx *c) { return c->nzcv[0] << 3 | c->nzcv[1] << 2 | c->nzcv[2] << 1 | c->nzcv[3]; }
static const uint32_t e32[] = {0, 0x80000000, 1, 0x80000001, 0x7fffff, 0x807fffff, 0x800000, 0x80800000, 0x3f800000,
    0xbf800000, 0x7f800000, 0xff800000, 0x7fc00000, 0x7f800001, 0xffc00001};
static const uint64_t e64[] = {0, 0x8000000000000000ull, 1, 0x8000000000000001ull, 0xfffffffffffffull,
    0x800fffffffffffffull, 0x10000000000000ull, 0x8010000000000000ull, 0x3ff0000000000000ull, 0xbff0000000000000ull,
    0x7ff0000000000000ull, 0xfff0000000000000ull, 0x7ff8000000000000ull, 0x7ff0000000000001ull, 0xfff8000000000001ull};
enum { N32 = sizeof e32 / sizeof *e32, N64 = sizeof e64 / sizeof *e64 };
static void run(void (*fn)(Ctx *), Ctx *c, int fz) {
    unsigned csr = _mm_getcsr();
    _mm_setcsr(fz ? csr | 0x8040 : csr & ~0x8040u); /* FTZ and DAZ as FZ */
    fn(IN(c));
    _mm_setcsr(csr);
}
int main(void) {
    for (int fz = 0; fz < 2; fz++)
        for (int n = 0; n < 40000; n++) {
            uint32_t p = n < N32 * N32 ? e32[n % N32] : (uint32_t)next(), q = n < N32 * N32 ? e32[n / N32] : (uint32_t)next();
            uint64_t pd = n < N64 * N64 ? e64[n % N64] : next(), qd = n < N64 * N64 ? e64[n / N64] : next();
            if (n >= N32 * N32 && n & 1) p &= 0x807fffff, pd &= 0x800fffffffffffffull; /* (a subnormal against anything) */
            if (n >= N32 * N32 && n & 2) q &= 0x807fffff, qd &= 0x800fffffffffffffull;
            double a = fl32(p, fz), b = fl32(q, fz), ad = fl64(pd, fz), bd = fl64(qd, fz);
            int bad = 0;
            Ctx c;
            memset(&c, 0, sizeof c); c.fpcr = (uint64_t)fz << 24;
            c.v[1][0] = p | (uint64_t)q << 32; c.v[1][1] = p | (uint64_t)q << 32;
            c.v[2][0] = q | (uint64_t)p << 32; c.v[2][1] = p | (uint64_t)q << 32;
            run(fns[0], &c, fz); bad |= (flags(&c) != nzcv(a, b)) << 0;
            run(fns[2], &c, fz); bad |= (flags(&c) != nzcv(a, 0)) << 2;
            run(fns[3], &c, fz);
            uint64_t eq = (a == b ? 0xffffffffull : 0) | (a == b ? 0xffffffffull : 0) << 32, same = (a == a ? 0xffffffffull : 0) | (b == b ? 0xffffffffull : 0) << 32;
            bad |= (c.v[0][0] != eq || c.v[0][1] != same) << 3;
            memset(&c, 0, sizeof c); c.fpcr = (uint64_t)fz << 24;
            c.v[1][0] = pd; c.v[1][1] = qd; c.v[2][0] = qd;
            run(fns[1], &c, fz); bad |= (flags(&c) != nzcv(ad, bd)) << 1;
            run(fns[4], &c, fz);
            bad |= (c.v[0][0] != (ad >= 0 ? ~0ull : 0) || c.v[0][1] != (bd >= 0 ? ~0ull : 0)) << 4;
            if (bad) {
                printf("FAIL fz %d (functions %x): s %08x %08x, d %016llx %016llx\n", fz, bad, p, q, (unsigned long long)pd, (unsigned long long)qd);
                return 1;
            }
        }
    return 0;
}
"#;

#[test]
#[cfg(target_arch = "x86_64")]
fn native_float_compares_are_the_arm_arm_s_under_daz() {
    // (sem::native gives each compare its operands unflushed: lifted as a build does, its passes after it, the
    // writer's denormal mode dynamic; in CMP_HARNESS's order)
    let insns = [
        [0x1e22_2020], // fcmp s1, s2
        [0x1e62_2020], // fcmp d1, d2
        [0x1e20_2028], // fcmp s1, #0.0
        [0x4e22_e420], // fcmeq v0.4s, v1.4s, v2.4s
        [0x6ee0_c820], // fcmge v0.2d, v1.2d, #0.0
    ];
    let module = module_of(&insns, true, |f| {
        assert!(sem::native(f, false).compares > 0, "{f}");
        passes::simplify(f);
        // (the flush was FPCR's only reader: a compare reads it no more)
        let fpcr =
            f.blocks().flat_map(|(_, b)| b.insts.clone()).filter(|&v| f.inst(v).op == mir::Op::Get(mir::Loc::Fpcr));
        assert_eq!(fpcr.count(), 0, "{f}");
    });
    let Some(h) = Harness::new("fpcompares", CMP_HARNESS, &module) else { return };
    if cfg!(target_os = "linux") {
        h.run(&["-O2", "-march=x86-64-v2"]);
    }
}

/// Whether this CPU runs what `-march=x86-64-v3` makes of a float test.
fn avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    return is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma");
    #[cfg(not(target_arch = "x86_64"))]
    false
}

/// The C harness of [`what_llvm_would_drop_is_flushed_as_the_arm_arm_s`]: each function's value of every pair of the
/// floats, with FPCR.FZ and without, under the MXCSR that gives.
const FOLD_HARNESS: &str = r#"
#include <immintrin.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
typedef struct { uint64_t x[32], pc; uint8_t nzcv[4]; int halted; uint64_t v[32][2], tpidr[2], fpcr; uint8_t rest[864 - 808]; } Ctx;
uint8_t a64_dirty[4096 + 4096 / 256];
void a64_poll_cur(void) {}
FUNCTIONS
static const uint32_t S[] = {0, 1, 0x123, 0x7fffff, 0x800000, 0x3f000000, 0x3f800000, 0x40000000, 0x7f800000};
static const uint64_t D[] = {0, 1, 0x123456, 0xfffffffffffffull, 0x10000000000000ull, 0x3ff0000000000000ull, 0x7ff0000000000000ull};
static uint32_t fs(int fz, uint32_t x) { return fz && !(x & 0x7f800000) ? x & 0x80000000 : x; }
static uint64_t fd(int fz, uint64_t x) { return fz && !(x & 0x7ffull << 52) ? x & 1ull << 63 : x; }
static float f(uint32_t x) { float r; memcpy(&r, &x, 4); return r; }
static int check(int k, int fz, const uint32_t *p, const uint32_t *q, const uint32_t *want, int bytes) {
    Ctx c; memset(&c, 0, sizeof c);
    c.fpcr = (uint64_t)fz << 24; memcpy(c.v[1], p, 16); memcpy(c.v[2], q, 16);
    unsigned saved = _mm_getcsr();
    if (fz) _mm_setcsr(saved | 0x8040);
    fns[k](IN(&c));
    _mm_setcsr(saved);
    uint8_t all[16] = {0}; memcpy(all, want, bytes);
    if (!memcmp(c.v[0], all, 16)) return 0;
    printf("FAIL function %d, fz %d: of %08x and %08x: %016llx %016llx\n", k, fz, p[0], q[0], (unsigned long long)c.v[0][1], (unsigned long long)c.v[0][0]);
    return 1;
}
int main(void) {
    int bad = 0;
    enum { NS = sizeof S / sizeof *S, ND = sizeof D / sizeof *D };
    for (int fz = 0; fz < 2; fz++) {
        for (int i = 0; i < 2 * NS; i++)
            for (int j = 0; j < 2 * NS; j++) {
                uint32_t x = S[i / 2] | (uint32_t)(i & 1) << 31, y = S[j / 2] | (uint32_t)(j & 1) << 31;
                uint32_t p[4] = {x, y, x, y}, q[4] = {y, x, x, y}, own[4], sel[4];
                for (int l = 0; l < 4; l++) {
                    own[l] = fs(fz, p[l]);
                    sel[l] = f(fs(fz, p[l])) < f(fs(fz, q[l])) ? p[l] : q[l];
                }
                uint64_t tiny = fz ? 0 : 0x36a0000000000000ull;
                bad |= check(0, fz, p, q, own, 4) | check(1, fz, p, q, own, 16) | check(3, fz, p, q, own, 8);
                bad |= check(4, fz, p, q, own, 4) | check(5, fz, p, q, sel, 16) | check(6, fz, p, q, own, 4);
                bad |= check(7, fz, p, q, (uint32_t *)&tiny, 8) | check(8, fz, p, q, own, 4);
                /* (halves, none a NaN: never flushed) */
                uint32_t h[4];
                for (int l = 0; l < 4; l++) h[l] = p[l] & 0xfbfffbff;
                bad |= check(9, fz, h, h, h, 16) | check(10, fz, h, h, h, 16) | check(11, fz, h, h, h, 8);
            }
        for (int i = 0; i < 2 * ND; i++) {
            uint64_t p[2] = {D[i / 2] | (uint64_t)(i & 1) << 63, D[i / 2]}, own[2] = {fd(fz, p[0]), fd(fz, p[1])};
            bad |= check(2, fz, (uint32_t *)p, (uint32_t *)p, (uint32_t *)own, 16);
        }
    }
    return bad;
}
"#;

#[test]
#[cfg(target_arch = "x86_64")]
fn what_llvm_would_drop_is_flushed_as_the_arm_arm_s() {
    // (operations whose value is an operand's but for FZ's flush, and a select of what a compare read, which is not
    // flushed. Lifted as a build does; in FOLD_HARNESS's order)
    const NOP: u32 = 0xd503_201f;
    let funcs: [[u32; 3]; 12] = [
        [0x1e21_4820, NOP, NOP],                 // fmax s0, s1, s1
        [0x4ea1_f420, NOP, NOP],                 // fmin v0.4s, v1.4s, v1.4s
        [0x4e61_f420, NOP, NOP],                 // fmax v0.2d, v1.2d, v1.2d
        [0x0ea1_f420, NOP, NOP],                 // fmin v0.2s, v1.2s, v1.2s
        [0x1e22_c020, 0x1e62_4000, NOP],         // fcvt d0, s1; fcvt s0, d0
        [0x6ea1_e440, 0x6e62_1c20, NOP],         // fcmgt v0.4s, v2.4s, v1.4s; bsl v0.16b, v1.16b, v2.16b
        [0x52bf_f008, 0x1e27_0103, 0x1e23_4820], // mov w8, #0xff800000; fmov s3, w8; fmax s0, s1, s3
        [0x5280_0028, 0x1e27_0103, 0x1e22_c060], // mov w8, #1; fmov s3, w8; fcvt d0, s3
        [0x52bf_f008, 0x1e27_0103, 0x1e21_4860], // mov w8, #0xff800000; fmov s3, w8; fmax s0, s3, s1
        [0x4e41_3420, NOP, NOP],                 // fmax v0.8h, v1.8h, v1.8h
        [0x4ec1_3420, NOP, NOP],                 // fmin v0.8h, v1.8h, v1.8h
        [0x0e41_3420, NOP, NOP],                 // fmax v0.4h, v1.4h, v1.4h
    ];
    let module = module_of(&funcs, true, |f| {
        sem::native(f, false);
        passes::simplify(f);
    });
    let Some(h) = Harness::new("folds", FOLD_HARNESS, &module) else { return };
    h.run(&["-O2", "-march=x86-64-v2"]);
    if avx2() {
        h.run(&["-O2", "-march=x86-64-v3"]);
    }
}

#[test]
#[cfg(target_arch = "x86_64")]
fn an_add_after_a_write_of_fpcr_runs_with_the_new_flush_mode() {
    // fadd s2, s0, s1 / msr fpcr, x4 / fadd s3, s0, s1
    let module = module_of(&[[0x1e21_2802, 0xd51b_4404, 0x1e21_2803]], true, |f| {
        sem::native(f, false);
        passes::simplify(f);
    });
    let harness = r#"
#include <immintrin.h>
#include <stdint.h>
#include <stdio.h>
typedef struct { uint64_t x[32], pc; uint8_t nzcv[4]; int halted; uint64_t v[32][2], tpidr[2], fpcr; uint8_t rest[864 - 808]; } Ctx;
uint8_t a64_dirty[4096 + 4096 / 256];
void a64_poll_cur(void) {}
void a64_fpn_mxcsr(uint64_t fpcr) {
    _mm_setcsr((_mm_getcsr() & ~0x8040u) | (fpcr & (1u << 24) ? 0x8040u : 0));
}
FUNCTIONS
int main(void) {
    unsigned saved = _mm_getcsr();
    for (unsigned fz = 0; fz < 2; fz++) {
        Ctx c = {0};
        c.fpcr = fz << 24;
        c.x[4] = (1 - fz) << 24;
        c.v[0][0] = c.v[1][0] = 1;   /* add the smallest positive single to itself */
        a64_fpn_mxcsr(c.fpcr);
        fns[0](IN(&c));
        _mm_setcsr(saved);
        if (c.v[2][0] != (fz ? 0 : 2) || c.v[3][0] != (fz ? 2 : 0) || c.fpcr != c.x[4]) {
            printf("FZ %u: before %llx, after %llx\n", fz, (unsigned long long)c.v[2][0], (unsigned long long)c.v[3][0]);
            return 1;
        }
    }
    return 0;
}
"#;
    let Some(h) = Harness::new("fpcr-add", harness, &module) else { return };
    for level in ["-O1", "-O2"] {
        h.run(&[level, "-march=x86-64-v2"]);
        if avx2() {
            h.run(&[level, "-march=x86-64-v3"]);
        }
    }
}

#[test]
#[cfg(target_arch = "x86_64")]
fn a_max_after_a_write_of_fpcr_is_not_the_one_before_it() {
    // (each the same operation twice, the one after the write flushing as it says)
    let msr = 0xd51b_4405; // msr fpcr, x5
    let funcs = [
        [0x1e22_4823, msr, 0x1e22_4820], // fmax s3, s1, s2; ...; fmax s0, s1, s2
        [0x1e62_5823, msr, 0x1e62_5820], // fmin d3, d1, d2; ...; fmin d0, d1, d2
        [0x4e22_f423, msr, 0x4e22_f420], // fmax v3.4s, v1.4s, v2.4s; ...; fmax v0.4s, v1.4s, v2.4s
    ];
    // (optimised, as a function whose write is further calls away is)
    let module = module_of(&funcs, true, |f| {
        sem::native(f, true);
        f.as_written = false;
        passes::simplify(f);
    });
    let Some(h) = Harness::new("fpcr", "FUNCTIONS", &module) else { return };
    h.clang(&["-O2", "-march=x86-64-v3", "f.ll", "-S", "-o", "f.s"]);
    let text = std::fs::read_to_string(h.dir.join("f.s")).unwrap();
    for (name, op) in module.1.iter().zip(["vmaxss", "vminsd", "vmaxps"]) {
        let body = text.split_once(&format!("{name}:")).expect("the function").1;
        let body = &body[..body.find("ret").expect("its return")];
        assert_eq!(body.matches(op).count(), 2, "{op}:\n{body}");
    }
}

/// A compare before a write of FPCR is made before the host's flush changes: LLVM, free to, makes it where its flags are
/// stored, after the write.
#[test]
#[cfg(target_arch = "x86_64")]
fn a_compare_before_a_write_of_fpcr_stays_before_it() {
    let funcs = [[0x1e22_2020, 0x1a9f_57e0, 0xd51b_4405]]; // fcmp s1, s2; cset w0, mi; msr fpcr, x5
    let module = module_of(&funcs, true, |f| {
        sem::native(f, false);
        passes::simplify(f);
    });
    let Some(h) = Harness::new("fpcr-compare", "FUNCTIONS", &module) else { return };
    for level in ["-O1", "-O2"] {
        h.clang(&[level, "-march=x86-64-v3", "f.ll", "-S", "-o", "f.s"]);
        let text = std::fs::read_to_string(h.dir.join("f.s")).unwrap();
        let body = text.split_once(&format!("{}:", module.1[0])).expect("the function").1;
        let before = body.split_once("a64_fpn_mxcsr").expect("the host told of the write").0;
        assert!(before.contains("ucomiss"), "{level}:\n{before}");
    }
}

/// The C harness of [`a_table_lookup_is_a_byte_shuffle_and_the_arm_arm_s`]: TBL and TBX of 1 to 4 registers (wrapping
/// from V31 to V0), 8 and 16 bytes, with indexes on both sides of the table's end.
const TBL_HARNESS: &str = r#"
#include <stdint.h>
#include <stdio.h>
#include <string.h>
typedef struct { uint64_t x[32], pc; uint8_t nzcv[4]; int halted; uint64_t v[32][2]; uint8_t rest[864 - 784]; } Ctx;
uint8_t a64_dirty[4096 + 4096 / 256];
void a64_poll_cur(void) {}
FUNCTIONS
static uint64_t state = 0x2545f4914f6cdd1dull;
static uint64_t next(void) { state ^= state << 13; state ^= state >> 7; state ^= state << 17; return state; }
int main(void) {
    for (int k = 0; k < 16; k++)
        for (int n = 0; n < 20000; n++) {
            int regs = (k & 3) + 1, tbx = k >> 2 & 1, l = k >> 3 ? 16 : 8;
            Ctx c; memset(&c, 0, sizeof c);
            for (int i = 0; i < 64; i++) c.v[i / 2][i % 2] = next();
            uint8_t idx[16], old[16], want[16] = {0}, table[64];
            for (int i = 0; i < 16; i++) idx[i] = n & 1 ? next() : next() % (16 * regs + 4);
            memcpy(c.v[5], idx, 16); memcpy(old, c.v[7], 16);
            for (int r = 0; r < regs; r++) memcpy(table + 16 * r, c.v[(30 + r) & 31], 16);
            for (int i = 0; i < l; i++) want[i] = idx[i] < 16 * regs ? table[idx[i]] : tbx ? old[i] : 0;
            fns[k](IN(&c));
            if (memcmp(c.v[7], want, 16)) { printf("FAIL %d registers, tbx %d, %d bytes\n", regs, tbx, l); return 1; }
        }
    return 0;
}
"#;

#[test]
#[cfg(target_arch = "x86_64")]
fn two_tables_with_the_same_indices_across_a_slow_path_are_two_shuffles() {
    // tbl v7.8b, {v30.16b}, v5.8b / frecps v3.4s, v7.4s, v1.4s / tbl v9.8b, {v3.16b}, v5.8b
    let img = image(&[0x0e05_03c7, 0x4e21_fce3, 0x0e05_0069, RET]);
    let mut f = Program::new(&img, &plan(&[(BASE, 4)]), &NONE).lift(BASE).unwrap().body;
    passes::simplify(&mut f);
    f.verify().unwrap();
    let mut m = llvm::Module::new(llvm::Options { slim: llvm::Slim::ON, ..llvm::Options::default() });
    m.add(&f, llvm::Runs::default());
    let module = (m.finish(), vec![f.name()]);
    let Some(h) = Harness::new("tbl-reuse", "FUNCTIONS", &module) else { return };
    for cpu in ["-march=x86-64-v2", "-march=x86-64-v3"] {
        h.clang(&["-O2", cpu, "f.ll", "-S", "-o", "f.s"]);
        let text = std::fs::read_to_string(h.dir.join("f.s")).unwrap();
        let body = text.split_once(&format!("{}:", module.1[0])).expect("the function").1;
        let body = &body[..body.find("ret").expect("its return")];
        assert_eq!(body.matches("pshufb").count(), 2, "{cpu}:\n{body}");
        assert!(!body.contains("pinsrb"), "{cpu}:\n{body}");
    }
}

#[test]
fn a_table_lookup_is_a_byte_shuffle_and_the_arm_arm_s() {
    // (tbl and tbx v7, { v30 and on }, v5; after an 8-byte one fmov d7, d7, which reads the low half alone, as most
    // readers of one do, and changes nothing)
    let insns: [[u32; 2]; 16] = std::array::from_fn(|k| {
        let (k, upper) = (k as u32, k >= 8);
        let table = 0x0e05_03c7 | (k & 3) << 13 | (k >> 2 & 1) << 12 | u32::from(upper) << 30;
        [table, if upper { 0xd503_201f } else { 0x1e60_40e7 }]
    });
    let module = module_of(&insns, false, |f| _ = passes::simplify(f));
    let Some(h) = Harness::new("tbl", TBL_HARNESS, &module).filter(|_| cfg!(target_arch = "x86_64")) else { return };
    let flags = ["-O2", "-march=x86-64-v3"];
    h.clang(&[&flags[..], &["f.ll", "-S", "-o", "f.s"]].concat());
    let text = std::fs::read_to_string(h.dir.join("f.s")).unwrap();
    for (k, name) in module.1.iter().enumerate() {
        let body = text.split_once(&format!("{name}:")).expect("the function").1;
        let body = &body[..body.find("ret").expect("its return")];
        assert_eq!(body.matches("vpshufb").count(), (k & 3) + 1, "{:#x}:\n{body}", insns[k][0]);
        assert!(!body.contains("vpinsrb"), "{:#x} byte by byte:\n{body}", insns[k][0]);
    }
    if cfg!(target_os = "linux") && avx2() {
        h.run(&flags);
    }
}

// ---- more sites' contracts, run: the rules' gates and values, a replaced call while on, the entry hook's size
// boundary, two sites at one instruction, a callback's flags ----

/// The C harness of [`more_sites_behave_as_their_contracts_say`].
const MORE_HARNESS: &str = r#"
#include <stdint.h>
#include <stdio.h>
#include <string.h>
typedef struct { uint64_t x[32], pc; uint8_t nzcv[4]; int halted; uint64_t v[32][2]; uint8_t rest[864 - 784]; } Ctx;
uint8_t a64_dirty[4096 + 4096 / 256];   /* (the marks and their summary: rt/a64.h A64_DIRTY_BYTES) */
static int answer, calls, hook_calls;
static char order[8];
static uint64_t seen_callee, seen_lr;
volatile uint32_t hos_scale;
volatile uint64_t hos_note;
volatile uint32_t hos_or;
_Thread_local uint64_t hos_site_callee;
#define IN(c) ((Ctx *)((char *)(c) + 128))   /* (a lifted function's argument: rt/a64.h a64_ctx_bias) */
void f_80000000(Ctx *); void f_80000008(Ctx *); void f_80000010(Ctx *); void f_80000018(Ctx *);
void f_80000020(Ctx *); void f_80000028(Ctx *); void f_80000034(Ctx *); void f_80000040(Ctx *);
/* the replaced bl's callback: what it is told, then the call itself, as a callback makes it */
static int cb_call(Ctx *c) { calls++; seen_callee = hos_site_callee; seen_lr = c->x[30]; f_80000020(IN(c)); return 0; }
static int cb_pre(Ctx *c) { (void)c; strcat(order, "p"); return 0; }
static int cb_take(Ctx *c) { (void)c; strcat(order, "t"); return answer; }
static int cb_flags(Ctx *c) { calls++; c->nzcv[1] = 1; return 0; }   /* (Z set: the b.eq after it is taken) */
int entry_sym_memset(Ctx *c) { (void)c; hook_calls++; return 1; }
#define SITE(id, fn) volatile uint8_t hos_site_on_##id; int (*volatile hos_site_fn_##id)(Ctx *) = fn;
SITE(t_call, cb_call) SITE(t_pre, cb_pre) SITE(t_take, cb_take) SITE(t_flags, cb_flags)
static int bad;
#define CHECK(what, cond) do { if (!(cond)) { printf("FAIL %s\n", what); bad = 1; } } while (0)
static Ctx run(void (*f)(Ctx *), uint64_t x0, uint64_t x2, int on, int yes) {
    Ctx c; memset(&c, 0, sizeof c); c.x[0] = x0; c.x[2] = x2; calls = hook_calls = 0; answer = yes; order[0] = 0;
    seen_callee = seen_lr = ~0ull;
    hos_site_on_t_call = hos_site_on_t_pre = hos_site_on_t_take = hos_site_on_t_flags = on;
    f(IN(&c)); return c;
}
int main(void) {
    /* scale_f32 after the add: s0 *= value, unless the value is 0 or 1.0, when V0 keeps all of its 16 bytes */
    {
        Ctx c; memset(&c, 0, sizeof c); float three = 3.0f, two = 2.0f, one = 1.0f, out; uint32_t k;
        memcpy(&c.v[0][0], &three, 4); c.v[0][1] = 7; memcpy(&k, &two, 4); hos_scale = k;
        f_80000000(IN(&c)); memcpy(&out, &c.v[0][0], 4);
        CHECK("scale on", out == 6.0f && c.v[0][1] == 0);
        memset(&c, 0, sizeof c); memcpy(&c.v[0][0], &three, 4); c.v[0][1] = 7; memcpy(&k, &one, 4); hos_scale = k;
        f_80000000(IN(&c)); memcpy(&out, &c.v[0][0], 4);
        CHECK("scale 1.0 is off", out == 3.0f && c.v[0][1] == 7);
        memset(&c, 0, sizeof c); memcpy(&c.v[0][0], &three, 4); c.v[0][1] = 7; hos_scale = 0;
        f_80000000(IN(&c));
        CHECK("scale 0 is off", c.v[0][1] == 7);
    }
    /* note_u64 after the add: the value noted is x0 after it */
    { Ctx c = run(f_80000008, 5, 0, 1, 0); CHECK("note", hos_note == 6 && c.x[0] == 6); }
    /* a replaced bl, on: x30 its return address, hos_site_callee the function it calls, and the callback's call runs */
    { Ctx c = run(f_80000010, 5, 0, 1, 0);
      CHECK("replaced bl on", calls == 1 && seen_callee == 0x80000020 && seen_lr == 0x80000014 && c.x[0] == 15); }
    { Ctx c = run(f_80000010, 5, 0, 0, 0); CHECK("replaced bl off", calls == 0 && c.x[0] == 15); }
    /* memset's entry hook from 8 bytes: 7 runs the function, exactly 8 asks the host (which answers: done) */
    { Ctx c = run(f_80000018, 5, 7, 1, 0); CHECK("entry hook under its size", hook_calls == 0 && c.x[0] == 6); }
    { Ctx c = run(f_80000018, 5, 8, 1, 0); CHECK("entry hook at its size", hook_calls == 1 && c.x[0] == 5); }
    /* a before site and a branch site at one cbz: the before's first, then the branch's */
    { Ctx c = run(f_80000028, 5, 0, 1, 1); CHECK("before then branch, taken", !strcmp(order, "pt") && c.x[0] == 5); }
    { Ctx c = run(f_80000028, 5, 0, 1, 0); CHECK("before then branch, not", !strcmp(order, "pt") && c.x[0] == 6); }
    /* a callback that sets Z before a b.eq: the branch reads it */
    { Ctx c = run(f_80000034, 5, 0, 1, 0); CHECK("callback's flags read", calls == 1 && c.x[0] == 5); }
    { Ctx c = run(f_80000034, 5, 0, 0, 0); CHECK("callback off", calls == 0 && c.x[0] == 6); }
    /* or_u32 on w1 (x1's high half set) before x0 = x1 + 1: ORed into w1 as a W write, zero-extended, and the add
       reads it so; 0 leaves all of x1, and the add reads that */
    { Ctx c; memset(&c, 0, sizeof c); c.x[1] = 0xffffffff00000004ull; hos_or = 3; f_80000040(IN(&c));
      CHECK("or on", c.x[1] == 7 && c.x[0] == 8); }
    { Ctx c; memset(&c, 0, sizeof c); c.x[1] = 0xffffffff00000004ull; hos_or = 0; f_80000040(IN(&c));
      CHECK("or 0 is off", c.x[1] == 0xffffffff00000004ull && c.x[0] == 0xffffffff00000005ull); }
    return bad;
}
"#;

#[test]
fn more_sites_behave_as_their_contracts_say() {
    let Some(clang) = clang() else { return };
    if !(cfg!(target_arch = "x86_64") && cfg!(target_os = "linux")) {
        return;
    }
    const ADD_X0_10: u32 = 0x9100_2800; // add x0, x0, #10
    const BL_FWD_16: u32 = 0x9400_0004; // bl #16
    const BEQ_8: u32 = 0x5400_0040; // b.eq #8
    const ADD_X0_X1: u32 = 0x9100_0420; // add x0, x1, #1
    let words = [
        ADD_X0_1, RET, // 0x00: scale_f32 after the add
        ADD_X0_1, RET, // 0x08: note_u64 after the add
        BL_FWD_16, RET, // 0x10: a replaced bl of 0x20
        ADD_X0_1, RET, // 0x18: memset's entry hook
        ADD_X0_10, RET, // 0x20: what the bl calls
        CBZ_X0_8, ADD_X0_1, RET, // 0x28: a before and a branch site at the cbz
        BEQ_8, ADD_X0_1, RET, // 0x34: a callback setting Z before the b.eq
        ADD_X0_X1, RET, // 0x40: or_u32 on w1 before an add reading x1
    ];
    let img = image(&words);
    let fs = [(0x00, 2), (0x08, 2), (0x10, 2), (0x18, 2), (0x20, 2), (0x28, 3), (0x34, 3), (0x40, 2)];
    let p = plan(&fs.map(|(o, n)| (BASE + o, n)));
    let scale = Hook::Rule { rule: Rule::ScaleF32, value: "scale".into(), symbol: "hos_scale".into() };
    let note = Hook::Rule { rule: Rule::NoteU64, value: "note".into(), symbol: "hos_note".into() };
    let or = Hook::Rule { rule: Rule::OrU32, value: "or".into(), symbol: "hos_or".into() };
    let mut e = edits_of(
        &img,
        &p,
        vec![
            site("t.scale", BASE, Point::After { pc: BASE }, scale, vec![arg(RegClass::S, 0, ArgType::F32, "out")]),
            site(
                "t.note",
                BASE + 8,
                Point::After { pc: BASE + 8 },
                note,
                vec![arg(RegClass::X, 0, ArgType::U64, "what")],
            ),
            site(
                "t.call",
                BASE + 0x10,
                Point::Replace { pc: BASE + 0x10, callee: Some(BASE + 0x20) },
                Hook::Callback,
                vec![],
            ),
            site("t.pre", BASE + 0x28, Point::Before { pc: BASE + 0x28 }, Hook::Callback, vec![]),
            site("t.take", BASE + 0x28, Point::Branch { pc: BASE + 0x28 }, Hook::Callback, vec![]),
            site("t.flags", BASE + 0x34, Point::Before { pc: BASE + 0x34 }, Hook::Callback, vec![]),
            site(
                "t.or",
                BASE + 0x40,
                Point::Before { pc: BASE + 0x40 },
                or,
                vec![arg(RegClass::W, 1, ArgType::U32, "out")],
            ),
        ],
        &[],
    );
    let hook = edits::entry_hooks::EntryHook { symbol: "memset".into(), least: 8 };
    e.entry(BASE + 0x18).or_default().entry = edits::entry_hooks::code(&hook);
    let opts = llvm::Options { polls: false, mark_bitmap: false, dirty_pages: 4096, ..llvm::Options::default() };
    let mut m = llvm::Module::new(opts);
    for &(o, _) in &fs {
        let mut l = Program::new(&img, &p, &e).lift(BASE + o).unwrap();
        for g in l.functions_mut() {
            passes::simplify(g);
            g.verify().unwrap();
        }
        for g in l.functions() {
            m.add(g, llvm::Runs::default());
        }
    }
    let dir = std::env::temp_dir().join(format!("longshot-builder-more-sites-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("f.ll"), m.finish()).unwrap();
    std::fs::write(dir.join("h.c"), MORE_HARNESS).unwrap();
    let exe = dir.join("t");
    let built = std::process::Command::new(clang)
        .args(["-O1", "-Wno-override-module"])
        .arg(dir.join("h.c"))
        .arg(dir.join("f.ll"))
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let ran = std::process::Command::new(&exe).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stdout));
}

// ---- the lifter's key covers every crate that shapes the lifted code ----

mod key_crates {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/key_crates.rs"));

    /// The workspace's path crates a crate's Cargo.toml depends on (its [dependencies], not dev or build).
    fn deps(crates: &std::path::Path, name: &str) -> Vec<String> {
        let text = std::fs::read_to_string(crates.join(name).join("Cargo.toml")).unwrap();
        let mut out = Vec::new();
        let mut in_deps = false;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                in_deps = line == "[dependencies]";
                continue;
            }
            let Some(dep) = line.split(['.', '=', ' ']).next().filter(|d| in_deps && !d.is_empty()) else { continue };
            if crates.join(dep).join("Cargo.toml").is_file() {
                out.push(dep.to_string());
            }
        }
        out
    }

    #[test]
    fn every_workspace_crate_lift_depends_on_is_in_the_lifter_s_key_or_says_why_not() {
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let (mut seen, mut todo) = (std::collections::BTreeSet::new(), vec!["lift".to_string()]);
        while let Some(c) = todo.pop() {
            if seen.insert(c.clone()) {
                todo.extend(deps(&crates, &c));
            }
        }
        assert!(seen.contains("cfg") && seen.contains("a64"), "the closure is read: {seen:?}");
        // (a crate under an exempt one is still checked: sites' and edits' own dependencies shape code too)
        let missing: Vec<&String> =
            seen.iter().filter(|c| !CRATES.contains(&c.as_str()) && !NOT_IN_KEY.iter().any(|(n, _)| n == c)).collect();
        assert!(
            missing.is_empty(),
            "lift depends on {missing:?}: add them to key_crates.rs's CRATES (or NOT_IN_KEY, why)"
        );
        let _ = FILES;
    }
}
