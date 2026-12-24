//! The hooks on the stand-in host: which callbacks the switch installs, what a hook hands back and writes against
//! the kernel run on the same bytes, the declines, check mode's compare, and the log's line. The kernels themselves
//! are held to their specs by game/tests/cloth/ (their exactness against the game's routine is held offline, in an
//! Arm emulator: it needs the game).

use core::sync::atomic::Ordering::Relaxed;

use game_sites::{Handler, SiteId};
use host_sys::Ctx;
use host_sys::fake;

use crate::check::SPAN;
use crate::declines::{self, Class};
use crate::stats::{self, Pass, S};
use crate::{Mode, ffi, test_start};

const SLOTS: u64 = 0x1000_0000;
const DATA: u64 = 0x2000_0000;
const RECS: u64 = 0x3000_0000;
const OBJ: u64 = 0x4000_0000;
const STACK: u64 = 0x5000_0000;

/// The site's callback run on `c`, as the hook would.
fn run(site: &str, c: &mut Ctx) -> i32 {
    let f = crate::callbacks().into_iter().find(|(s, _)| *s == site).unwrap_or_else(|| panic!("{site}: no callback")).1;
    Handler::Fn(f).run_for_test(SiteId::by_name(site).expect("a site of the table"), c)
}

fn f32s(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

/// A link record: u16 a, u16 b, rest length, stiffness.
fn link(a: u16, b: u16, rest: f32, k: f32) -> Vec<u8> {
    let mut v = a.to_le_bytes().to_vec();
    v.extend_from_slice(&b.to_le_bytes());
    v.extend(f32s(&[rest, k]));
    v
}

/// Eight particles in a row 2 apart, inverse mass 1, and the records (the object at OBJ, its records at RECS); the
/// context at the loop's site.
fn link_cloth(recs: &[Vec<u8>]) -> Ctx {
    fake::map(SLOTS, SPAN as usize);
    fake::map(DATA, SPAN as usize);
    fake::map(RECS, 0x1000);
    fake::map(OBJ, 0x100);
    for i in 0..8u64 {
        fake::write(SLOTS + 16 * i, &f32s(&[2.0 * i as f32, 0.5, 0.0, 0.0]));
        fake::write(DATA + 16 * i, &f32s(&[0.0, 1.0, 0.0, 0.0]));
    }
    fake::write(RECS, &recs.concat());
    fake::write_u64(OBJ + 0x28, RECS);
    let mut c = Ctx::zeroed();
    c.x[9] = recs.len() as u64;
    c.x[20] = OBJ;
    c.x[23] = SLOTS;
    c.x[24] = DATA;
    c.vreg[0] = [u64::from(1.0f32.to_bits()), 0];
    c
}

/// The link kernel on host copies of the same bytes: the slots it leaves, and the links it did.
fn link_kernel(recs: &[Vec<u8>]) -> (Vec<u8>, u32) {
    let mut slots = fake::read(SLOTS, SPAN as usize);
    let data = fake::read(DATA, SPAN as usize);
    let links: Vec<u8> = recs.concat();
    let mut b = ffi::LinkPass {
        slots: slots.as_mut_ptr(),
        particles: data.as_ptr(),
        links: links.as_ptr(),
        n: recs.len() as u32,
        scale: 1.0f32.to_bits(),
        fz: 0,
        fpsr_in: crate::FPSR_IN,
        done: 0,
        fpsr: 0,
        slot_lo: 0,
        slot_hi: 0,
        why: 0,
        end: [0; 18],
    };
    // SAFETY: every pointer is a host buffer of the interface's size.
    unsafe { ffi::cloth_link_pass(&mut b) };
    (slots, b.done)
}

fn stub_routine(at: u64) {
    fake::add_function(at, |_| host_sys::call::CallResult { x0: 0, s0: 0.0, s1: 0.0 });
}

#[test]
fn the_switch_decides_the_callbacks() {
    let _g = test_start(Mode::Off);
    assert!(crate::callbacks().is_empty(), "HOS_NATIVE_CLOTH=0: no hook");
    crate::MODE.store(Mode::On as u8, Relaxed);
    let on: Vec<&str> = crate::callbacks().iter().map(|(s, _)| *s).collect();
    assert_eq!(on.len(), 14);
    assert!(on.iter().all(|s| !s.ends_with("End")), "the ways out only in check mode");
    crate::MODE.store(Mode::Check as u8, Relaxed);
    let mut check: Vec<&str> = crate::callbacks().iter().map(|(s, _)| *s).collect();
    // every cloth site of the table has its callback, and every callback names a site of the table
    let mut table: Vec<&str> = SiteId::all()
        .map(SiteId::name)
        .filter(|n| n.starts_with("cloth.") && !matches!(*n, "cloth.solve" | "cloth.time"))
        .collect();
    table.sort_unstable();
    check.sort_unstable();
    assert_eq!(table, check);
    assert_eq!(*crate::ENDS_MISSING.lock().unwrap(), (None, 0));
}

#[test]
fn the_mode_is_read_by_the_switches_rule() {
    let _g = test_start(Mode::On);
    for (v, m) in [("0", Mode::Off), ("off", Mode::Off), ("No", Mode::Off), ("", Mode::Off), ("1", Mode::On)] {
        fake::set_switch("HOS_NATIVE_CLOTH", v);
        assert_eq!(crate::read_mode(), m, "{v:?}");
    }
    for v in ["check", "Check"] {
        fake::set_switch("HOS_NATIVE_CLOTH", v);
        assert_eq!(crate::read_mode(), Mode::Check);
    }
}

#[test]
fn a_link_pass_done_whole_is_the_kernels_and_jumps() {
    let _g = test_start(Mode::On);
    let recs = [link(0, 1, 1.0, 0.5), link(1, 2, 1.0, 0.5), link(2, 3, 1.5, 0.25)];
    let mut c = link_cloth(&recs);
    let (want, done) = link_kernel(&recs);
    assert_eq!(done, 3);
    let before = fake::read(SLOTS, 64);
    assert_eq!(run("cloth.links", &mut c), 1, "done: the jump to the way out");
    let got = fake::read(SLOTS, SPAN as usize);
    assert!(got == want, "the guest's slots are the kernel's");
    assert_ne!(&got[..64], &before[..], "the links moved");
    assert_eq!(c.x[9], 3, "nothing handed back");
    assert_eq!(fake::marks(), vec![(SLOTS, 64)], "slots 0..3 marked");
    stats::flush_now();
    assert_eq!(stats::total(Pass::Link, S::All), 1);
    assert_eq!(stats::total(Pass::Link, S::RecNative), 3);
}

#[test]
fn a_link_pass_stopped_hands_the_loop_its_state() {
    let _g = test_start(Mode::On);
    let recs = [link(0, 1, 1.0, 0.5), link(1, 2, f32::NAN, 0.5), link(2, 3, 1.0, 0.5)];
    let mut c = link_cloth(&recs);
    let (want, done) = link_kernel(&recs);
    assert_eq!(done, 1, "the kernel stops at the out-of-class record");
    assert_eq!(run("cloth.links", &mut c), 0, "the lifted loop goes on");
    assert!(fake::read(SLOTS, SPAN as usize) == want);
    assert_eq!((c.x[9], c.x[10], c.x[11]), (2, RECS + 4 + 12, 0x7f_ffff), "the loop's state at record 1");
    stats::flush_now();
    assert_eq!(stats::total(Pass::Link, S::Part), 1);
    assert_eq!((stats::total(Pass::Link, S::RecNative), stats::total(Pass::Link, S::RecLifted)), (1, 2));
    assert_eq!(declines::find(Pass::Link, "a link value outside the exactness class", Class::Kernel), Some((1, 2)));
}

#[test]
fn a_closed_gate_or_missing_memory_declines_and_writes_nothing() {
    let _g = test_start(Mode::On);
    let recs = [link(0, 1, 1.0, 0.5)];
    let mut c = link_cloth(&recs);
    let before = fake::read(SLOTS, 64);
    c.fpcr = 1 << 22; // (round towards plus infinity)
    assert_eq!(run("cloth.links", &mut c), 0);
    c.fpcr = 0;
    c.x[24] = 0x7000_0000; // (no particle data there)
    assert_eq!(run("cloth.links", &mut c), 0);
    assert_eq!(fake::read(SLOTS, 64), before);
    assert!(fake::marks().is_empty());
    assert_eq!(c.x[9], 1);
    stats::flush_now();
    assert_eq!(stats::total(Pass::Link, S::Gate), 1);
    assert_eq!(stats::total(Pass::Link, S::Declined), 2);
    assert_eq!(declines::find(Pass::Link, "gate: FPCR", Class::Call), Some((1, 1)));
    assert_eq!(declines::find(Pass::Link, "memory: particle data (1 MB)", Class::Call), Some((1, 1)));
}

#[test]
fn check_mode_compares_at_the_way_out_and_keeps_the_lifted_result() {
    let _g = test_start(Mode::Check);
    let recs = [link(0, 1, 1.0, 0.5), link(1, 2, 1.0, 0.5)];
    let mut c = link_cloth(&recs);
    let (want, _) = link_kernel(&recs);
    let entry = fake::read(SLOTS, SPAN as usize);
    assert_eq!(run("cloth.links", &mut c), 0, "check mode: the lifted loop runs");
    assert!(fake::read(SLOTS, SPAN as usize) == entry, "the kernel wrote a copy");
    // (the lifted loop, as exact: the kernel's bytes)
    fake::write(SLOTS, &want[..64]);
    assert_eq!(run("cloth.linksEnd", &mut c), 0);
    stats::flush_now();
    assert_eq!((stats::total(Pass::Link, S::Checked), stats::total(Pass::Link, S::Mismatch)), (1, 0));
    // a lifted loop that left one byte otherwise: a mismatch
    fake::write(SLOTS, &entry[..64]);
    assert_eq!(run("cloth.links", &mut c), 0);
    let mut off = want[..64].to_vec();
    off[17] ^= 1;
    fake::write(SLOTS, &off);
    run("cloth.linksEnd", &mut c);
    stats::flush_now();
    assert_eq!((stats::total(Pass::Link, S::Checked), stats::total(Pass::Link, S::Mismatch)), (2, 1));
    let lines = fake::log_lines();
    assert!(
        lines
            .iter()
            .any(|(_, l)| l.contains("MISMATCH (the first) in link f_81c86720") && l.contains("particle 1 byte 1")),
        "{lines:?}"
    );
    // a way out with nothing pending compares nothing
    run("cloth.linksEnd", &mut c);
    stats::flush_now();
    assert_eq!(stats::total(Pass::Link, S::Checked), 2);
}

#[test]
fn the_tethers_hand_back_their_loop_state() {
    let _g = test_start(Mode::On);
    // (12-byte records i, j, rest, stiffness; the second out of class)
    let recs = [link(0, 1, 1.0, 0.5), link(0, 2, 1.0e30, 0.5)];
    let mut c = link_cloth(&recs);
    c.vreg[7] = [1, 2];
    assert_eq!(run("cloth.tethers", &mut c), 0);
    assert_eq!((c.x[9], c.x[10], c.x[11], c.vreg[7]), (1, RECS + 4 + 12, 0x7f_ffff, [0, 0]));
    stats::flush_now();
    assert_eq!(stats::total(Pass::Tether, S::Part), 1);
}

#[test]
fn an_entry_site_with_nothing_to_do_returns_and_check_mode_runs_the_routine() {
    let _g = test_start(Mode::On);
    let mut c = Ctx::zeroed();
    // (no lifted routine: the hook stands aside)
    assert_eq!(run("cloth.bend", &mut c), 0);
    stub_routine(crate::layout::BEND_FN);
    stub_routine(crate::layout::PM_FN);
    assert_eq!(run("cloth.bend", &mut c), 1, "a count below 1: returns at once");
    assert_eq!(run("cloth.matrices", &mut c), 1, "no entry: returns at once");
    c.x[0] = 4;
    c.fpcr = 1 << 23;
    assert_eq!(run("cloth.bend", &mut c), 0, "the gate: the routine runs lifted");
    crate::MODE.store(Mode::Check as u8, Relaxed);
    c.x[0] = 0;
    c.fpcr = 0;
    c.x[19] = 7;
    assert_eq!(run("cloth.bend", &mut c), 1, "check mode: the hook ran the routine");
    stats::flush_now();
    assert_eq!((stats::total(Pass::Bend, S::Checked), stats::total(Pass::Bend, S::Mismatch)), (1, 0));
}

/// A 4x4 matrix's bytes, columns `c`.
fn matrix(c: [[f32; 4]; 4]) -> Vec<u8> {
    c.iter().flat_map(|col| f32s(col)).collect()
}

#[test]
fn prepare_matrices_writes_the_kernels_output_and_hands_back_its_columns() {
    let _g = test_start(Mode::On);
    stub_routine(crate::layout::PM_FN);
    let m = matrix([[1.0, 0.5, 0.0, 0.0], [0.0, 2.0, 0.0, 0.0], [0.25, 0.0, 1.0, 0.0], [3.0, 4.0, 5.0, 1.0]]);
    let b = matrix([[0.5, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 2.0, 0.0], [1.0, 1.0, 1.0, 1.0]]);
    let e = matrix([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 1.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.5, 0.5, 0.5, 1.0]]);
    let ins = [e.clone(), e].concat();
    fake::map(OBJ, 0x1000);
    fake::map(STACK - 0x1000, 0x2000);
    fake::write(OBJ, &m);
    fake::write(OBJ + 0x100, &b);
    fake::write(OBJ + 0x200, &[0, 0, 0, 0]);
    fake::write(OBJ + 0x300, &ins);
    let mut c = Ctx::zeroed();
    (c.x[0], c.x[1], c.x[2], c.x[3], c.x[4], c.x[5], c.x[31]) =
        (OBJ, OBJ + 0x100, OBJ + 0x200, OBJ + 0x300, 2, OBJ + 0x400, STACK);
    // the kernel on host copies
    let idx = [0u8; 4];
    let mut out = vec![0u8; 128];
    let mut left = [0u8; 16 * ffi::MX_LEFT];
    let a = ffi::MatricesArgs {
        model: m.as_ptr(),
        bones: b.as_ptr(),
        index: idx.as_ptr(),
        in_: ins.as_ptr(),
        out: out.as_mut_ptr(),
        count_word: 2,
        fz: 0,
        fpsr_in: crate::FPSR_IN,
        left: left.as_mut_ptr(),
    };
    // SAFETY: host buffers of the interface's sizes.
    let _ = unsafe { ffi::cloth_matrices_81cdff40(&a) };
    assert_eq!(run("cloth.matrices", &mut c), 1);
    assert_eq!(fake::read(OBJ + 0x400, 128), out);
    for (k, reg) in [3, 4, 5, 6, 7, 16, 17].into_iter().enumerate() {
        let q = &left[16 * k..16 * k + 16];
        assert_eq!(c.vreg[reg][0].to_le_bytes(), q[..8], "v{reg}");
        assert_eq!(c.vreg[reg][1].to_le_bytes(), q[8..], "v{reg}");
    }
    assert_eq!(fake::marks(), vec![(OBJ + 0x400, 128)]);
    // (an output on the routine's stack: declined)
    c.x[5] = STACK - 0x100;
    assert_eq!(run("cloth.matrices", &mut c), 0);
}

