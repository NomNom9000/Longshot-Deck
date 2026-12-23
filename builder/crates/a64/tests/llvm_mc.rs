//! The decoder against LLVM's disassembler, word for word: random words in every encoding group (and words with each
//! group's selector bits fixed), each decoded here and by `llvm-mc --disassemble -mcpu=cortex-a78c -M no-aliases`.
//! Both must agree on whether the word is an instruction, and on its text. The loads and stores with a register offset
//! are read without `-M no-aliases`, which writes an unshifted and a shifted X index (the LSL form) alike.
//!
//! Any llvm-mc from LLVM 18 on: CI installs Ubuntu 24.04's (LLVM 18), which names PRFM's SLC operations (`pldslckeep`)
//! only with `-mattr=+prfm-slc-target` (newer LLVM names them either way), and reads two more encodings as an older
//! architecture did (`older_llvm`).
//!
//! The registers too ([`names_llvm_mcs_registers`], which says what it does not see): `-show-inst` lists an
//! instruction's operands, those it writes first and a base that is written back twice, and [`Insn::reads`] and
//! [`Insn::writes`] must say the same; [`Insn::access`] and [`Insn::jumps_by`] must say what the text does.
//!
//! What is not compared: the system registers this decoder does not name (llvm-mc names thousands), and the SYS
//! aliases (DC, IC, AT, TLBI).
//!
//! Needs llvm-mc: the one `LLVM_MC` names, which must run (CI's rust job sets it), else the one on PATH; with neither,
//! the check fails, unless `LONGSHOT_NO_CLANG=1`, which passes over it. `LIFTER_WORDS=<n>` sets the words per group
//! (default 40000).

use a64::{After, Insn, decode};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::process::{Command, Stdio};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) as u32
    }
}

fn llvm_mc() -> Option<String> {
    if let Ok(p) = std::env::var("LLVM_MC") {
        return Some(p);
    }
    let found = Command::new("llvm-mc").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status();
    found.ok().filter(|s| s.success()).map(|_| "llvm-mc".to_string())
}

/// A load or store (or PRFM) with a register offset, by its encoding.
fn register_offset(word: u32) -> bool {
    word & 0x3b20_0c00 == 0x3820_0800
}

/// llvm-mc's answer to each word: what it wrote, and which words' encodings are invalid; `options` its further
/// arguments.
fn run(mc: &str, options: &[&str], words: &[u32]) -> (String, HashSet<usize>) {
    let mut input = String::with_capacity(words.len() * 20);
    for w in words {
        let b = w.to_le_bytes();
        input.push_str(&format!("0x{:02x} 0x{:02x} 0x{:02x} 0x{:02x}\n", b[0], b[1], b[2], b[3]));
    }
    let mut child = Command::new(mc)
        .args(["--disassemble", "-triple=aarch64", "-mcpu=cortex-a78c", "-mattr=+prfm-slc-target"])
        .args(options)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("llvm-mc starts");
    let mut stdin = child.stdin.take().unwrap();
    let feeder = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let out = child.wait_with_output().expect("llvm-mc runs");
    feeder.join().unwrap().unwrap();
    let mut invalid = HashSet::new();
    for line in String::from_utf8_lossy(&out.stderr).lines() {
        // <stdin>:LINE:COL: warning: invalid instruction encoding
        if line.contains("invalid instruction encoding") {
            let n: usize = line.split(':').nth(1).and_then(|s| s.parse().ok()).expect("a line number");
            invalid.insert(n - 1);
        }
    }
    (String::from_utf8_lossy(&out.stdout).into_owned(), invalid)
}

/// llvm-mc's text for each word, `None` where it says the encoding is invalid; `options` its further arguments.
fn disassemble(mc: &str, options: &[&str], words: &[u32]) -> Vec<Option<String>> {
    let (out, invalid) = run(mc, options, words);
    let mut texts = out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('.'))
        .map(normalize)
        .collect::<Vec<_>>()
        .into_iter();
    (0..words.len())
        .map(|i| if invalid.contains(&i) { None } else { Some(texts.next().expect("a line per word")) })
        .collect()
}

