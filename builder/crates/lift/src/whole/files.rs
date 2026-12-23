//! The lift's other files in gen/: the function table, the boot constants, the import stubs and the runtime. Each is
//! made from the image and the discovery alone (docs/dev/reference/builder.md, "The gen/ folder").

use super::host::{Host, nvn_proc_name};
use cfg::plan::Plan;
use image::Image;
use std::collections::BTreeSet;
use std::fmt::Write as _;

/// The runtime's files, as gen/rt/ holds them (builder/rt/): `a64_config.h` is the lift ABI's fixed choices, which
/// the runtime is built with and every lift's IR is written with (llvm's `abi`). In the order the lift writes them:
/// `a64.h` last, whose module ABI the compile checks, so a lift stopped among them leaves no header over the last
/// lift's other runtime files.
pub const RUNTIME: &[(&str, &str)] = &[
    ("a64_config.h", include_str!("../../../../rt/a64_config.h")),
    ("a64_rt.c", include_str!("../../../../rt/a64_rt.c")),
    ("a64_fp.c", include_str!("../../../../rt/a64_fp.c")),
    ("a64_module.c", include_str!("../../../../rt/a64_module.c")),
    ("a64.h", include_str!("../../../../rt/a64.h")),
];

const PH_K1: u64 = 0x9E37_79B9_7F4A_7C15;
const PH_C: u64 = 0x517C_C1B7_2722_0A95;

#[inline]
fn ph_slot(addr: u32, pilot: u8, num_slots: u32) -> usize {
    let h = u64::from(addr).wrapping_mul(PH_K1);
    let hx = h ^ u64::from(pilot).wrapping_mul(PH_C);
    (((hx as u32 as u64).wrapping_mul(u64::from(num_slots))) >> 32) as usize
}

/// Build a read-only PtrHash (SEA 2025) lookup table for `fns` (32-bit guest addresses).
/// Returns `(bucket_shift, num_slots, pilots, slot_addrs)` or `None` if empty / fallback needed.
fn build_ptrhash(fns: &[u32]) -> Option<(u32, u32, Vec<u8>, Vec<u32>)> {
    let n = fns.len();
    if n == 0 {
        return None;
    }
    let mut log_b = 4u32;
    while ((1usize << log_b) * 3) < n && log_b < 24 {
        log_b += 1;
    }
    let num_buckets = 1usize << log_b;
    let bucket_shift = 64 - log_b;

    // Try compact load factor (0.95) first, relax slightly if a dense bucket ever clashes.
    for &extra_pct in &[6usize, 15, 35] {
        let num_slots = (n + (n * extra_pct) / 100 + 16) as u32;
        let mut buckets: Vec<(usize, Vec<u32>)> = (0..num_buckets).map(|i| (i, Vec::new())).collect();
        for &a in fns {
            let h = u64::from(a).wrapping_mul(PH_K1);
            let b = (h >> bucket_shift) as usize;
            buckets[b].1.push(a);
        }
        buckets.sort_unstable_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));

        let mut pilots = vec![0u8; num_buckets];
        let mut slots = vec![0u32; num_slots as usize];
        let mut tmp = Vec::with_capacity(32);
        let mut ok = true;

        for (bid, keys) in &buckets {
            if keys.is_empty() {
                break;
            }
            let mut found = false;
            for p in 0u16..256 {
                tmp.clear();
                let mut clash = false;
                for &k in keys {
                    let s = ph_slot(k, p as u8, num_slots);
                    if slots[s] != 0 || tmp.contains(&s) {
                        clash = true;
                        break;
                    }
                    tmp.push(s);
                }
                if !clash {
                    pilots[*bid] = p as u8;
                    for (&k, &s) in keys.iter().zip(tmp.iter()) {
                        slots[s] = k;
                    }
                    found = true;
                    break;
                }
            }
            if !found {
                ok = false;
                break;
            }
        }
        if ok {
            return Some((bucket_shift, num_slots, pilots, slots));
        }
    }
    None
}