#[test]
fn an_output_of_more_than_a_page_is_marked_before_it_too() {
    let _g = test_start(Mode::On);
    stub_routine(crate::layout::PM_FN);
    let (io, list, n) = (OBJ + 0x10_0000, OBJ + 0x20_0000, 2049u64);
    fake::map(OBJ, 0x1000);
    fake::map(STACK - 0x1000, 0x2000);
    fake::map(io, 0x10000);
    fake::map(list, 0x2000);
    fake::write(list, &[7; 0x2000]);
    // 65 matrices of Prepare Matrices: 4160 bytes
    let mut c = Ctx::zeroed();
    (c.x[0], c.x[1], c.x[2], c.x[3], c.x[4], c.x[5], c.x[31]) = (OBJ, OBJ + 0x100, OBJ + 0x200, io, 0x41, list, STACK);
    assert_eq!(run("cloth.matrices", &mut c), 1);
    assert_eq!(fake::marks(), vec![(list, 4160); 2]);
    let held = fake::held_at_marks();
    assert!(held[0] == [7; 4160] && held[1] != held[0], "once before the matrices, once after");
    // the cull's list with room for 2049 particles, whatever it takes of them
    fake::write_u64(OBJ + 0x400 + 0x20, io);
    fake::write_u64(OBJ + 0x500 + 0xe8, io + 0x9000);
    let mut c = Ctx::zeroed();
    (c.x[0], c.x[19], c.x[20], c.x[21], c.x[22], c.x[29], c.x[31]) =
        (list, OBJ + 0x400, OBJ + 0x500, 1, n, STACK, STACK);
    assert_eq!(run("cloth.cull", &mut c), 1);
    assert_eq!(fake::marks()[2], (list, 2 * n));
}