/// llvm-mc decodes some later architecture's encodings whatever `-mcpu` says; on the A78C they are unallocated (or,
/// for RPRFM, a PRFM of a reserved operation, which is how this decoder reads them).
fn later_architecture(insn: Option<&Insn>, theirs: &str) -> bool {
    let mnemonic = theirs.split(' ').next().unwrap_or("");
    match insn {
        None => {
            matches!(mnemonic, "sysp" | "mrrs" | "msrr")
                // (MRS and MSR with op0 0: SYSREG128 space; SME's SVCR fields)
                || (matches!(mnemonic, "mrs" | "msr") && (theirs.contains("S0_") || theirs.contains("SVCR")))
        }
        Some(Insn::LoadStore { kind: a64::LsKind::Prefetch, .. }) => mnemonic == "rprfm",
        _ => false,
    }
}

/// Where LLVM 18's llvm-mc reads a word as an older architecture did and newer LLVM agrees with this decoder: it rejects
/// LDAPR, LDAPRB and LDAPRH whose should-be-one Rs bits (20:16) are not all ones (newer LLVM decodes them, warning
/// "potentially undefined"), and it has no name for PRFM's IR operation (#24).
fn older_llvm(word: u32, ours: &str, theirs: Option<&str>) -> bool {
    let mnemonic = ours.split(' ').next().unwrap_or("");
    match theirs {
        None => matches!(mnemonic, "ldapr" | "ldaprb" | "ldaprh") && (word >> 16) & 0x1f != 0x1f,
        Some(t) => {
            matches!(mnemonic, "prfm" | "prfum") && ours.contains(" ir,") && t == ours.replacen(" ir,", " #24,", 1)
        }
    }
}

fn normalize(s: &str) -> String {
    let s = s.split("//").next().unwrap();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether the two texts differ only where the check does not compare.
fn tolerated(insn: &Insn, ours: &str, theirs: &str) -> bool {
    match insn {
        Insn::Sys { l: false, .. } => !theirs.starts_with("sys "),
        &Insn::Mrs { reg, .. } | &Insn::Msr { reg, .. } => {
            // our generic name (S3_3_C4_C2_0) where llvm-mc has a name: every other token the same
            let generic = a64::print::generic_sysreg(reg);
            let tokens = |t: &str| t.split([' ', ',']).filter(|p| !p.is_empty()).map(String::from).collect::<Vec<_>>();
            let (a, b) = (tokens(ours), tokens(theirs));
            ours.contains(&generic) && a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| x == y || *x == generic)
        }
        _ => false,
    }
}