/// `table.c`: every function's entry and code, ascending (a64_rt.c's `a64_lookup` searches it), a build-time
/// PtrHash table for O(1) indirect call resolution, and each hooked address's `f_<address>`, a call of its host
/// function with the context itself.
pub fn table_c(plan: &Plan) -> String {
    let fns: BTreeSet<u64> = plan.functions.keys().chain(plan.hooks.keys()).copied().collect();
    let fns32: Vec<u32> = fns.iter().filter_map(|&a| u32::try_from(a).ok().filter(|&x| x != 0)).collect();
    let mut s = String::with_capacity(fns.len() * 96);
    s.push_str("/* Written by longshot-builder: the function table, PtrHash index, and hooked addresses. */\n#include \"a64.h\"\n");
    for a in &fns {
        let _ = writeln!(s, "void f_{a:08x}(A64CtxBiased *A64_NOESC);");
    }
    let _ = writeln!(s, "const uint32_t a64_fn_count = {};", fns.len());
    s.push_str("const uint32_t a64_fn_addr[] = {\n");
    for a in &fns {
        let _ = writeln!(s, "0x{a:08x},");
    }
    s.push_str("};\nconst A64Fn a64_fn_ptr[] = {\n");
    for a in &fns {
        let _ = writeln!(s, "f_{a:08x},");
    }
    s.push_str("};\n");

    // Emit read-only PtrHash tables for O(1) a64_lookup
    if fns32.len() == fns.len()
        && let Some((bucket_shift, num_slots, pilots, slots)) = build_ptrhash(&fns32)
    {
        let _ = writeln!(s, "const uint32_t a64_ph_bucket_shift = {bucket_shift};");
        let _ = writeln!(s, "const uint32_t a64_ph_num_slots = {num_slots};");
        s.push_str("const uint8_t a64_ph_pilots[] = {\n");
        for chunk in pilots.chunks(32) {
            for &p in chunk {
                let _ = write!(s, "{p},");
            }
            s.push('\n');
        }
        s.push_str("};\nconst uint32_t a64_ph_addr[] = {\n");
        for &a in &slots {
            let _ = writeln!(s, "0x{a:08x},");
        }
        s.push_str("};\nconst A64Fn a64_ph_ptr[] = {\n");
        for &a in &slots {
            if a != 0 {
                let _ = writeln!(s, "f_{a:08x},");
            } else {
                s.push_str("0,\n");
            }
        }
        s.push_str("};\n");
    } else {
        s.push_str(
            "const uint32_t a64_ph_bucket_shift = 0;\n\
             const uint32_t a64_ph_num_slots = 0;\n\
             const uint8_t a64_ph_pilots[] = { 0 };\n\
             const uint32_t a64_ph_addr[] = { 0 };\n\
             const A64Fn a64_ph_ptr[] = { 0 };\n",
        );
    }

    let names: BTreeSet<&String> = plan.hooks.values().collect();
    for n in names {
        let _ = writeln!(s, "void {n}(Ctx *A64_NOESC);");
    }
    for (a, n) in &plan.hooks {
        let _ = writeln!(s, "void f_{a:08x}(A64CtxBiased *A64_NOESC c) {{ {n}(a64_ctx_unbias(c)); }}");
    }
    s
}