#[test]
fn the_loops_answered_whole_hand_back_what_the_rest_reads() {
    let _g = test_start(Mode::On);
    fake::map(crate::layout::TABLE_PTR & !0xfff, 0x1000);
    fake::write_u64(crate::layout::TABLE_PTR, OBJ + 0x800);
    fake::map(OBJ, 0x1000);
    fake::write(OBJ + 0x800 + 0x250, &f32s(&[1.0, 2.0, 3.0, 4.0]));
    fake::write_u64(OBJ + 0x18, OBJ + 0x400); // (the particle data)
    // the boxes with no particle: the start value and its negation, x9 the data
    let mut c = Ctx::zeroed();
    c.x[20] = OBJ;
    assert_eq!(run("cloth.boxes", &mut c), 1);
    let s = [1.0f32, 2.0, 3.0, 4.0].map(f32::to_bits);
    let q = |l: [u32; 4]| [crate::regs::lo64(l[0], l[1]), crate::regs::lo64(l[2], l[3])];
    let neg = s.map(|v| v ^ 0x8000_0000);
    assert_eq!([c.vreg[1], c.vreg[2], c.vreg[4]], [q(s); 3]);
    assert_eq!([c.vreg[0], c.vreg[3], c.vreg[5]], [q(neg); 3]);
    assert_eq!(c.x[9], OBJ + 0x400);
    // the cull with no particle: the frame word and none taken
    fake::map(STACK - 0x1000, 0x2000);
    fake::write_u64(STACK - 8, 0x1234);
    let mut c = Ctx::zeroed();
    (c.x[29], c.x[28]) = (STACK, 9);
    assert_eq!(run("cloth.cull", &mut c), 1);
    assert_eq!((c.x[26], c.x[28]), (0x1234, 0));
    c.x[22] = 0x1_0000;
    assert_eq!(run("cloth.cull", &mut c), 0, "over 0xffff particles: declined");
    // bone deform at the routine's own way out
    let mut c = Ctx::zeroed();
    (c.x[19], c.x[21]) = (OBJ + 0x100, OBJ + 0x100);
    assert_eq!(run("cloth.bones", &mut c), 0);
    assert_eq!(declines::find(Pass::Cull, "count over 0xffff", Class::Call), Some((1, 0)));
    assert_eq!(declines::find(Pass::Bones, "[x19+0x38] = 0: the routine's own way out", Class::Call), Some((1, 0)));
}