/// The words to check: for each top-level group (bits 28:25), random words, and random words with its sub-groups'
/// selector bits fixed (so that small groups like PAuth or the exception generators are hit often).
fn words(per_group: usize) -> Vec<u32> {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut out = Vec::new();
    let groups: &[(u32, u32)] = &[
        // (mask, value)
        (0x1e00_0000, 0x1000_0000),           // data processing, immediate (100x)
        (0x1c00_0000, 0x1400_0000),           // branches, system (101x)
        (0x0a00_0000, 0x0800_0000),           // loads and stores (x1x0)
        (0x0e00_0000, 0x0a00_0000),           // data processing, register (x101)
        (0xffe0_0000, 0xd400_0000),           // exception generation
        (0xffc0_0000, 0xd500_0000),           // system (hints, barriers, PSTATE, SYS, MRS, MSR)
        (0xfe00_0000, 0xd600_0000),           // branches to a register (incl. PAuth)
        (0x3f00_0000, 0x0800_0000),           // exclusive, ordered, compare and swap
        (0x3f20_0c00, 0x3820_0000),           // atomics
        (0x3f20_0400, 0x3820_0400),           // LDRAA, LDRAB
        (0x3f20_0c00, 0x3820_0800),           // register offset
        (0x3b00_0000, 0x1800_0000),           // literal
        (0x7fe0_0000, 0x5ac0_0000),           // data processing, 1 source (incl. PAuth)
        (0x5fe0_0000, 0x1ac0_0000),           // data processing, 2 sources
        (0x1fe0_0000, 0x1a00_0000),           // carry, RMIF, SETF
        (0x1fe0_0000, 0x1a40_0000),           // conditional compare
        (0x1fe0_0000, 0x1a80_0000),           // conditional select
        (0x1f00_0000, 0x1b00_0000),           // 3 sources
        (0x1e00_0000, 0x0e00_0000),           // floating point and Advanced SIMD (x111)
        (0x5f20_0000, 0x1e20_0000),           // scalar FP (incl. conversions)
        (0x5f00_0000, 0x1f00_0000),           // FP 3 sources
        (0x5f20_0000, 0x1e00_0000),           // FP and fixed-point conversions
        (0x9f20_0400, 0x0e20_0400),           // vector three same
        (0x9f20_0c00, 0x0e20_0000),           // vector three different
        (0x9f3e_0c00, 0x0e20_0800),           // vector two-register miscellaneous
        (0x9f3e_0c00, 0x0e30_0800),           // across lanes
        (0x9f60_c400, 0x0e40_0400),           // three same FP16
        (0x9f7e_0c00, 0x0e78_0800),           // two-register miscellaneous FP16
        (0x9f20_8400, 0x0e00_8400),           // three same extra
        (0x9fe0_8400, 0x0e00_0400),           // copy
        (0xbf20_8000, 0x0e00_0000),           // table, permute, extract
        (0x9ff8_0400, 0x0f00_0400),           // modified immediate
        (0x9f80_0400, 0x0f00_0400),           // shift by immediate
        (0x9f00_0400, 0x0f00_0000),           // by element
        (0xdf00_0000, 0x5e00_0000),           // scalar Advanced SIMD, crypto
        (0xdf00_0400, 0x5f00_0000),           // scalar shift, by element
        (0xbf80_0000, 0x0c00_0000),           // structure loads and stores, multiple
        (0xbf80_0000, 0x0d00_0000),           // structure loads and stores, single
        (0xbf80_0000, 0x0c80_0000),           // structure loads and stores, multiple, post-index
        (0xbf80_0000, 0x0d80_0000),           // structure loads and stores, single, post-index
        (0x3b00_0000 | 1 << 26, 0x3d00_0000), // loads and stores of SIMD and FP registers, unsigned offset
        (0x3a00_0000 | 1 << 26, 0x2c00_0000), // pairs of SIMD and FP registers
        (0x0000_0000, 0x0000_0000),           // anything
    ];
    for &(mask, value) in groups {
        for _ in 0..per_group {
            out.push((rng.next() & !mask) | value);
        }
    }
    // Words with few bits set reach the fixed fields (SBO and SBZ) that random words almost never match.
    for _ in 0..per_group {
        let (base, mask) = groups[(rng.next() as usize) % groups.len()];
        let sparse = rng.next() & rng.next() & rng.next();
        let dense = rng.next() | rng.next() | rng.next();
        out.push(((sparse & !base) | mask) & !(base & !mask));
        out.push(((dense & !base) | mask) & !(base & !mask));
    }
    out
}