/// `imports.c`: a stub for each hooked symbol the host does not define (it logs its first call and returns 0), and
/// each NVN function routed to the host's driver (host/nvn_native.c `nvn2_dispatch`). Also the counts of each.
pub fn imports_c(image: &Image, host: &Host) -> (String, usize, usize) {
    let mut s = String::from(
        "/* Written by longshot-builder: the imports the host does not define, and the NVN functions it routes. */\n\
         #include \"a64.h\"\n\
         void a64_unimplemented(Ctx *A64_NOESC c, const char *sym, int *seen);\n\
         void nvn2_dispatch(Ctx *c, const char *name, void **cache);\n",
    );
    let (mut stubs, mut nvn) = (BTreeSet::new(), BTreeSet::new());
    for h in image.hooks() {
        if host.implemented.contains(&h.name) {
            continue;
        }
        match nvn_proc_name(&h.sym) {
            Some(proc) => {
                if nvn.insert(h.name.clone()) {
                    let _ = writeln!(
                        s,
                        "void {}(Ctx *A64_NOESC c) {{ static void *k[2]; nvn2_dispatch(c, \"{proc}\", k); }}",
                        h.name
                    );
                }
            }
            None => {
                if stubs.insert(h.name.clone()) {
                    let _ = writeln!(
                        s,
                        "void {}(Ctx *A64_NOESC c) {{ static int seen; a64_unimplemented(c, \"{}\", &seen); }}",
                        h.name, h.sym
                    );
                }
            }
        }
    }
    (s, stubs.len(), nvn.len())
}

/// The SDK thread entry's start and exit hooks (the C library's per-thread TLS setup and teardown): the entry starts
/// `mrs x1, tpidrro_el0; add x1, x1, #0x1f8; str x0, [x1]` and loads each hook through a GOT slot. `[0, 0]` when no
/// such entry is found.
pub fn thread_hooks(image: &Image) -> [u64; 2] {
    let word = |pc: u64| image.word(pc).unwrap_or(0);
    for text in image.code() {
        let mut pc = text.start;
        while pc + 12 <= text.end {
            if word(pc) == 0xD53B_D061 && word(pc + 4) == 0x9107_E021 && word(pc + 8) == 0xF900_0020 {
                let (mut hooks, mut page) = (Vec::new(), [None::<u64>; 32]);
                for q in (pc + 12..pc + 12 + 4 * 40).step_by(4) {
                    let w = word(q);
                    if w & 0x9F00_0000 == 0x9000_0000 {
                        let imm = (((w >> 3) & 0x1F_FFFC) | ((w >> 29) & 3)) as i64;
                        let imm = if imm & (1 << 20) != 0 { imm - (1 << 21) } else { imm };
                        page[(w & 31) as usize] = Some((q & !0xFFF).wrapping_add((imm << 12) as u64));
                    } else if w & 0xFFC0_0000 == 0xF940_0000
                        && let Some(base) = page[((w >> 5) & 31) as usize].take()
                    {
                        let got = base + u64::from((w >> 10) & 0xFFF) * 8;
                        hooks.push(image.u64(got).unwrap_or(0));
                    }
                    if hooks.len() == 2 {
                        return [hooks[0], hooks[1]];
                    }
                }
            }
            pc += 4;
        }
    }
    [0, 0]
}

/// What `main.npdm` says of the main thread: its stack, priority and core, and the program id (its ACI0).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Npdm {
    /// The main thread's stack size.
    pub stack: u64,
    /// Its priority.
    pub priority: u8,
    /// Its core.
    pub core: u8,
    /// The program id (0 without an ACI0).
    pub program_id: u64,
}

impl Npdm {
    /// The fields of a `main.npdm`, or why it is not one.
    pub fn parse(b: &[u8]) -> Result<Npdm, String> {
        let u32_at = |o: usize| b.get(o..o + 4).map(|s| u32::from_le_bytes(s.try_into().expect("4 bytes")));
        if b.get(..4) != Some(b"META") || b.len() < 0x80 {
            return Err("no META header".into());
        }
        let (aoff, asz) = (u32_at(0x70).unwrap_or(0) as usize, u32_at(0x74).unwrap_or(0) as usize);
        let aci = b.get(aoff..aoff + asz).unwrap_or(&[]);
        let program_id = match (aci.get(..4), aci.get(0x10..0x18)) {
            (Some(b"ACI0"), Some(id)) => u64::from_le_bytes(id.try_into().expect("8 bytes")),
            _ => 0,
        };
        Ok(Npdm { stack: u64::from(u32_at(0x1C).unwrap_or(0)), priority: b[0xE], core: b[0xF], program_id })
    }
}