#[test]
fn a_collision_hook_stands_aside_off_the_loops_entry_and_with_no_batch() {
    let _g = test_start(Mode::On);
    let mut c = Ctx::zeroed();
    c.x[9] = 64;
    assert_eq!(run("cloth.capsule", &mut c), 0, "not at the batch loop's entry");
    c.x[9] = 0;
    assert_eq!(run("cloth.capsule", &mut c), 0, "no batch");
    assert_eq!(run("cloth.sphere", &mut c), 0, "no batch");
    stats::flush_now();
    assert_eq!(stats::total(Pass::CapRec, S::Calls), 1);
    assert_eq!(stats::total(Pass::CapRec, S::Declined), 0);
    c.x[12] = 65;
    assert_eq!(run("cloth.sphere", &mut c), 0);
    assert_eq!(declines::find(Pass::SphRec, "the batch loop's bound is not a whole batch", Class::Call), Some((1, 1)));
}

#[test]
fn skinning_stops_at_a_block_of_16_bit_weights() {
    let _g = test_start(Mode::On);
    fake::map(OBJ, 0x100);
    fake::write(OBJ, &[4]);
    let mut c = Ctx::zeroed();
    (c.x[1], c.x[9], c.x[10]) = (OBJ, 2, 0);
    assert_eq!(run("cloth.skin", &mut c), 0);
    assert_eq!(c.x[1], OBJ, "nothing done: no state handed back");
    // empty blocks (format bytes above 7) are skipped to the loop's end
    fake::write(OBJ, &[8, 9]);
    assert_eq!(run("cloth.skin", &mut c), 1);
    stats::flush_now();
    assert_eq!((stats::total(Pass::Skin, S::Declined), stats::total(Pass::Skin, S::All)), (1, 1));
}