#[test]
fn matches_llvm_mc() {
    let Some(mc) = llvm_mc() else {
        // (a PC or CI job without llvm-mc fails here rather than pass unchecked: the rule lift's, llvm's and
        // site_hooks' tests follow for clang)
        assert_eq!(
            std::env::var("LONGSHOT_NO_CLANG").as_deref(),
            Ok("1"),
            "no llvm-mc to compare the decoder with (set LLVM_MC; LONGSHOT_NO_CLANG=1 passes over this check)"
        );
        eprintln!("llvm_mc: skipped, llvm-mc not found and LONGSHOT_NO_CLANG=1");
        return;
    };
    let per_group = std::env::var("LIFTER_WORDS").ok().and_then(|s| s.parse().ok()).unwrap_or(40_000);
    let (offsets, mut words): (Vec<u32>, Vec<u32>) = words(per_group).into_iter().partition(|&w| register_offset(w));
    // (llvm-mc over parts of the words at once, a process each: the same words, their texts in the same order)
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let read = |options: &[&str], words: &[u32]| -> Vec<Option<String>> {
        std::thread::scope(|scope| {
            let parts = words.chunks(words.len().div_ceil(threads));
            let handles: Vec<_> = parts.map(|part| scope.spawn(|| disassemble(&mc, options, part))).collect();
            handles.into_iter().flat_map(|h| h.join().expect("an llvm-mc part")).collect()
        })
    };
    let mut theirs = read(&["-M", "no-aliases"], &words);
    theirs.extend(read(&[], &offsets));
    words.extend(offsets);
    assert_eq!(theirs.len(), words.len());
    let mut failures: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
    let mut compared = 0usize;
    for (&w, theirs) in words.iter().zip(theirs) {
        let insn = decode(w);
        compared += 1;
        let ours = insn.as_ref().map(Insn::to_string);
        let ok = match (&insn, &ours, &theirs) {
            (None, None, None) => true,
            (Some(i), Some(o), Some(t)) => {
                o == t || tolerated(i, o, t) || later_architecture(Some(i), t) || older_llvm(w, o, Some(t))
            }
            (Some(_), Some(o), None) => older_llvm(w, o, None),
            (None, None, Some(t)) => later_architecture(None, t),
            _ => false,
        };
        if !ok {
            let key = theirs.as_deref().or(ours.as_deref()).unwrap_or("").split(' ').next().unwrap_or("").to_string();
            let entry = failures.entry(key).or_default();
            entry.0 += 1;
            if entry.1.len() < 4 {
                entry.1.push(format!(
                    "{w:#010x}: ours {:?}, llvm-mc {:?}",
                    ours.as_deref().unwrap_or("(invalid)"),
                    theirs.as_deref().unwrap_or("(invalid)")
                ));
            }
        }
    }
    eprintln!("llvm_mc: {compared} words compared");
    if !failures.is_empty() {
        let total: usize = failures.values().map(|f| f.0).sum();
        let mut report = format!("{total} words differ from llvm-mc, by mnemonic:\n");
        for (m, (n, examples)) in &failures {
            report.push_str(&format!("  {m}: {n}\n"));
            for e in examples {
                report.push_str(&format!("    {e}\n"));
            }
        }
        panic!("{report}");
    }
}

/// A word's general registers as llvm-mc lists them (31: SP; none for XZR and WZR), with its text.
struct Listed {
    text: String,
    regs: Vec<Option<u8>>,
}

/// llvm-mc's operands of each word, `None` where it says the encoding is invalid. `known`: the general registers a name
/// (or, in an older LLVM, a number) stands for.
fn operands(mc: &str, words: &[u32], known: &HashMap<String, Vec<Option<u8>>>) -> Vec<Option<Listed>> {
    let (out, invalid) = run(mc, &["-M", "no-aliases", "-show-inst"], words);
    let mut listed: Vec<Listed> = Vec::new();
    for line in out.lines() {
        if line.contains("<MCInst #") {
            listed.push(Listed { text: normalize(line), regs: Vec::new() });
        }
        for reg in line.split("Reg:").skip(1).map(|r| r.trim_end_matches('>')) {
            let regs = &mut listed.last_mut().expect("an operand of an instruction").regs;
            regs.extend(known.get(reg).into_iter().flatten());
        }
    }
    let mut listed = listed.into_iter();
    let each = (0..words.len()).map(|i| (!invalid.contains(&i)).then(|| listed.next().expect("a word's operands")));
    each.collect()
}