/// `image.c`: the boot constants the runtime reads (host/hos_main.c, through the game module's table: rt/a64.h's
/// `A64Image`): the image's span, each module's segments as `svcQueryMemory` reports them, each module's DT_INIT in
/// load order (rtld left out: the image is relocated already), the entry points, the main thread's stack, priority
/// and core, the main module's build id and extent, and the thread hooks.
pub fn image_c(image: &Image, npdm: &Npdm) -> String {
    let ex = |name: &str| image.exports().get(name).copied().unwrap_or(0);
    let mods: Vec<(&image::Module, u64)> = image
        .modules()
        .iter()
        .zip(image.inits())
        .filter(|(m, init)| **init != 0 && m.name != "rtld")
        .map(|(m, &init)| (m, init))
        .collect();
    let main = image.module("main");
    let mut s = String::from("/* Written by longshot-builder: the image's boot constants. */\n#include \"a64.h\"\n");
    let inits: Vec<String> = mods.iter().map(|(_, i)| format!("{i:#x}ULL")).collect();
    let names: Vec<String> = mods.iter().map(|(m, _)| format!("\"{}\"", m.name)).collect();
    let regions = image.memory_regions();
    let region_addr: Vec<String> = regions.iter().map(|r| format!("{:#x}ULL", r.addr)).collect();
    let region_size: Vec<String> = regions.iter().map(|r| format!("{:#x}ULL", r.size)).collect();
    let region_perm: Vec<String> = regions.iter().map(|r| r.perm.to_string()).collect();
    // (an empty array is no C: a module-less image has one 0 never read, its count 0)
    let or_zero = |v: Vec<String>, zero: &str| if v.is_empty() { zero.to_string() } else { v.join(", ") };
    let _ = writeln!(s, "static const uint64_t module_init[] = {{{}}};", or_zero(inits, "0"));
    let _ = writeln!(s, "static const char *const module_name[] = {{{}}};", or_zero(names, "0"));
    let _ = writeln!(s, "static const uint64_t region_addr[] = {{{}}};", or_zero(region_addr, "0"));
    let _ = writeln!(s, "static const uint64_t region_size[] = {{{}}};", or_zero(region_size, "0"));
    let _ = writeln!(s, "static const unsigned char region_perm[] = {{{}}};", or_zero(region_perm, "0"));
    let (main_base, main_size, code_end) = match main {
        Some(m) => {
            let ro = m.segments.iter().find(|s| s.name == ".rodata").map(|s| s.addr).unwrap_or(m.base + m.size);
            (m.base, m.size, ro)
        }
        None => (0, 0, 0),
    };
    let [start, exit] = thread_hooks(image);
    let field = |s: &mut String, name: &str, v: String| {
        let _ = writeln!(s, "    .{name} = {v},");
    };
    s.push_str("const A64Image a64_image = {\n");
    field(&mut s, "image_base", format!("{:#x}ULL", image.base()));
    field(&mut s, "image_end", format!("{:#x}ULL", image.end()));
    field(&mut s, "main_stack_size", format!("{:#x}ULL", npdm.stack));
    field(&mut s, "main_priority", npdm.priority.to_string());
    field(&mut s, "main_core", npdm.core.to_string());
    field(&mut s, "module_count", mods.len().to_string());
    field(&mut s, "module_init", "module_init".into());
    field(&mut s, "module_name", "module_name".into());
    field(&mut s, "entry_nninitStartup", format!("{:#x}ULL", ex("nninitStartup")));
    field(&mut s, "entry_nnMain", format!("{:#x}ULL", ex("nnMain")));
    for sym in [
        "_init_libc0",
        "_init_libc1",
        "_init_libc2",
        "nnosInitialize",
        "nninitInitializeSdkModule",
        "nvnBootstrapLoaderInternal",
    ] {
        field(&mut s, &format!("entry_{}", sym.trim_start_matches('_')), format!("{:#x}ULL", ex(sym)));
    }
    field(&mut s, "program_id", format!("{:#x}ULL", npdm.program_id));
    field(&mut s, "main_build_id", format!("\"{}\"", main.map(|m| m.build_id.as_str()).unwrap_or("")));
    field(&mut s, "main_base", format!("{main_base:#x}ULL"));
    field(&mut s, "main_size", format!("{main_size:#x}ULL"));
    field(&mut s, "main_code_end", format!("{code_end:#x}ULL"));
    field(&mut s, "thread_start_hook", format!("{start:#x}ULL"));
    field(&mut s, "thread_exit_hook", format!("{exit:#x}ULL"));
    field(&mut s, "region_count", regions.len().to_string());
    field(&mut s, "region_addr", "region_addr".into());
    field(&mut s, "region_size", "region_size".into());
    field(&mut s, "region_perm", "region_perm".into());
    s.push_str("};\n");
    s
}