#[test]
fn the_log_line_holds_whole_passes_under_the_loggers_limit() {
    let _g = test_start(Mode::Check);
    stats::count(Pass::Bend, S::Calls, 3);
    stats::flush_now();
    stats::log_line();
    let lines: Vec<String> =
        fake::log_lines().into_iter().map(|(_, l)| l).filter(|l| l.starts_with("cloth (")).collect();
    assert!(lines.len() >= 2, "{lines:?}");
    assert!(lines.iter().all(|l| l.len() < 1023 && l.starts_with("cloth (HOS_NATIVE_CLOTH=check) ")));
    let all = lines.join("\n");
    assert!(all.contains("bend f_81c7f880: calls 3 (native 0"), "{all}");
    assert!(all.contains("bones f_81ce6500: calls 0") && all.ends_with("MISMATCHES in all 0"), "{all}");
}

mod target_cpu {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/target_cpu.rs"));
}

/// `CARGO_CFG_TARGET_FEATURE` of a Rust built for x86-64-v2 (an Ivy Bridge's level, no AVX2, FMA or BMI2) and for
/// x86-64-v3.
const V2_FEATURES: &str = "cmpxchg16b,fxsr,popcnt,sse,sse2,sse3,sse4.1,sse4.2,ssse3";
const V3_FEATURES: &str = "avx,avx2,bmi1,bmi2,cmpxchg16b,f16c,fma,fxsr,lzcnt,movbe,popcnt,sse,sse2,sse3,sse4.1,sse4.2,\
                           ssse3,xsave";