/// The names llvm-mc gives the general registers: read from words that name one register, or CASP's pair, alone.
fn register_names(mc: &str) -> HashMap<String, Vec<Option<u8>>> {
    let mut words = Vec::new();
    for n in 0..32u32 {
        let own = (n < 31).then_some(n as u8);
        // (orr xN, xN, xN and its W form)
        words.extend([0xaa00_0000, 0x2a00_0000].map(|w| (w | n << 16 | n << 5 | n, vec![own])));
        if n % 2 == 0 {
            // (casp xN, xN+1, xN, xN+1, [sp] and its W form)
            let pair = vec![own, (n < 30).then_some(n as u8 + 1)];
            words.extend([0x4820_7fe0, 0x0820_7fe0].map(|w| (w | n << 16 | n, pair.clone())));
        }
    }
    // (add sp, sp, #0 and its W form)
    words.extend([0x9100_03ff, 0x1100_03ff].map(|w| (w, vec![Some(31)])));
    let (out, _) = run(mc, &["-M", "no-aliases", "-show-inst"], &words.iter().map(|w| w.0).collect::<Vec<_>>());
    let firsts = out.split("<MCInst #").skip(1).map(|i| {
        let reg = i.split("Reg:").nth(1).expect("a register");
        reg.split('>').next().unwrap().to_string()
    });
    let names: HashMap<_, _> = firsts.zip(words).map(|(name, (_, regs))| (name, regs)).collect();
    assert_eq!(names.len(), 2 * 32 + 2 * 16 + 2, "a name for each: {names:?}");
    names
}

/// The two lowest register fields (Rd or Rt, Rn): apart, the same, 31, 30, and as the other fields are in
/// [`SMALL_GROUPS`].
const LOW: [(u32, u32); 9] = [(1, 2), (2, 2), (31, 2), (2, 31), (31, 31), (30, 0), (0, 30), (3, 1), (4, 6)];

/// Groups with few encodings each, or whose base is written back: a word and the bits that take both values.
const SMALL_GROUPS: [(u32, &[u32]); 9] = [
    (0xd600_0000, &[10, 11, 21, 22, 23, 24]), // BR, BLR, RET and those that check an address
    (0xdac1_0000, &[10, 11, 12, 13, 14, 15]), // PACIA ... XPACD
    (0x0820_7c00, &[15, 22, 23, 30, 31]),     // CASP, CAS
    (0x0800_0000, &[15, 21, 22, 23, 30, 31]), // the exclusives, LDAR, STLR
    (0x3820_0000, &[12, 13, 14, 15, 22, 23, 30, 31]), // the atomics, LDAPR
    (0x3800_0400, &[11, 12, 20, 22, 23, 26, 30, 31]), // a load or store that writes its base back
    (0x2800_0000, &[15, 21, 22, 23, 24, 26, 30, 31]), // the pairs
    (0xf820_0400, &[11, 12, 22, 23]),         // LDRAA, LDRAB
    (0x0c00_0000, &[12, 13, 14, 15, 21, 22, 23, 24, 30]), // LD1 ... ST4
];

/// Words with every value of bits 10 to 31 (all but the two lowest register fields), or every `step`th; and all of
/// [`SMALL_GROUPS`], with their other two register fields (bits 16 and 10) apart, 31, and as the lowest two.
fn register_words(step: usize) -> Vec<u32> {
    let low = LOW.map(|(rd, rn)| rn << 5 | rd);
    // (each pair where every word is asked for, else each in turn: nine of them, so that no bit of the rest says which)
    let of = |i: usize| if step == 1 { &low[..] } else { &low[i % low.len()..][..1] };
    let mut words: Vec<u32> = (0..1u32 << 22)
        .step_by(step)
        .enumerate()
        .flat_map(|(i, high)| of(i).iter().map(move |low| high << 10 | low))
        .collect();
    for (word, bits) in SMALL_GROUPS {
        for values in 0..1u32 << bits.len() {
            let word = bits.iter().enumerate().fold(word, |w, (i, bit)| w | (values >> i & 1) << bit);
            for (rm, ra) in [(0, 0), (8, 10), (31, 31), (1, 1), (2, 2), (31, 2), (2, 31)] {
                words.extend(low.map(|low| word | rm << 16 | ra << 10 | low));
            }
        }
    }
    words
}