/// `functions.txt`: a line per function, `<entry> <instructions> <unit>` (hex, decimal, the unit's file or `held`).
pub fn functions_txt(plan: &Plan, unit_of: &dyn Fn(u64) -> Option<String>) -> String {
    let mut s = String::with_capacity(plan.functions.len() * 32);
    for (e, f) in &plan.functions {
        let unit = unit_of(*e).map(|u| format!("{u}.ll")).unwrap_or_else(|| "held".into());
        let _ = writeln!(s, "{e:08x} {} {unit}", f.len());
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Module, Segment};

    fn seg(name: &str, addr: u64) -> Segment {
        Segment { name: name.into(), addr, size: 0x10 }
    }

    /// A module whose three segments sit in order inside `[base, base + size)`.
    fn module(name: &str, base: u64, size: u64, text: u64, ro: u64, data: u64) -> Module {
        Module {
            name: name.into(),
            base,
            size,
            build_id: String::new(),
            segments: vec![seg(".text", text), seg(".rodata", ro), seg(".data", data)],
        }
    }

    #[test]
    fn image_c_writes_each_modules_regions() {
        // loader, main, a mod's module after them, back to back, as the image builder places a mod's subsdk
        const BASE: u64 = 0x8000_0000;
        let modules = vec![
            module("rtld", BASE, 0x3000, BASE, BASE + 0x1000, BASE + 0x2000),
            module("main", BASE + 0x3000, 0x2_0000, BASE + 0x3000, BASE + 0x1_3000, BASE + 0x1_b000),
            module("mod0.subsdk7", BASE + 0x2_3000, 0x3000, BASE + 0x2_3000, BASE + 0x2_4000, BASE + 0x2_5000),
        ];
        let img = Image::new(BASE, vec![0; 0x2_6000], modules).unwrap();
        let c = image_c(&img, &Npdm::default());
        assert!(
            c.contains(
                "static const uint64_t region_addr[] = {0x80000000ULL, 0x80001000ULL, 0x80002000ULL, \
                 0x80003000ULL, 0x80013000ULL, 0x8001b000ULL, 0x80023000ULL, 0x80024000ULL, 0x80025000ULL};"
            ),
            "{c}"
        );
        assert!(
            c.contains(
                "static const uint64_t region_size[] = {0x1000ULL, 0x1000ULL, 0x1000ULL, 0x10000ULL, \
                 0x8000ULL, 0x8000ULL, 0x1000ULL, 0x1000ULL, 0x1000ULL};"
            ),
            "{c}"
        );
        assert!(c.contains("static const unsigned char region_perm[] = {5, 1, 3, 5, 1, 3, 5, 1, 3};"), "{c}");
        assert!(c.contains(".region_count = 9,"), "{c}");
        assert!(c.contains(".region_addr = region_addr,"), "{c}");
        assert!(c.contains(".region_size = region_size,"), "{c}");
        assert!(c.contains(".region_perm = region_perm,"), "{c}");
    }
}