/// No `-Ctarget-cpu` and no `LONGSHOT_CLOTH_CPU` (a plain `cargo build` or `cargo test`): the level of the target
/// Rust's own features, never above the Rust the kernels are linked into, and read from the target's configuration
/// alone, never from the PC compiling, which cargo cannot see (#3439: the fallback was x86-64-v3 on every PC, AVX2's
/// 0xc000001d on a CPU without it).
#[test]
fn with_no_level_named_the_kernels_take_the_rust_s_features() {
    assert_eq!(target_cpu::level("", None, V3_FEATURES), "x86-64-v3");
    assert_eq!(target_cpu::level("", None, V2_FEATURES), "x86-64-v2");
    assert_eq!(target_cpu::level("--remap-path-prefix=/src=longshot", None, V2_FEATURES), "x86-64-v2");
    assert_eq!(target_cpu::level("-C\x1fopt-level=3", None, V2_FEATURES), "x86-64-v2");
    assert_eq!(target_cpu::level("", None, "fxsr,sse,sse2"), "x86-64", "Rust's baseline");
    assert_eq!(target_cpu::level("", None, ""), "x86-64");
    assert_eq!(target_cpu::level("", None, "avx2,fma,bmi2,popcnt,sse4.2"), "x86-64", "not the whole of v2 or v3");
}