/// What the decoder says of an instruction's registers, against what llvm-mc lists and writes for it: the registers it
/// reads and writes, each as often; the base of its access, how far from it, and what it is left with; and the
/// register a jump goes by.
///
/// Not seen here: SP as a register read, how many bytes an access has, and the registers an instruction names without
/// a field ([`unnamed`]). The unit tests have those.
#[test]
fn names_llvm_mcs_registers() {
    let Some(mc) = llvm_mc() else {
        // (as above)
        assert_eq!(std::env::var("LONGSHOT_NO_CLANG").as_deref(), Ok("1"), "no llvm-mc (set LLVM_MC)");
        eprintln!("llvm_mc: skipped, llvm-mc not found and LONGSHOT_NO_CLANG=1");
        return;
    };
    let known = register_names(&mc);
    let all = std::env::var("LIFTER_WORDS").ok().and_then(|s| s.parse::<usize>().ok()).is_some_and(|n| n > 40_000);
    let words = register_words(if all { 1 } else { 13 });
    let words: Vec<u32> = words.into_iter().filter(|&w| decode(w).is_some()).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let parts: Vec<&[u32]> = words.chunks(50_000).collect();
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let (mut compared, mut failures) = (0usize, BTreeMap::<String, (usize, String)>::new());
    std::thread::scope(|scope| {
        let work = || {
            let (mut compared, mut failures) = (0usize, Vec::new());
            while let Some(part) = parts.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                for (&w, listed) in part.iter().zip(operands(&mc, part, &known)) {
                    let (Some(insn), Some(listed)) = (decode(w), listed) else { continue };
                    compared += 1;
                    if let Err(e) = same_registers(&insn, &listed).and_then(|()| same_access(&insn, &listed.text)) {
                        let name = listed.text.split(' ').next().unwrap_or("").to_string();
                        failures.push((name, format!("{w:#010x} {}: {e}, llvm-mc {:?}", listed.text, listed.regs)));
                    }
                }
            }
            (compared, failures)
        };
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        for worker in workers {
            let (n, failed) = worker.join().expect("a part");
            compared += n;
            for (name, text) in failed {
                failures.entry(name).or_insert((0, text)).0 += 1;
            }
        }
    });
    eprintln!("llvm_mc: the registers of {compared} words compared");
    assert!(compared > words.len() / 2, "only {compared} of {} words compared", words.len());
    assert!(failures.is_empty(), "registers that differ from llvm-mc's, by instruction: {failures:#?}");
}

/// The registers an instruction may use without a field, which llvm-mc's operands leave out: a call's X30, and what a
/// hint or RETAA signs or checks.
fn unnamed(insn: &Insn) -> &'static [u8] {
    use a64::{BranchAuth, BranchRegOp};
    match insn {
        Insn::B { link: true, .. } | Insn::BranchReg { op: BranchRegOp::Blr, .. } => &[30],
        Insn::BranchReg { op: BranchRegOp::Ret, auth, .. } if *auth != BranchAuth::None => &[30],
        Insn::Hint { .. } => &[16, 17, 30],
        _ => &[],
    }
}

/// A general register's number (`None`: XZR, WZR), if that is what `name` is.
fn general(name: &str) -> Option<Option<u8>> {
    let name = name.trim_matches(|c| "[]!, ".contains(c));
    match name {
        "xzr" | "wzr" => Some(None),
        "sp" | "wsp" => Some(Some(31)),
        _ => name.strip_prefix(['x', 'w'])?.parse().ok().map(Some),
    }
}

/// The text before the address, and from it on: `[x1, #8]!`.
fn at_address(text: &str) -> Option<(&str, &str)> {
    // (a lane's number is in brackets too)
    text.find("[x").or_else(|| text.find("[sp")).map(|at| text.split_at(at))
}

/// The general registers a load's text names before the address.
fn targets(before: &str) -> Vec<Option<u8>> {
    before.split(' ').skip(1).filter_map(general).collect()
}

fn same_registers(insn: &Insn, listed: &Listed) -> Result<(), String> {
    let count = |regs: &[Option<u8>], x: u8| regs.iter().filter(|r| **r == Some(x)).count();
    // How often it writes a register: once, but a load may name one twice, or its base as a target.
    let load = insn.access().filter(|a| !a.store).and_then(|a| Some((a, at_address(&listed.text)?.0)));
    let written = |x: u8| match load {
        Some((a, before)) => count(&targets(before), x) + usize::from(a.after != After::Same && a.base.0 == x),
        None => usize::from(insn.writes(x)),
    };
    for x in (0..31).filter(|x| !unnamed(insn).contains(x)) {
        let (reads, writes, has) = (insn.reads(x), insn.writes(x), count(&listed.regs, x));
        if has != reads + written(x) || writes != (written(x) > 0) {
            return Err(format!("x{x} read {reads} times, written: {writes}"));
        }
    }
    // (llvm-mc lists what is written first: some cut has exactly the reads after it, and SP before it where that is
    // written)
    let cut = |at: usize| {
        let (first, rest) = listed.regs.split_at(at);
        (0..31).filter(|x| !unnamed(insn).contains(x)).all(|x| count(rest, x) == insn.reads(x))
            && (count(first, 31) > 0) == insn.writes(31)
    };
    let found = (0..=listed.regs.len()).any(cut);
    found.then_some(()).ok_or_else(|| "what is written does not come first".to_string())
}

fn same_access(insn: &Insn, text: &str) -> Result<(), String> {
    let name = text.split(' ').next().unwrap_or("");
    let by = match name {
        "br" | "blr" | "ret" | "braa" | "brab" | "blraa" | "blrab" | "braaz" | "brabz" | "blraaz" | "blrabz" => {
            text.split(' ').nth(1).and_then(general).map(|r| r.unwrap_or(31))
        }
        "retaa" | "retab" => Some(30),
        _ => None,
    };
    if insn.jumps_by().map(|r| r.0) != by {
        return Err(format!("jumps by {:?}", insn.jumps_by()));
    }
    let access = insn.access();
    let Some((before, address)) = at_address(text) else {
        // (a literal has no brackets either)
        let none = access.is_none() || text.starts_with("dc zva, ");
        return none.then_some(()).ok_or_else(|| format!("no address, but {access:?}"));
    };
    let (inside, behind) = address.split_once(']').ok_or("no ] in the text")?;
    let mut inside = inside.split(", ");
    let base = inside.next().and_then(general).flatten();
    let (index, amount) = (inside.next().unwrap_or("#0"), |n: &str| n.strip_prefix('#')?.parse::<i64>().ok());
    let prefetch = matches!(name, "prfm" | "prfum" | "rprfm");
    // (an index that is never negative, one that may be, or none: XZR)
    let by_register = amount(index).is_none();
    let up = by_register && !index.ends_with("zr") && inside.next().is_some_and(|e| e.starts_with("uxtw"));
    let Some(a) = access else {
        // (nothing goes back to the base of either)
        let left_out = prefetch || by_register && !up && !index.ends_with("zr");
        return (left_out && behind.is_empty()).then_some(()).ok_or_else(|| "no access".to_string());
    };
    if prefetch || by_register && !up && !index.ends_with("zr") {
        return Err(format!("an access: {a:?}"));
    }
    let to = targets(before);
    let goes_to_base = !a.store && base != Some(31) && to.contains(&base);
    let after = match (behind.trim_start_matches([',', ' ']), amount(index)) {
        ("", _) => After::Same,
        (_, _) if goes_to_base => After::Unknown,
        ("!", Some(n)) => After::By(n),
        (n, _) => amount(n).map_or(After::Unknown, After::By),
    };
    let offset = amount(index).unwrap_or(0);
    let kept = a.store || to.is_empty() || to.iter().any(Option::is_some);
    let atomic = ["ldadd", "ldclr", "ldeor", "ldset", "ldsmax", "ldsmin", "ldumax", "ldumin"];
    let store = !name.starts_with("ld") || atomic.iter().any(|a| name.starts_with(a));
    let theirs = (base, offset, after, kept, up, store);
    let same = (Some(a.base.0), a.offset, a.after, a.kept, a.up, a.store) == theirs;
    same.then_some(()).ok_or_else(|| format!("{a:?}, not {theirs:?}"))
}