/// `LONGSHOT_CLOTH_CPU` names the kernels' level when the Rust names none: a release's x86-64-v3 and a build from
/// source's level for its PC, over the Rust's baseline features (#3439); a blank one names none.
#[test]
fn the_level_named_is_the_kernels_when_the_rust_names_none() {
    let base = "fxsr,sse,sse2";
    assert_eq!(target_cpu::level("", Some("x86-64-v3"), base), "x86-64-v3", "a release's");
    assert_eq!(target_cpu::level("--remap-path-prefix=/a=b", Some("x86-64-v2"), base), "x86-64-v2", "a v2 PC's");
    assert_eq!(target_cpu::level("", Some("x86-64-v2"), V3_FEATURES), "x86-64-v2", "named, over the features");
    assert_eq!(target_cpu::level("", Some(""), V2_FEATURES), "x86-64-v2", "an empty one names none");
    assert_eq!(target_cpu::level("", Some(" "), V2_FEATURES), "x86-64-v2", "a blank one names none");
    assert_eq!(target_cpu::LEVEL_VAR, "LONGSHOT_CLOTH_CPU", "the name the builder and the release script set");
}

/// The Rust's `-Ctarget-cpu`, in either of its forms, is the kernels' level whatever is named or its features say (a
/// checkout's build: the C's level, build-compile's `cc_env`); the last wins.
#[test]
fn the_kernels_level_is_the_rust_s_target_cpu() {
    let f = |w: &[&str]| w.join("\x1f");
    assert_eq!(target_cpu::level(&f(&["-Ctarget-cpu=native"]), Some("x86-64-v2"), V2_FEATURES), "native");
    assert_eq!(
        target_cpu::level(&f(&["--remap-path-prefix=/a=b", "-C", "target-cpu=x86-64-v2"]), None, ""),
        "x86-64-v2"
    );
    assert_eq!(
        target_cpu::level(&f(&["-Ctarget-cpu=x86-64-v3", "-C", "target-cpu=x86-64"]), Some("x86-64-v2"), V3_FEATURES),
        "x86-64"
    );
}

/// A `-Ctarget-cpu=` with no value names none, as the flag absent: the next choice's level, never "" (`-march=`), and
/// a value given before it stays.
#[test]
fn an_empty_target_cpu_names_no_level() {
    assert_eq!(target_cpu::level("-Ctarget-cpu=", None, V2_FEATURES), "x86-64-v2", "the = form");
    assert_eq!(
        target_cpu::level("-C\x1ftarget-cpu=", Some("x86-64-v3"), V2_FEATURES),
        "x86-64-v3",
        "the two-word form"
    );
    assert_eq!(
        target_cpu::level("-Ctarget-cpu=x86-64-v2\x1f-Ctarget-cpu=", None, V3_FEATURES),
        "x86-64-v2",
        "none after a value: the value stays"
    );
}
