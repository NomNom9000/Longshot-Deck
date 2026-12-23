//! The whole lift: from the game's image to every file of `gen/` the compile builds, with nothing of the old lifter.
//!
//! [`run`] discovers the functions (`cfg`), places the hook sites (`sites`), lifts every function (this crate, the
//! passes, the LLVM IR writer) into units cut by compile cost ([`units`]), writes the function table, the boot
//! constants, the import stubs and the runtime ([`files`]) and the build's named locations (`locations.c`:
//! [`sites::locations_c`]), and keeps a key of everything that made them, so an unchanged lift is skipped and a changed
//! one rewrites only the units it changed. The gen/ folder's contract is in docs/dev/reference/builder.md ("The gen/
//! folder").
//!
//! The game's edits (the hook sites, the supported build's patches, the entry hooks: the `edits` crate) are written into
//! each function as it is built ([`edits::Edits`]), and each function's key holds its edits' key. An instruction the
//! semantics do not cover is a trap at its address ([`crate::Lifted::unsupported`]): the guest stops there if it
//! reaches it, the lift goes on, and its log counts those forms. An edit that cannot be written stops the lift.

pub mod edits;
pub mod files;
pub mod host;
pub mod mod_sites;
pub mod store;
pub mod switches;
pub mod units;

use crate::{Program, Skip};
use build_base::key::Key;
use build_base::{Error, IoContext, Result, fsx};
use build_core::report::{Reporter, Stage};
use edits::Edits;
use host::Host;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use units::{Listed, Sizing, Unit};

pub use llvm::Slim;

/// The lift's key file in gen/: the key, then a line per count (written last: a lift that stopped has none).
pub const KEY_FILE: &str = "lift.key";
/// The units' list in gen/ ([`units::list_text`]).
pub const UNITS_FILE: &str = "units.txt";
/// The changed functions in gen/ ([`edits::Edits::list_text`]): `<entry> <edits' key> <what changes it>` a line.
pub const EDITS_FILE: &str = "edits.txt";

/// What the guest profile does in this lift.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Profiling {
    /// None: no counts, no hot units.
    #[default]
    Off,
    /// Every unit counts its blocks and branches (`profile_map.txt` says what each counter is).
    Generate,
    /// Branch weights and entry counts from this profile, its never-run functions `cold`, and the functions that ran
    /// most, together `share` of everything it counted (at most `max`), in hot units.
    Use {
        /// The profile's file.
        path: PathBuf,
        /// The hot functions' share of the counted runs (0.95).
        share: f64,
        /// At most this many hot functions (4000).
        max: usize,
    },
}

/// What a lift is asked to do.
#[derive(Clone, Debug)]
pub struct LiftOptions {
    /// The image's folder (`image.bin`, `image.json`).
    pub image: PathBuf,
    /// The folder the lift writes (gen/).
    pub gen_dir: PathBuf,
    /// The host's sources (`host/`): the HLE functions it defines and its entry hooks. None: neither.
    pub host: Option<PathBuf>,
    /// The site tables (`game`). None: no sites.
    pub tables: Option<PathBuf>,
    /// The mods' own sites the build took (their `sites.toml`s, in the list's order): placed after the game's own,
    /// and gen/'s `mod_sites.txt` written ([`mod_sites`]). Empty: none, and nothing of the lift changes.
    pub mod_sites: Vec<sites::modsites::ModTable>,
    /// The mods' switches (the read stage's `exefs_switch.txt`): each function whose code a switch writes is lifted
    /// for every state of its switches ([`switches`]). Empty: none.
    pub switches: switches::Switches,
    /// `main.npdm`, for the boot constants (`image.c`). None: no `image.c`.
    pub npdm: Option<PathBuf>,
    /// More entries (addresses a log said the game reached, say).
    pub entries: BTreeSet<u64>,
    /// BLRs called directly when they go to their usual target: BLR address to target.
    pub devirt: BTreeMap<u64, u64>,
    /// The guest profile.
    pub profiling: Profiling,
    /// What the IR asks of the build.
    pub codegen: llvm::Options,
    /// Every store keeps its own page mark (no marks shared).
    pub mark_each: bool,
    /// The guest state's reads and writes left as the semantics made them.
    pub no_simplify: bool,
    /// The float fast paths of FPAdd, FPSub, FPMul, FPDiv, FPMulAdd and FPSqrt without their check, and MXCSR following
    /// FPCR.FZ ([`sem::native`]). A build has it unless `LONGSHOT_FP_NATIVE` is an off word (build-driver's
    /// `fp_native_on`), as `dev lift` does unless `--no-fp-native`; [`LiftOptions::new`] starts without it, the exact
    /// model the lift's tests and `dev words` check. On, it is in every function's key and the lift's whole key; off
    /// adds nothing to either.
    pub fp_native: bool,
    /// Which functions are split into pieces for the compiler, and how ([`passes::split`]).
    pub split: passes::SplitOptions,
    /// Use the exact split settings even in hot code (`dev lift --split-over` or `--split-piece`).
    pub fixed_split: bool,
    /// How big units are.
    pub sizing: Sizing,
    /// Workers lifting units side by side.
    pub jobs: usize,
    /// A folder of lifts kept for other work folders (by key); None: none.
    pub store: Option<PathBuf>,
    /// Lift again even when the key says nothing changed.
    pub force: bool,
    /// The units' texts written to gen/ (`lifted_*.ll`, about 5.7 GB on the game): the lift's own command, a
    /// developer reading or diffing them, an instrumented lift (its profile map is made as they are written). Off, the
    /// lift lists each unit with its key and the compile has its text made as it needs it ([`Texts`]).
    pub keep_text: bool,
    /// The hot units made for LLVM's hot-cold splitting ([`llvm::Module::split_cold`]): None, off; Some(skip), on,
    /// except for the functions at these entries (and the edited ones), which get no new zero weights. None here; the
    /// build sets it from `LONGSHOT_HOT_SPLIT`, on unless `0` (build_driver::stages::lift_options), as `dev lift` does.
    pub hot_split: Option<BTreeSet<u64>>,
}

impl LiftOptions {
    /// The options of a lift of the image in `image` into `gen`, everything else at its default.
    pub fn new(image: impl Into<PathBuf>, gen_dir: impl Into<PathBuf>) -> LiftOptions {
        LiftOptions {
            image: image.into(),
            gen_dir: gen_dir.into(),
            host: None,
            tables: None,
            mod_sites: Vec::new(),
            switches: switches::Switches::default(),
            npdm: None,
            entries: BTreeSet::new(),
            devirt: BTreeMap::new(),
            profiling: Profiling::Off,
            codegen: llvm::Options::default(),
            mark_each: false,
            no_simplify: false,
            fp_native: false,
            split: passes::SplitOptions::default(),
            fixed_split: false,
            sizing: Sizing::default(),
            jobs: build_core::jobs::default_jobs(),
            store: None,
            force: false,
            keep_text: true,
            hot_split: None,
        }
    }

    /// Whether the units' texts are written to gen/: asked for, or an instrumented lift.
    pub fn keeps_text(&self) -> bool {
        self.keep_text || matches!(self.profiling, Profiling::Generate)
    }
}

/// How the lift's files came to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// Already there: the key had not changed.
    Unchanged,
    /// Taken from the store.
    Restored,
    /// Lifted now (some units may have been kept).
    Lifted,
}

/// What a lift did.
#[derive(Clone, Debug)]
pub struct LiftOutcome {
    /// Its key.
    pub key: String,
    /// How its files came to be.
    pub how: How,
    /// The functions discovered (every one is in the units).
    pub functions: usize,
    /// The functions an edit changes.
    pub edited: usize,
    /// The units, as `units.txt` lists them.
    pub units: Vec<Listed>,
    /// How many of them were lifted now (the others kept from the last lift, by their keys).
    pub units_lifted: usize,
    /// How many unit files were written (a unit lifted again to the same text is left as it was).
    pub units_written: usize,
    /// How long it took.
    pub seconds: f64,
}

/// The key of the lifter itself: a hash of the sources of the crates that shape the lifted code and of the runtime, of
/// the compiler that built them (`rustc -V`) and of the Cargo.lock entries of the registry crates they are built with
/// (build.rs).
const LIFTER: &str = env!("LIFTER_SOURCES");

/// The key of the edits' data compiled into the lifter (the patches, the sites' placement and code: build.rs). A change
/// of it is a lift to do, whose functions' own keys say which units it changes.
const EDITS: &str = env!("EDITS_SOURCES");

/// The files of the site tables a lift reads, into `k`: every owner's sites (each with its place in every build, and
/// the core's values and tables) and the game's list of named locations.
fn tables_key(k: &mut Key, tables: &Path) -> Result<()> {
    let t = sites::Tables::new(tables);
    let defs = t.definition_files().into_iter().map(|(_, p)| p);
    for path in defs.chain([t.game_list()]) {
        if path.is_file() {
            k.file(tables, &path)?;
        } else {
            k.text("absent", &path.strip_prefix(tables).unwrap_or(&path).to_string_lossy());
        }
    }
    Ok(())
}

/// The writer's options a unit is made with: [`LiftOptions::codegen`], its denormal mode dynamic with `fp_native` too.
fn codegen(o: &LiftOptions) -> llvm::Options {
    llvm::Options { dynamic_denormals: o.codegen.dynamic_denormals || o.fp_native, ..o.codegen }
}

/// The options that change every function's IR (the writer's as [`codegen`] makes them: `dynamic_denormals` set
/// beside `fp_native` keys as without it).
fn codegen_text(o: &LiftOptions) -> String {
    let text = format!("{:?} mark_each={} no_simplify={} split={:?}", codegen(o), o.mark_each, o.no_simplify, o.split);
    let text = if o.fixed_split { format!("{text} fixed_split") } else { text };
    // (the inline assembly's register constraint: a native arm64 builder's IR and a Rosetta x86-64 builder's, from the
    // same sources and options, never share a lift store's units)
    if llvm::ASM_ARCH == "x86_64" { text } else { format!("{text} asm={}", llvm::ASM_ARCH) }
}

/// The key of everything a lift's output is made of, read before anything is lifted.
fn whole_key(o: &LiftOptions, host: &Host, base: &str) -> Result<String> {
    let mut k = Key::new();
    k.text("base", base).text("host", &host.key_text());
    for name in ["image.bin", "image.json"] {
        k.file(&o.image, &o.image.join(name))?;
    }
    k.text("plan", &format!("{:?} {:?} {:?}", o.sizing, o.entries, o.devirt));
    if let Some(t) = &o.tables {
        tables_key(&mut k, t)?;
    }
    mod_sites::key(&mut k, &o.mod_sites);
    if !o.switches.is_empty() {
        k.text("switches", &o.switches.key_text());
    }
    match &o.npdm {
        Some(p) => k.part("npdm", &std::fs::read(p).at(p)?),
        None => k.text("npdm", "none"),
    };
    k.text("edits", EDITS);
    if o.fp_native {
        k.text("fp_native", "1");
    }
    // (the hot units made for hot-cold splitting: only when on, so that off the key is what it was. Each hot function's
    // own key holds it too, so that a change of it lifts the hot units alone: Session::new)
    if let Some(skip) = &o.hot_split {
        k.text("hot_split", &format!("{skip:x?}"));
    }
    match &o.profiling {
        Profiling::Off => k.text("profile", "off"),
        Profiling::Generate => k.text("profile", "generate"),
        Profiling::Use { path, share, max } => {
            k.part("profile", &std::fs::read(path).at(path)?).text("hot", &format!("{share} {max}"))
        }
    };
    Ok(k.hex())
}

/// The key every unit's starts from: the lifter, the options that change every function's IR and whether the units
/// are instrumented (not the image: each function's key holds what of it the function reads; nor a profile used:
/// each function's key holds its counts).
fn base_key(o: &LiftOptions) -> String {
    let mut k = Key::new();
    k.text("lifter", LIFTER).text("options", &codegen_text(o));
    // (an instrumented unit counts into `@lsp.counts`: a plain lift into this gen/ keeps neither it nor its object)
    k.text("instrumented", if matches!(o.profiling, Profiling::Generate) { "yes" } else { "no" });
    k.hex()
}

/// The line of the key file a lift with [`LiftOptions::hot_split`] on writes, its skip list after it.
const HOT_SPLIT_LINE: &str = "hot_split skip";

fn hot_split_words(skip: &BTreeSet<u64>) -> String {
    skip.iter().map(|e| format!(" {e:x}")).collect()
}

/// What the lift in `gen_dir` was made with of [`LiftOptions::hot_split`], by its key file: None, no lift there;
/// Some(None), off; Some(Some(skip)), on, these functions left out.
pub fn hot_split_of(gen_dir: &Path) -> Option<Option<BTreeSet<u64>>> {
    let text = std::fs::read_to_string(gen_dir.join(KEY_FILE)).ok()?;
    Some(
        text.lines()
            .find_map(|l| l.strip_prefix(HOT_SPLIT_LINE))
            .map(|rest| rest.split_whitespace().filter_map(|w| u64::from_str_radix(w, 16).ok()).collect()),
    )
}

/// The preprocessor's spaces within a directive (and a CRLF line's carriage return).
fn pp_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\x0b' | '\x0c' | '\r')
}

/// A C header as the preprocessor's first phases leave it (Clang's, which compiles it): a UTF-8 byte order mark at its
/// start dropped; each line end one LF, read left to right as Clang reads the one after a splice's backslash (a CR and an
/// LF together, either first, one line end; any other CR or LF one alone); line splices (a backslash, any spaces or tabs after it, then the line's end, LF or CRLF) joined in one
/// pass (a backslash a splice leaves before a line's end is not spliced again); each comment (`/* */`, over as many lines
/// as it spans, and `//`) a space; string and character literals as written.
fn c_code(text: &str) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut ends = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' || c == '\n' {
            chars.next_if(|&d| (d == '\r' || d == '\n') && d != c); // (a pair's second half: the same line end)
            ends.push('\n');
        } else {
            ends.push(c);
        }
    }
    let text = ends;
    let mut spliced = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(at) = rest.find('\\') {
        spliced.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let line_end = after.trim_start_matches([' ', '\t', '\x0b', '\x0c']);
        rest = match line_end.strip_prefix("\r\n").or_else(|| line_end.strip_prefix('\n')) {
            Some(next) => next,
            None => {
                spliced.push('\\');
                after
            }
        };
    }
    spliced.push_str(rest);
    let text = spliced;
    let (b, mut out, mut i) = (text.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        match b[i] {
            q @ (b'"' | b'\'') => {
                let from = i;
                i += 1;
                while i < b.len() && b[i] != q && b[i] != b'\n' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len());
                out.extend_from_slice(&b[from..i]);
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = text[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
                out.push(b' ');
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                out.push(b' ');
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

/// The game module's ABI a runtime header speaks (rt/a64.h), read as the preprocessor's first phases leave it
/// ([`c_code`]; its comments may name it): the name A64_MODULE_ABI used once in its code, by its one definition,
/// `#define A64_MODULE_ABI <n>` (`#` or its digraph `%:`, the spaces a directive allows around it, `define` and the name),
/// `<n>` a plain decimal number (no leading 0, which C reads as octal). None for anything else: no such definition, the
/// name used anywhere else in the header's code (a second definition, in any branch, an `#undef`, a condition on it), or a
/// value that is not a plain decimal number (an expression such as `3 - 1`, a suffix, parentheses), so that a check
/// refuses the header rather than misread it.
pub fn module_abi(a64_h: &str) -> Option<u32> {
    const NAME: &str = "A64_MODULE_ABI";
    let code = c_code(a64_h);
    let ident = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    let mut uses = code
        .match_indices(NAME)
        .map(|(at, _)| at)
        .filter(|&at| !ident(code[..at].chars().next_back()) && !ident(code[at + NAME.len()..].chars().next()));
    let at = uses.next()?;
    if uses.next().is_some() {
        return None;
    }
    let line = &code[code[..at].rfind('\n').map_or(0, |n| n + 1)..code[at..].find('\n').map_or(code.len(), |e| at + e)];
    let l = line.trim_start_matches(pp_space);
    let l = l.strip_prefix('#').or_else(|| l.strip_prefix("%:"))?.trim_start_matches(pp_space);
    let l = l.strip_prefix("define")?.strip_prefix(pp_space)?.trim_start_matches(pp_space);
    let v = l.strip_prefix(NAME)?.strip_prefix(pp_space)?.trim_matches(pp_space);
    (v.bytes().all(|c| c.is_ascii_digit()) && !v.starts_with('0')).then(|| v.parse().ok())?
}

/// The game module's ABI this builder's lift writes (its own rt/a64.h, [`files::RUNTIME`]).
pub fn module_abi_here() -> u32 {
    let h = files::RUNTIME.iter().find(|(n, _)| *n == "a64.h").map(|(_, t)| *t).unwrap_or_default();
    module_abi(h).expect("rt/a64.h defines A64_MODULE_ABI")
}

/// The gen/ files a lift writes besides the units.
const OTHER_FILES: &[&str] = &[
    "table.c",
    "imports.c",
    "locations.c",
    "functions.txt",
    UNITS_FILE,
    EDITS_FILE,
    "rt/a64.h",
    "rt/a64_config.h",
    "rt/a64_rt.c",
    "rt/a64_fp.c",
    "rt/a64_module.c",
];

/// Whether gen/ holds the lift of `key`, whole: its key file says so and every file it lists is there, the units at
/// their sizes (with `texts`; without, the units listed, their texts made when needed).
fn unchanged(gen_dir: &Path, key: &str, texts: bool) -> bool {
    let Ok(text) = std::fs::read_to_string(gen_dir.join(KEY_FILE)) else { return false };
    if text.lines().next() != Some(key) {
        return false;
    }
    let Ok(list) = std::fs::read_to_string(gen_dir.join(UNITS_FILE)) else { return false };
    OTHER_FILES.iter().all(|f| gen_dir.join(f).is_file())
        && units::parse_list(&list).values().all(|u| {
            !texts
                || (!u.is_pending()
                    && std::fs::metadata(gen_dir.join(format!("{}.ll", u.name))).is_ok_and(|m| m.len() == u.bytes))
        })
}

/// The outcome a key file and units list describe (a lift skipped or restored).
fn described(gen_dir: &Path, key: String, how: How, t0: Instant) -> LiftOutcome {
    let text = std::fs::read_to_string(gen_dir.join(KEY_FILE)).unwrap_or_default();
    let count = |what: &str| text.lines().find_map(|l| l.strip_prefix(what)?.parse().ok()).unwrap_or(0);
    let (functions, edited) = (count("functions "), count("edited "));
    let list = std::fs::read_to_string(gen_dir.join(UNITS_FILE)).unwrap_or_default();
    let units = units::parse_list(&list).into_values().collect();
    LiftOutcome {
        key,
        how,
        functions,
        edited,
        units,
        units_lifted: 0,
        units_written: 0,
        seconds: t0.elapsed().as_secs_f64(),
    }
}

/// The hex entries listed in a file, one a line (`#` comments and blank lines left out).
pub fn read_entries(path: &Path) -> Result<BTreeSet<u64>> {
    let text = std::fs::read_to_string(path).at(path)?;
    text.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(|l| {
            let w = l.split_whitespace().next().unwrap_or(l);
            u64::from_str_radix(w.trim_start_matches("0x"), 16)
                .map_err(|_| Error::format(path.display().to_string(), format!("not a hex address: {l:?}")))
        })
        .collect()
}

/// The pairs of hex addresses listed in a file, two a line (a BLR and its usual target).
pub fn read_pairs(path: &Path) -> Result<BTreeMap<u64, u64>> {
    let text = std::fs::read_to_string(path).at(path)?;
    let mut out = BTreeMap::new();
    for l in text.lines().map(|l| l.split('#').next().unwrap_or("").trim()).filter(|l| !l.is_empty()) {
        let hex = |w: &str| u64::from_str_radix(w.trim_start_matches("0x"), 16).ok();
        let mut it = l.split_whitespace();
        match (it.next().and_then(hex), it.next().and_then(hex)) {
            (Some(a), Some(b)) => out.insert(a, b),
            _ => return Err(Error::format(path.display().to_string(), format!("not two hex addresses: {l:?}"))),
        };
    }
    Ok(out)
}

/// The discovery of `image`, with the extra entries and devirtualised calls of `o`.
pub fn discover(o: &LiftOptions, image: &image::Image) -> Result<cfg::plan::Plan> {
    discover_with(o, image, &BTreeSet::new()).map(|(plan, _)| plan)
}

/// [`discover`] with the entries `more` too, and the unwind starts it searched jump tables by.
fn discover_with(o: &LiftOptions, image: &image::Image, more: &BTreeSet<u64>) -> Result<(cfg::plan::Plan, Vec<u64>)> {
    let mut inputs = cfg::entries::inputs(image).map_err(|e| Error::format("the image's modules", e.to_string()))?;
    inputs.entries.extend(o.entries.iter().chain(more).copied().filter(|&e| image.in_code(e)));
    let eh_starts = inputs.eh_starts.clone();
    let mut d = cfg::Discovery::new(image, inputs);
    d.run();
    let mut plan = d.plan(&o.image.join("image.bin"));
    plan.devirt = o.devirt.clone();
    Ok((plan, eh_starts))
}

/// The most times the discovery is done again for places the switched functions' versions call.
const SWITCH_ROUNDS: usize = 3;

/// The discovery of `image` with the mods' switches of `o` ([`switches`]): the plan, and the functions the switches
/// change with their versions. With no switch, [`discover`]'s plan.
fn discover_switched(
    o: &LiftOptions,
    image: &image::Image,
    r: &Reporter,
) -> Result<(cfg::plan::Plan, BTreeMap<u64, switches::Switched>)> {
    if o.switches.is_empty() {
        return Ok((discover(o, image)?, BTreeMap::new()));
    }
    let mut more = switches::entries(image, &o.switches)
        .map_err(|e| Error::format("the unpatched image's modules", e.to_string()))?;
    for round in 0.. {
        let (plan, eh_starts) = discover_with(o, image, &more)?;
        let planned = switches::plan(image, &plan, &eh_starts, &o.switches)
            .map_err(|e| Error::format("the mods' switches", e))?;
        if planned.missing.is_empty() {
            let versions: usize = planned.functions.values().map(|f| f.versions.len()).sum();
            r.log(format!(
                "lift: the mods' switches change {} functions: {versions} more versions of them lifted (one a state \
                 of their switches)",
                planned.functions.len(),
            ));
            return Ok((plan, planned.functions));
        }
        let new: BTreeSet<_> =
            planned.missing.iter().map(|&(_, _, t)| t).filter(|t| image.in_code(*t) && !more.contains(t)).collect();
        if round + 1 >= SWITCH_ROUNDS || new.is_empty() {
            return Err(planned.fix_switches(image, &o.switches));
        }
        more.extend(new);
    }
    unreachable!("the rounds end")
}

/// The lift stops, before anything is lifted, at a setjmp owner with more setjmp calls than a host setjmp slot holds
/// (each call of it would be refused as its unit is lifted, [`Skip::SetjmpReturns`]).
fn check_setjmp_owners(plan: &cfg::plan::Plan) -> Result<()> {
    match plan.setjmp_owners.iter().find(|(_, rets)| rets.len() > mir::SETJMP_RETS) {
        Some((&owner, rets)) => Err(Error::format("the lift", Skip::setjmp_returns_text(owner, rets.len()))),
        None => Ok(()),
    }
}

/// The edits of a lift: the sites placed (with `o.tables`), the host's entry hooks, the patches for the image's build.
pub fn edits(o: &LiftOptions, image: &image::Image, host: &Host, plan: &cfg::plan::Plan) -> Result<Edits> {
    let (table, placement) = match &o.tables {
        Some(t) => match sites::apply(&sites::Tables::new(t), image, plan) {
            Ok(Some((table, p))) => (table, Some(p)),
            Ok(None) => (Vec::new(), None),
            Err(e) => return Err(Error::format("the hook sites", e.to_string())),
        },
        None => (Vec::new(), None),
    };
    let mods = mod_sites::place(&o.mod_sites, image, plan, &table, placement);
    let mut edits = Edits::new(image, plan, mods.placement, host)?;
    edits.notes.extend(mods.log);
    edits.mod_list = mods.list;
    Ok(edits)
}

/// One unit's text, made.
struct Made {
    text: String,
    /// Each function's share of the IR, in bytes (its compile cost: [`units::compile_cost`]).
    sizes: Vec<u64>,
    functions: usize,
    counted: Vec<profile::Counted>,
    marks: passes::MarkStats,
    simplified: passes::SimplifyStats,
    /// The functions split, and the pieces they were split into.
    split: usize,
    pieces: usize,
    /// How many times each form lowering does not do is in its code ([`crate::Lifted::unsupported`])
    unsupported: BTreeMap<&'static str, usize>,
}

impl Made {
    /// The unit's line in `units.txt`.
    fn listed(&self, unit: &Unit) -> Listed {
        Listed {
            name: unit.name.clone(),
            cost: units::compile_cost(&self.sizes),
            bytes: self.text.len() as u64,
            key: unit.key.clone(),
            content: build_base::key::sha1_hex(self.text.as_bytes()),
            functions: self.functions,
        }
    }
}

/// Everything a unit's text is made from, worked out once: the image, its discovery and edits, the profile's counts,
/// and the units planned with their keys.
pub struct Session {
    o: LiftOptions,
    image: image::Image,
    plan: cfg::plan::Plan,
    edits: Edits,
    /// The functions the mods' switches change, by entry, with their versions.
    switched: BTreeMap<u64, switches::Switched>,
    /// Those functions' entries.
    switched_entries: BTreeSet<u64>,
    /// The game's main module's build (the profile's never-run functions are only said for it).
    build: String,
    profile: Option<profile::Profile>,
    hashes: BTreeMap<u64, u64>,
    planned: Vec<Unit>,
    /// The unit containing the lowest hot entry owns the helpers the units share ([`Session::shares_helpers`]).
    mark_owner: Option<u64>,
    mark_min_visits: u64,
    /// The hot functions made for speed, not size ([`speed_hot`]).
    speed_hot: BTreeSet<u64>,
    /// The whole lift's key.
    key: String,
    /// What [`sem::native`] did in the units made so far, and those units (cached ones are not; one
    /// made again, for a retry of its compile, counts once).
    fp_native: Mutex<(sem::NativeStats, BTreeSet<String>)>,
    /// The functions in which FPCR may change ([`fpcr_writers`]).
    fpcr_writers: BTreeSet<u64>,
    /// The thunks a call of which stays one ([`kept_thunks`]).
    kept_thunks: BTreeSet<u64>,
    /// The program's summaries ([`program_summaries`]) when the lift makes them (LONGSHOT_SLIM's `summaries`), and for each
    /// function the summaries of the functions it calls, as its key holds them.
    summaries: Option<(Arc<llvm::Summaries>, BTreeMap<u64, String>)>,
}

/// The functions in which FPCR may change: those with an MSR FPCR, those that call one, as a setter or a setter's
/// wrapper, and those that call one of these, each through any thunks and tail calls (a conditional branch's too). One
/// further out is trusted to find FPCR's control bits as they were, which AAPCS64 asks of any function but one whose
/// purpose is to change them.
pub(crate) fn fpcr_writers(plan: &cfg::plan::Plan, image: &image::Image) -> BTreeSet<u64> {
    let mut callers: BTreeMap<u64, Vec<(u64, u32)>> = BTreeMap::new();
    let mut work = VecDeque::new();
    for (&e, f) in &plan.functions {
        for pc in f.pcs() {
            let Some(w) = image.insn(pc) else { continue };
            if w & 0xffff_ffe0 == 0xd51b_4400 {
                work.push_back((e, 0));
            } else if w & 0x7c00_0000 == 0x1400_0000 {
                // (B or BL, its top bit: 26 bits of words)
                let to = pc.wrapping_add_signed(i64::from((w << 6) as i32 >> 4));
                callers.entry(plan.callee(to)).or_default().push((e, w >> 31));
            } else if let Some(to) = conditional_target(pc, w) {
                // (a conditional branch to another function's entry is a tail call of it; one inside `f` names no
                // function)
                callers.entry(plan.callee(to)).or_default().push((e, 0));
            }
        }
    }
    // (by how many calls each is away from the write: the fewest first)
    let mut writers: BTreeMap<u64, u32> = BTreeMap::new();
    while let Some((e, calls)) = work.pop_front() {
        if writers.get(&e).is_some_and(|&n| n <= calls) {
            continue;
        }
        writers.insert(e, calls);
        let more = callers.get(&e).into_iter().flatten().map(|&(c, call)| (c, calls + call));
        work.extend(more.filter(|&(_, n)| n <= 2));
    }
    writers.into_keys().collect()
}

/// Where the conditional branch `w` at `pc` goes when taken: B.cond, CBZ and CBNZ (19 bits of words), TBZ and TBNZ
/// (14).
fn conditional_target(pc: u64, w: u32) -> Option<u64> {
    let words = if w & 0xff00_0010 == 0x5400_0000 || w & 0x7e00_0000 == 0x3400_0000 {
        (w << 8) as i32 >> 13
    } else if w & 0x7e00_0000 == 0x3600_0000 {
        (w << 13) as i32 >> 18
    } else {
        return None;
    };
    Some(pc.wrapping_add_signed(i64::from(words) * 4))
}

/// Every module's unwind spans, by start: where the compiler's unwind tables have a function.
fn unwind_spans(image: &image::Image, modules: &[cfg::module::ModuleInfo]) -> Vec<Range<u64>> {
    let mut spans: Vec<Range<u64>> = modules.iter().flat_map(|m| cfg::module::fde_spans(image, m)).collect();
    spans.sort_by_key(|r| (r.start, r.end));
    spans
}

/// The thunks a call of which stays a call of them ([`Program::keeping`]): one the mods' switches change, and one that
/// [`cut_functions`] may cut or that goes to a label. That is worked out from the lifted functions, whose calls this
/// decides, so here from the plan alone, and wider: the thunk or its target strictly inside an unwind span or where a
/// mod's module jumps back to, or another function inside the thunk's own span.
fn kept_thunks(
    image: &image::Image,
    plan: &cfg::plan::Plan,
    edits: &::edits::Edits,
    switched: &BTreeMap<u64, switches::Switched>,
) -> BTreeSet<u64> {
    let modules = cfg::entries::modules(image).unwrap_or_default();
    let spans = unwind_spans(image, &modules);
    // (the latest end of the spans up to each: they may nest)
    let mut most = 0;
    let ends: Vec<u64> = spans
        .iter()
        .map(|r| {
            most = r.end.max(most);
            most
        })
        .collect();
    let before = |e: u64| spans.partition_point(|r| r.start < e);
    let inside = |e: u64| before(e).checked_sub(1).is_some_and(|i| e < ends[i]);
    let back = cfg::entries::mod_jump_targets(image, &modules);
    let shares = |t: u64| {
        let own = spans[before(t)..].iter().take_while(|r| r.start == t);
        own.map(|r| r.end).max().is_some_and(|end| plan.functions.range(t + 4..end.max(t + 4)).next().is_some())
    };
    let label = |e: u64| inside(e) || back.contains(&e);
    let program = Program::new(image, plan, edits);
    let thunks = plan.functions.keys().filter_map(|&t| Some((t, program.single_jump(t)?)));
    thunks.filter(|&(t, to)| switched.contains_key(&t) || label(t) || label(to) || shares(t)).map(|(t, _)| t).collect()
}

/// What the host's functions do that the calling convention does not say ([`llvm::summarize_all`]'s `host`): the one
/// that looks at a register its caller keeps for itself, GetSystemTick (host/hos_thread.c), which the game's frame
/// clock calls with its module in X19; and those that never return (host/nn_diag.c), after which a compiler puts
/// anything.
const HOST: [(&str, Option<mir::Loc>); 3] = [
    ("imp__ZN2nn2os13GetSystemTickEv", Some(mir::Loc::X(19))),
    ("imp__ZN2nn4diag6detail9AbortImplEv", None),
    ("imp__ZN2nn6detail21UnexpectedDefaultImplEv", None),
];

/// Consecutive functions can all be large. Give every worker a share of each address range.
/// The address, never the worker or the order of completion, determines the order of the result.
fn per_function<T: Send>(entries: &[u64], jobs: usize, f: impl Fn(u64) -> Option<T> + Sync) -> BTreeMap<u64, T> {
    let workers = jobs.max(1).min(entries.len());
    let one = |&e: &u64| f(e).map(|value| (e, value));
    std::thread::scope(|sc| {
        let parts: Vec<_> = (0..workers)
            .map(|start| sc.spawn(move || entries[start..].iter().step_by(workers).filter_map(one).collect::<Vec<_>>()))
            .collect();
        parts.into_iter().flat_map(|h| h.join().expect("a lift worker panicked")).collect()
    })
}

/// The summaries of the program's functions ([`llvm::summarize_all`]): each function lifted as a unit lifts it
/// ([`Session::prepare`], before it is split) and its shape kept, of one with a wrapper, or one the mods' switches
/// change, that of all the code a call of it may run. With them, for each function the text its key holds: its own
/// summary, and what each function its code calls reads and does not give back.
fn program_summaries(s: &Session, jobs: usize, r: &Reporter) -> (llvm::Summaries, BTreeMap<u64, String>) {
    let program = s.program();
    let entries: Vec<u64> = s.plan.functions.keys().copied().collect();
    // (where the compiler's unwind tables have a function start)
    let modules = cfg::entries::modules(&s.image).unwrap_or_default();
    let spans = unwind_spans(&s.image, &modules);
    let starts: BTreeSet<u64> = spans.iter().map(|span| span.start).collect();
    let prepared = |f: &mut mir::Function| {
        s.prepare(f);
        llvm::Shape::of(f, starts.contains(&f.entry))
    };
    let shape = |e: u64| -> Option<llvm::Shape> {
        let mut l = program.lift(e).ok()?;
        let mut sh = prepared(&mut l.body);
        if let Some(w) = &mut l.wrapper {
            sh = sh.or(prepared(w));
        }
        for v in s.switched.get(&e).into_iter().flat_map(|sw| &sw.versions) {
            sh = sh.or(prepared(&mut program.version(v).lift(e).ok()?.body));
        }
        Some(sh)
    };
    let mut shapes = per_function(&entries, jobs, shape);
    let cut = cut_functions(s, &modules, &spans, &starts, &shapes);
    if !cut.is_empty() {
        r.log(format!("lift: {} functions keep every register: a jump may go into the middle of one", cut.len()));
    }
    for &e in &cut {
        shapes.entry(e).and_modify(|sh| *sh = std::mem::take(sh).cut());
    }
    let named = |(&a, n): (&u64, &String)| HOST.iter().find(|h| h.0 == n).map(|h| (a, h.1.map(|l| l.bit())));
    let sums = llvm::summarize_all(&shapes, &s.plan.hooks.iter().filter_map(named).collect());
    let count = |f: fn(&llvm::Summary) -> bool| shapes.keys().filter(|e| f(&sums[e])).count();
    r.log(format!(
        "lift: summaries: {} of {} functions, {} of them reading less than every location, {} not giving back all of \
         X19 to X28 and V8 to V15",
        shapes.len() - cut.len(),
        entries.len(),
        count(|x| x.reads != llvm::sync_every()),
        count(|x| x.changes != 0 && !x.cut)
    ));
    let texts = shapes
        .iter()
        .map(|(&e, sh)| {
            let callees: BTreeSet<u64> = sh.callees().collect();
            let callees = callees.iter().map(|t| format!("{t:x}:{:x}:{:x}", sums[t].reads, sums[t].changes));
            let own = format!("{:x?}", sums[&e]);
            (e, callees.chain([own]).collect::<Vec<_>>().join(" "))
        })
        .collect();
    (sums, texts)
}

/// The functions a jump through a register may go into the middle of, or come from, with what they left in any register
/// ([`llvm::Shape::cut`]): the calling convention, which the summaries take such a jump to keep, says nothing there.
/// Those of an unwind span with an entry inside it, not a span's start, and a BR with no table (a label whose address
/// data holds, so that the span's own code jumps to it). And where a mod's module jumps back into a game function
/// ([`cfg::entries::mod_jump_targets`], but for an unwind span's start): the code it jumps to, the module's functions
/// that jump, and main's that do and no unwind table has, the patches' stubs that lead to the module.
fn cut_functions(
    s: &Session,
    modules: &[cfg::module::ModuleInfo],
    spans: &[Range<u64>],
    starts: &BTreeSet<u64>,
    shapes: &BTreeMap<u64, llvm::Shape>,
) -> BTreeSet<u64> {
    // (the innermost span around an address: they may nest. `ends`: the latest end up to each, where the search stops)
    let mut most = 0;
    let ends: Vec<u64> = spans
        .iter()
        .map(|r| {
            most = r.end.max(most);
            most
        })
        .collect();
    let span = |e: u64| {
        let before = spans.partition_point(|r| r.start <= e);
        (0..before).rev().take_while(|&i| e < ends[i]).find(|&i| spans[i].contains(&e))
    };
    let mut cut = BTreeSet::new();
    let mut parts: BTreeMap<usize, Vec<u64>> = BTreeMap::new();
    for &e in shapes.keys() {
        parts.entry(span(e).unwrap_or(usize::MAX)).or_default().push(e);
    }
    let loose = parts.remove(&usize::MAX).unwrap_or_default();
    let jumps = |e: &u64| shapes[e].jumps();
    let labels = |p: &&Vec<u64>| p.len() > 1 && p.iter().any(|e| !starts.contains(e));
    cut.extend(parts.values().filter(labels).filter(|p| p.iter().any(jumps)).flatten());
    let mut back = cfg::entries::mod_jump_targets(&s.image, modules);
    back.retain(|e| !starts.contains(e));
    if !back.is_empty() {
        let within = |e: u64, of: fn(&str) -> bool| modules.iter().any(|m| of(&m.name) && m.text.contains(&e));
        cut.extend(back);
        // (an import stub jumps through its slot, never to a part of a function cut in two)
        let jumps = |e: &u64| !s.plan.plt.contains_key(e) && jumps(e);
        cut.extend(shapes.keys().filter(|e| within(**e, cfg::entries::is_mod_module) && jumps(e)));
        cut.extend(loose.iter().filter(|e| within(**e, |n| n == "main") && jumps(e)));
    }
    cut.retain(|e| shapes.contains_key(e));
    cut
}

impl Session {
    /// Discovery, the edits, the profile and the units' plan, for the lift of `key` (`r` hears what was found).
    fn new(
        o: &LiftOptions,
        image: image::Image,
        host: &Host,
        base: String,
        key: String,
        r: &Reporter,
    ) -> Result<Session> {
        let t0 = Instant::now();
        let (plan, switched) = discover_switched(o, &image, r)?;
        check_setjmp_owners(&plan)?;
        r.log(format!(
            "lift: {} functions, {} instructions, {} jump tables ({:.1} s)",
            plan.functions.len(),
            plan.functions.values().map(cfg::plan::Function::len).sum::<usize>(),
            plan.jump_tables.len(),
            t0.elapsed().as_secs_f64()
        ));
        let edits = edits(o, &image, host, &plan)?;
        if let Some(p) = &edits.placement {
            r.log(format!("lift: {} hook sites placed", p.sites.len()));
        }
        for n in &edits.notes {
            r.log(format!("lift: {n}"));
        }
        r.log(format!("lift: {} functions changed by the edits", edits.functions.len()));
        let build = image.module("main").map(|m| m.build_id.clone()).unwrap_or_default();
        let mut hashes: BTreeMap<u64, u64> = plan
            .functions
            .iter()
            .map(|(&e, f)| (e, profile::code_hash(f.pcs().map(|pc| image.insn(pc).unwrap_or(0)))))
            .collect();
        let fpcr_writers = fpcr_writers(&plan, &image);
        let kept_thunks = kept_thunks(&image, &plan, &edits.functions, &switched);
        let (profile, hot, speed_hot, mark_min_visits) = match &o.profiling {
            Profiling::Use { path, share, max } => {
                let p = profile::Profile::load(path).map_err(|e| Error::format("the guest profile", e.to_string()))?;
                let kept = profile_hashes(&mut hashes, &p, &image, &plan, &switched, &o.switches);
                if kept > 0 {
                    r.log(format!(
                        "lift: {kept} functions the mods' switches change keep their guest-profile counts (by the \
                         game's own code)"
                    ));
                }
                let (hot, speed, total) = hot_functions(&p, &plan, &|e| hashes[&e], *share, *max);
                // Scale the frequency cut with the length of the matched profile.
                (Some(p), hot, speed, total.div_ceil(32_768).max(1))
            }
            _ => (None, BTreeSet::new(), BTreeSet::new(), u64::MAX),
        };
        let mut s = Session {
            o: o.clone(),
            image,
            plan,
            edits,
            switched_entries: switched.keys().copied().collect(),
            switched,
            build,
            profile,
            hashes,
            planned: Vec::new(),
            mark_owner: hot.first().copied(),
            mark_min_visits,
            speed_hot,
            key,
            fp_native: Mutex::new(Default::default()),
            fpcr_writers,
            kept_thunks,
            summaries: None,
        };
        if o.codegen.slim.summaries && o.codegen.callee_saved {
            let (sums, texts) = program_summaries(&s, o.jobs, r);
            s.summaries = Some((Arc::new(sums), texts));
        }
        let program = s.program();
        let key_of = |entry: u64| -> String {
            let r = s.runs(entry);
            let mut text = format!("{}\n{}\n{} {:?}", program.inputs(entry), s.edits.key(entry), r.cold, r.counts);
            // (a switched function's key holds its switches and each version's inputs)
            if let Some(sw) = s.switched.get(&entry) {
                text.push_str(&format!("\nswitches {:?}", sw.switches));
                for v in &sw.versions {
                    text.push('\n');
                    text.push_str(&program.version(v).inputs(entry));
                }
            }
            // (a hot function's unit is made for hot-cold splitting with the switch: its key says so, and whether the
            // skip list names it. The other units' texts, and so their keys, are the same either way, but where they
            // call the helpers of a hot one)
            // (LONGSHOT_FP_NATIVE changes every function with a float operation: in every key, so that no unit of a lift
            // without it is taken for one with it)
            if s.o.fp_native {
                text.push_str(&format!("\nfp_native fpcr {}", s.fpcr_writers.contains(&entry)));
            }
            if let Some(skip) = s.o.hot_split.as_ref().filter(|_| hot.contains(&entry)) {
                text.push_str(if skip.contains(&entry) { "\nhot_split left out" } else { "\nhot_split" });
                // A profile change can move ownership or the cutoff with unchanged per-unit counts.
                text.push_str(&format!("\nmark_min_visits {}", s.mark_min_visits));
                if s.mark_owner == Some(entry) {
                    text.push_str("\nmark owner");
                }
                // (and move the line between the busiest and the others)
                if s.speed_hot.contains(&entry) {
                    text.push_str("\nspeed_hot");
                }
            } else if s.shares_helpers() {
                // A different hot unit can own the same symbols without changing any caller.
                text.push_str("\nshared helpers");
            }
            // (with the summaries, a function's code depends on its callees' too)
            if let Some((_, texts)) = &s.summaries {
                text.push_str("\nsummaries ");
                text.push_str(texts.get(&entry).map_or("none", String::as_str));
            }
            build_base::key::sha1_hex(text.as_bytes())
        };
        let list: Vec<(u64, u64)> = s.plan.functions.iter().map(|(&e, f)| (e, f.len() as u64)).collect();
        let cold: BTreeSet<u64> = list.iter().map(|&(e, _)| e).filter(|&e| s.runs(e).cold).collect();
        // (each function's key on the lift's workers: what its lift reads, written out and hashed, for all 294,518
        // functions of the game, was most of an unchanged-unit lift's time on one thread)
        let entries: Vec<u64> = list.iter().map(|&(e, _)| e).collect();
        let keys = per_function(&entries, o.jobs, |e| Some(key_of(e)));
        s.planned = units::plan(&list, &hot, &cold, o.sizing, &base, &|e| keys[&e].clone());
        Ok(s)
    }

    /// The lift's key.
    pub fn key(&self) -> &str {
        &self.key
    }

    fn program(&self) -> Program<'_> {
        Program::new(&self.image, &self.plan, &self.edits.functions)
            .keeping(&self.kept_thunks)
            .switching(&self.switched_entries)
    }

    /// What the profile says of the function at `entry`.
    fn runs(&self, entry: u64) -> llvm::Runs<'_> {
        let hash = self.hashes[&entry];
        match &self.profile {
            Some(p) => {
                // (the profile is of a game whose callers went past the stubs: no record of one says nothing when they
                // call it)
                let called = self.plan.live_slots && self.plan.plt.contains_key(&entry);
                let cold = !called && p.never_ran(&self.build, entry, hash);
                llvm::Runs { hash, counts: p.function(entry, hash), cold }
            }
            None => llvm::Runs { hash, ..llvm::Runs::default() },
        }
    }

    /// Whether the units share one copy of the writer's helpers ([`llvm::Module::share_helpers`]). Only the hot split
    /// guarantees a definition, in the owner's unit.
    fn shares_helpers(&self) -> bool {
        self.o.hot_split.is_some() && self.mark_owner.is_some() && self.o.codegen.compact()
    }

    fn instrument(&self) -> bool {
        matches!(self.o.profiling, Profiling::Generate)
    }

    /// What [`sem::native`] did in the units made so far, as the log says it (None: it is off).
    fn fp_native_note(&self) -> Option<String> {
        if !self.o.fp_native {
            return None;
        }
        let sums = self.fp_native.lock().unwrap_or_else(|p| p.into_inner());
        Some(format!(
            "lift: LONGSHOT_FP_NATIVE, in the {} units made now (not those kept from before): {} float fast paths left without \
             their check, {} compares' operands unflushed, {} FPCR writes followed by {}",
            sums.1.len(),
            sums.0.plain,
            sums.0.compares,
            sums.0.fpcr_writes,
            sem::NATIVE_FPCR_HOOK
        ))
    }

    /// The passes before the writer, and what they did.
    fn prepare(&self, f: &mut mir::Function) -> (sem::NativeStats, passes::MarkStats, passes::SimplifyStats) {
        let (mut native, mut marks, mut simplified) = Default::default();
        if self.o.fp_native {
            native = sem::native(f, self.fpcr_writers.contains(&f.entry));
        }
        if self.o.codegen.slim.loop_polls {
            passes::polls_on_cycles(f);
        }
        if !self.o.mark_each {
            marks = passes::share_marks(f);
        }
        if !self.o.no_simplify {
            simplified = passes::simplify(f);
        }
        (native, marks, simplified)
    }

    /// One unit's text.
    fn make(&self, unit: &Unit) -> Result<Made> {
        let program = self.program();
        let codegen = codegen(&self.o);
        let mut m = if self.instrument() {
            llvm::Module::instrumented(codegen, &unit.name)
        } else {
            llvm::Module::new(codegen)
        };
        // (its file's name inside: an object's file symbol is the same whether clang read the file or the text)
        m.set_source_filename(&format!("{}.ll", unit.name));
        if let Some((sums, _)) = &self.summaries {
            m.set_summaries(sums.clone());
        }
        let hot = unit.name.starts_with("lifted_hot_");
        let keep_hot = hot && self.summaries.is_some() && !self.o.fixed_split && self.o.split == Default::default();
        if let Some(skip) = self.o.hot_split.as_ref().filter(|_| hot) {
            // (left out: the skip list's functions and those the edits change: hook sites, patches, entry hooks)
            let left =
                unit.functions.iter().copied().filter(|e| skip.contains(e) || self.edits.functions.contains_key(e));
            m.split_cold(left.collect());
            m.set_speed_hot(unit.functions.iter().copied().filter(|e| self.speed_hot.contains(e)).collect());
        }
        if self.shares_helpers() {
            let owner = self.mark_owner.is_some_and(|entry| unit.functions.contains(&entry));
            m.share_helpers(owner, self.mark_min_visits, self.o.codegen.slim.cold_sites);
        }
        let mut sizes = Vec::new();
        let (mut marks, mut simplified) = (passes::MarkStats::default(), passes::SimplifyStats::default());
        let (mut split, mut pieces) = (0usize, 0usize);
        let mut unsupported: BTreeMap<&'static str, usize> = BTreeMap::new();
        let lift = |p: &Program<'_>, entry: u64| -> Result<crate::Lifted> {
            p.lift(entry).map_err(|e| match e {
                Skip::NoFunction => unreachable!("a discovered function"),
                Skip::Edit { pc, what } => {
                    Error::format(format!("f_{entry:08x}"), format!("an edit at {pc:#x}: {what}"))
                }
                Skip::SetjmpReturns { owner, count } => {
                    Error::format(format!("f_{entry:08x}"), Skip::setjmp_returns_text(owner, count))
                }
            })
        };
        let mut native = sem::NativeStats::default();
        for &entry in &unit.functions {
            let mut lifted = lift(&program, entry)?;
            // (a function the mods' switches change: its test of them first, and its other versions beside it)
            let mut versions = Vec::new();
            if let Some(sw) = self.switched.get(&entry) {
                crate::switch::dispatch(&mut lifted.body, &sw.switches, &sw.states());
                for v in &sw.versions {
                    let mut l = lift(&program.version(v), entry)?;
                    lifted.unsupported.append(&mut l.unsupported);
                    // (a version counts nothing in an instrumented build: the profile is of the code every switch on)
                    l.body.wrapper = true;
                    versions.push(l.body);
                }
            }
            for &form in &lifted.unsupported {
                *unsupported.entry(form).or_default() += 1;
            }
            for f in lifted.functions_mut().chain(&mut versions) {
                let did = self.prepare(f);
                native += did.0;
                marks += did.1;
                simplified += did.2;
                f.verify().map_err(|e| Error::format(format!("the IR of {}", f.name()), e.to_string()))?;
            }
            let before = m.size();
            let runs = self.runs(entry);
            for f in std::iter::once(lifted.body).chain(versions) {
                let mut body = passes::split_for_unit(f, self.o.split, keep_hot);
                if body.len() > 1 {
                    split += 1;
                    pieces += body.len() - 1;
                    for p in &body {
                        p.verify().map_err(|e| Error::format(format!("the IR of {}", p.name()), e.to_string()))?;
                    }
                    mir::verify_pieces(&body)
                        .map_err(|e| Error::format(format!("the pieces of {}", e.function), e.to_string()))?;
                }
                // (a split function: its pieces first, then the trampoline of its name)
                body.rotate_left(1);
                // (a version takes the function's counts and placement: they are by block address, and a version is the
                // same code but for the words its switches write. With the switches off by default, a version is what
                // runs: without the counts it lost its branch weights, its entry count and its hot or cold placement)
                for f in &body {
                    m.add(f, runs);
                }
            }
            if let Some(w) = &lifted.wrapper {
                // (the wrapper of a body: f_<entry>, in the body's unit; a profile counts the body)
                m.add(w, llvm::Runs { hash: runs.hash, ..llvm::Runs::default() });
            }
            sizes.push((m.size() - before) as u64);
        }
        if self.o.fp_native {
            let mut sums = self.fp_native.lock().unwrap_or_else(|p| p.into_inner());
            if sums.1.insert(unit.name.clone()) {
                sums.0 += native;
            }
        }
        let counted = m.counted().to_vec();
        let functions = m.len();
        let text = m.finish();
        Ok(Made { text, sizes, functions, counted, marks, simplified, split, pieces, unsupported })
    }

    /// The text of the unit whose file is `name` (`lifted_*.ll`), made now, and its line in `units.txt`.
    pub fn unit_text(&self, name: &str) -> Result<(String, Listed)> {
        let stem = name.strip_suffix(".ll").unwrap_or(name);
        let unit = self
            .planned
            .iter()
            .find(|u| u.name == stem)
            .ok_or_else(|| Error::format("the lift", format!("{name} is not a unit of this lift: lift again")))?;
        let made = self.make(unit)?;
        let listed = made.listed(unit);
        Ok((made.text, listed))
    }
}

/// The units' texts a lift did not write ([`LiftOptions::keep_text`] off), made when the compile asks for one: from the
/// lift's [`Session`] when it ran, else from a session worked out again at the first ask (an unchanged lift's units
/// whose objects the store no longer holds). What was made is noted in `units.txt` by [`Texts::finish`], so the next
/// build knows each unit's content key without its text.
pub struct Texts {
    o: LiftOptions,
    session: OnceLock<std::result::Result<Arc<Session>, String>>,
    made: Mutex<BTreeMap<String, Listed>>,
}

impl Texts {
    /// The texts of the lift `o` asks for (`session`: the one it ran, if it did).
    pub fn new(o: LiftOptions, session: Option<Arc<Session>>) -> Texts {
        let once = OnceLock::new();
        if let Some(s) = session {
            let _ = once.set(Ok(s));
        }
        Texts { o, session: once, made: Mutex::new(BTreeMap::new()) }
    }

    fn session(&self) -> Result<Arc<Session>> {
        let s = self.session.get_or_init(|| {
            let quiet = Reporter::to(build_core::report::Format::Text, Box::new(std::io::sink()));
            let again = || -> Result<Session> {
                let image =
                    image::Image::load(&self.o.image).map_err(|e| Error::format("the game's image", e.to_string()))?;
                let host = match &self.o.host {
                    Some(h) => Host::read(h)?,
                    None => Host::default(),
                };
                let base = base_key(&self.o);
                let key = whole_key(&self.o, &host, &base)?;
                Session::new(&self.o, image, &host, base, key, &quiet)
            };
            again().map(Arc::new).map_err(|e| e.to_string())
        });
        s.clone().map_err(|e| Error::format("the lift, made again for a unit's text", e))
    }

    /// The text of the unit whose file is `name`, made now (and noted for [`Texts::finish`]). A unit of another lift
    /// than the one gen/ holds now is an error: the lift is done again.
    pub fn text(&self, name: &str) -> Result<String> {
        let s = self.session()?;
        let listed_key = std::fs::read_to_string(self.o.gen_dir.join(KEY_FILE)).unwrap_or_default();
        if listed_key.lines().next() != Some(s.key()) {
            return Err(Error::format("the lift", "gen/ holds another lift than the one asked for: lift again"));
        }
        let (text, listed) = s.unit_text(name)?;
        self.made.lock().unwrap_or_else(|p| p.into_inner()).insert(listed.name.clone(), listed);
        Ok(text)
    }

    /// What [`sem::native`] did in the units whose texts were made, for the build's log (None: it is off).
    pub fn fp_native_note(&self) -> Option<String> {
        self.session.get()?.as_ref().ok()?.fp_native_note()
    }

    /// Record the content keys made since the last call. A failed compile still learns its own keys, but only
    /// a successful one shares them with other work folders.
    pub fn finish(&self, built: bool) -> Result<()> {
        let made = std::mem::take(&mut *self.made.lock().unwrap_or_else(|p| p.into_inner()));
        if made.is_empty() {
            return Ok(());
        }
        note_units(&self.o.gen_dir, &made, false)?;
        if built && let Some(store) = &self.o.store {
            store::note_units(store, self.session()?.key(), &made)?;
        }
        Ok(())
    }
}

/// Merge by name and unit key. Another folder may already have filled in part of the shared list.
fn note_units(dir: &Path, made: &BTreeMap<String, Listed>, pending_only: bool) -> Result<()> {
    let path = dir.join(UNITS_FILE);
    let text = std::fs::read_to_string(&path).at(&path)?;
    let mut list = units::parse_list(&text);
    // parse_list skips damaged lines. Never turn a broken shared list into a shorter one.
    if pending_only && list.len() != text.lines().filter(|l| !l.starts_with('#')).count() {
        return Ok(());
    }
    for (name, unit) in made {
        if let Some(old) = list.get_mut(name)
            && old.key == unit.key
            && (!pending_only || old.is_pending())
        {
            old.clone_from(unit);
        }
    }
    let all: Vec<Listed> = list.into_values().collect();
    fsx::write_if_changed(&path, units::list_text(&all).as_bytes()).map(|_| ())
}

/// One unit's lift, written.
struct Done {
    listed: Listed,
    written: bool,
    counted: Vec<profile::Counted>,
    marks: passes::MarkStats,
    simplified: passes::SimplifyStats,
    /// The functions split, and the pieces they were split into.
    split: usize,
    pieces: usize,
    unsupported: BTreeMap<&'static str, usize>,
}

/// One unit lifted and its file written (unless the file there has its text already).
fn write_unit(s: &Session, previous: &BTreeMap<String, Listed>, unit: &Unit) -> Result<Done> {
    let made = s.make(unit)?;
    let listed = made.listed(unit);
    let path = s.o.gen_dir.join(format!("{}.ll", unit.name));
    // (the same text as the file there: left as it is, its time too, so the compile sees nothing new)
    let same = previous.get(&unit.name).is_some_and(|p| {
        p.content == listed.content && std::fs::metadata(&path).is_ok_and(|m| m.len() == listed.bytes)
    });
    if !same {
        fsx::write_atomic(&path, made.text.as_bytes())?;
    }
    let Made { counted, marks, simplified, split, pieces, unsupported, .. } = made;
    Ok(Done { listed, written: !same, counted, marks, simplified, split, pieces, unsupported })
}

/// The hashes the switched functions are looked up by in the profile `p`: each one's own (the lift's image, every
/// switch on) when the profile has it so, else the game's own code's (every switch off: a profile recorded without the
/// mods, as the shipped one is) when the profile has that. Without it a function a mod patches lost its counts, its
/// hot unit and its cold placement. Returns how many were given the game's hash.
fn profile_hashes(
    hashes: &mut BTreeMap<u64, u64>,
    p: &profile::Profile,
    image: &image::Image,
    plan: &cfg::plan::Plan,
    switched: &BTreeMap<u64, switches::Switched>,
    s: &switches::Switches,
) -> usize {
    if switched.is_empty() {
        return 0;
    }
    let game = switches::game_view(image, s);
    let mut kept = 0;
    for &entry in switched.keys() {
        let (Some(f), Some(h)) = (plan.functions.get(&entry), hashes.get_mut(&entry)) else { continue };
        if p.function(entry, *h).is_some() {
            continue;
        }
        let own = profile::code_hash(f.pcs().map(|pc| game.insn(pc).unwrap_or(0)));
        if own != *h && p.function(entry, own).is_some() {
            *h = own;
            kept += 1;
        }
    }
    kept
}

/// The hot functions of a profile: those that ran most, hottest first, until they hold `share` of everything counted
/// (at most `max`); the busiest of them ([`speed_hot`]); and the visit count over all functions with a matching
/// profile.
fn hot_functions(
    profile: &profile::Profile,
    plan: &cfg::plan::Plan,
    hash_of: &dyn Fn(u64) -> u64,
    share: f64,
    max: usize,
) -> (BTreeSet<u64>, BTreeSet<u64>, u64) {
    let mut ranked: Vec<(u64, u64)> = plan
        .functions
        .keys()
        .filter_map(|&e| profile.function(e, hash_of(e)).map(|f| (f.weight(), e)))
        .filter(|&(w, _)| w > 0)
        .collect();
    ranked.sort_by_key(|&(w, e)| (std::cmp::Reverse(w), e));
    let total: u64 = ranked.iter().map(|&(w, _)| w).sum();
    let (mut sum, mut hot) = (0u64, BTreeSet::new());
    for &(w, e) in &ranked {
        if hot.len() >= max || (sum as f64) >= share * total as f64 {
            break;
        }
        sum += w;
        hot.insert(e);
    }
    let speed = speed_hot(&ranked[..hot.len()]);
    (hot, speed, total)
}

/// The busiest of the hot functions `ranked` (visits and entry, hottest first): those that hold four fifths of the
/// visits of all of them, and every one that ran as often as the last of these, so that no order of equals decides.
fn speed_hot(ranked: &[(u64, u64)]) -> BTreeSet<u64> {
    let total: u64 = ranked.iter().map(|&(w, _)| w).sum();
    let enough = total - total / 5;
    let (mut sum, mut last) = (0u64, 0u64);
    let mut speed = BTreeSet::new();
    for &(w, e) in ranked {
        if sum >= enough && w != last {
            break;
        }
        (sum, last) = (sum + w, w);
        speed.insert(e);
    }
    speed
}

/// The whole lift (see the module's docs). `r` hears its progress and log.
pub fn run(o: &LiftOptions, r: &Reporter) -> Result<LiftOutcome> {
    run_with(o, r).map(|(out, _)| out)
}

/// The game's image the lift reads, in `image`: its two files there, or the player told it is missing.
pub fn image_there(image: &Path) -> Result<()> {
    if !image.join("image.bin").is_file() || !image.join("image.json").is_file() {
        return Err(Error::player(
            "image_missing",
            format!("The game's image is missing from {} (image.bin, image.json).", image.display()),
        ));
    }
    Ok(())
}

/// The whole lift, and its [`Session`] when it was worked out (a lift done now; not one unchanged or restored), for
/// [`Texts`].
pub fn run_with(o: &LiftOptions, r: &Reporter) -> Result<(LiftOutcome, Option<Arc<Session>>)> {
    let t0 = Instant::now();
    r.stage(Stage::Lift, "Translating the game's code");
    image_there(&o.image)?;
    let differs = o.codegen.abi_differs();
    if !differs.is_empty() {
        // (a game module's IR has the runtime's fixed choices: builder/rt/a64_config.h)
        return Err(Error::format(
            "the lift's options",
            format!("{} differ from the runtime's fixed lift ABI (builder/rt/a64_config.h)", differs.join(", ")),
        ));
    }
    if o.codegen.slim != Slim::default() {
        r.log(format!("lift: LONGSHOT_SLIM: {:?}", o.codegen.slim));
    }
    let image = image::Image::load(&o.image).map_err(|e| Error::format("the game's image", e.to_string()))?;
    let host = match &o.host {
        Some(h) => Host::read(h)?,
        None => Host::default(),
    };
    let base = base_key(o);
    let key = whole_key(o, &host, &base)?;
    std::fs::create_dir_all(&o.gen_dir).at(&o.gen_dir)?;
    let keep_text = o.keeps_text();
    // (a lift given mods' sites has their list beside it)
    let lists = o.mod_sites.is_empty() || o.gen_dir.join(sites::modsites::LIST_NAME).is_file();
    if !o.force && lists && unchanged(&o.gen_dir, &key, keep_text) {
        if !keep_text {
            remove_unit_files(&o.gen_dir, &BTreeSet::new())?;
        }
        r.log(format!("lift: unchanged (key {}), {:.1} s", &key[..12], t0.elapsed().as_secs_f64()));
        return Ok((described(&o.gen_dir, key, How::Unchanged, t0), None));
    }
    // (the lift of this key marked in use in the store until the lift is done: another build's prune leaves it. A
    // store that cannot be used costs this build a lift, never the build)
    let mut store = o.store.as_deref();
    let _in_use = match store.map(|s| store::in_use(s, &key)).transpose() {
        Ok(u) => u,
        Err(e) => {
            r.log(format!("lift: the store of lifts not used: {e}"));
            store = None;
            None
        }
    };
    if !o.force
        && let Some(s) = store
    {
        match store::restore(s, &key, &o.gen_dir) {
            Ok(true) if unchanged(&o.gen_dir, &key, keep_text) => {
                r.log(format!("lift: taken from the store (key {})", &key[..12]));
                return Ok((described(&o.gen_dir, key, How::Restored, t0), None));
            }
            Ok(_) => {}
            // (a restore that stopped took the key file out first, so gen/ is not taken for this lift; the files it
            // placed are this key's, which the lift keeps or writes again as it does the last lift's)
            Err(e) => r.log(format!("lift: not taken from the store: {e}")),
        }
    }
    // (written last again: a lift that stops leaves none. One that cannot be taken out stops the lift here, before the
    // header or a unit is touched: the last lift's key over this one's units would take them for the last lift's)
    fsx::remove_file(&o.gen_dir.join(KEY_FILE))?;
    // (and the runtime header, the module's ABI the compile checks, written after units.txt: a lift that stops before
    // leaves none, never the last lift's header over the units this one has begun to replace. One that cannot be taken
    // out stops the lift here, before a unit is written)
    fsx::remove_file(&o.gen_dir.join("rt").join("a64.h"))?;

    let session = Session::new(o, image, &host, base, key.clone(), r)?;
    let s = &session;
    // (the build's named locations, checked before anything is lifted: one that does not fit stops the lift, as a
    // site does)
    let named = match &o.tables {
        Some(t) => sites::named(&sites::Tables::new(t), &s.image, &s.plan)
            .map_err(|e| Error::format("the named locations", e.to_string()))?,
        None => Vec::new(),
    };
    if !named.is_empty() {
        r.log(format!(
            "lift: {} named location(s), each a function the lift found, a datum in main's data or a field's offset",
            named.len()
        ));
    }
    let instrument = s.instrument();
    let planned = &s.planned;

    // (the units the last lift listed with these keys are kept; an instrumented lift writes every unit again, as its
    // profile map is made from the units' counters. Without the texts kept, a unit is made only when the compile asks
    // for its text: listed here with its key, its estimated cost and no content key yet)
    let previous = units::parse_list(&std::fs::read_to_string(o.gen_dir.join(UNITS_FILE)).unwrap_or_default());
    let mut kept: Vec<Listed> = Vec::new();
    let mut todo: Vec<&Unit> = Vec::new();
    for u in planned {
        let file = o.gen_dir.join(format!("{}.ll", u.name));
        let reuse = !instrument
            && previous.get(&u.name).is_some_and(|p| {
                p.key == u.key && (!keep_text || std::fs::metadata(&file).is_ok_and(|m| m.len() == p.bytes))
            });
        if reuse {
            kept.push(previous[&u.name].clone());
        } else if keep_text {
            todo.push(u);
        } else {
            kept.push(units::Listed::pending(u));
        }
    }
    todo.sort_by_key(|u| std::cmp::Reverse(u.cost));
    let names: BTreeSet<String> =
        if keep_text { planned.iter().map(|u| format!("{}.ll", u.name)).collect() } else { BTreeSet::new() };
    remove_unit_files(&o.gen_dir, &names)?;
    let pending = kept.iter().filter(|l| l.is_pending()).count();
    r.log(format!(
        "lift: {} units, {} kept from the last lift, {}{}",
        planned.len(),
        kept.len() - pending,
        if keep_text { format!("{} to write", todo.len()) } else { format!("{pending} new") },
        if keep_text { "" } else { " (their texts are made as the compile needs them, not kept)" }
    ));

    let next = AtomicUsize::new(0);
    let finished = Mutex::new(0usize);
    let results: Mutex<Vec<Result<(String, Done)>>> = Mutex::new(Vec::new());
    let workers = o.jobs.max(1).min(todo.len().max(1));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(u) = todo.get(i) else { break };
                    let done = write_unit(s, &previous, u).map(|d| (u.name.clone(), d));
                    let failed = done.is_err();
                    results.lock().expect("a worker panicked").push(done);
                    // (the count and its progress said together, in the order of the counts: two workers could else say
                    // them the other way round, and the last said be less than the total)
                    {
                        let mut n = finished.lock().unwrap_or_else(|e| e.into_inner());
                        *n += 1;
                        r.units(*n, todo.len());
                        r.progress(*n as f64 / todo.len() as f64);
                    }
                    if failed {
                        next.store(todo.len(), Ordering::Relaxed); // (the others stop after their unit)
                    }
                }
            });
        }
    });
    let mut map: BTreeMap<String, Vec<profile::Counted>> = BTreeMap::new();
    let (mut marks, mut simplified) = (passes::MarkStats::default(), passes::SimplifyStats::default());
    let mut all = kept;
    let mut units_written = 0;
    let (mut split, mut pieces) = (0usize, 0usize);
    let mut unsupported: BTreeMap<&'static str, usize> = BTreeMap::new();
    for done in results.into_inner().expect("a worker panicked") {
        let (name, d) = done?;
        for (form, n) in &d.unsupported {
            *unsupported.entry(form).or_default() += n;
        }
        marks += d.marks;
        simplified += d.simplified;
        units_written += usize::from(d.written);
        split += d.split;
        pieces += d.pieces;
        if instrument {
            map.insert(name, d.counted);
        }
        all.push(d.listed);
    }
    let units_lifted = todo.len();

    // (the other files: small, made from the plan and the image)
    let unit_of: BTreeMap<u64, &str> =
        planned.iter().flat_map(|u| u.functions.iter().map(move |&e| (e, u.name.as_str()))).collect();
    let functions_text = files::functions_txt(&s.plan, &|e| unit_of.get(&e).map(|s| s.to_string()));
    let (imports, stubs, nvn) = files::imports_c(&s.image, &host);
    let mut out: Vec<(String, String)> = vec![
        ("table.c".into(), files::table_c(&s.plan)),
        ("imports.c".into(), imports),
        ("locations.c".into(), sites::locations_c(&named)),
        ("functions.txt".into(), functions_text),
        (EDITS_FILE.into(), s.edits.list_text()),
    ];
    match &o.npdm {
        Some(p) => {
            let npdm =
                files::Npdm::parse(&std::fs::read(p).at(p)?).map_err(|e| Error::format(p.display().to_string(), e))?;
            out.push(("image.c".into(), files::image_c(&s.image, &npdm)));
        }
        None => {
            fsx::remove_file(&o.gen_dir.join("image.c"))?;
            r.warn("no_npdm", "No main.npdm was given: gen/image.c (the boot constants) is not written.");
        }
    }
    if instrument {
        out.push(("profile_map.txt".into(), profile::Map { build: s.build.clone(), units: map }.to_text()));
    } else {
        fsx::remove_file(&o.gen_dir.join("profile_map.txt"))?;
    }
    out.push((UNITS_FILE.into(), units::list_text(&all)));
    // (the runtime's files last, after units.txt: their a64.h says the module's ABI the compile checks the tree against
    // (build-driver check_module_abi), so a lift stopped before the end leaves the last lift's header with the last
    // lift's units, refused as a whole where the ABI changed, never this lift's header over the units of another ABI)
    out.extend(files::RUNTIME.iter().map(|(n, t)| (format!("rt/{n}"), (*t).to_string())));
    mod_sites::write(&o.gen_dir, s.edits.mod_list.as_deref())?;
    for (name, text) in &out {
        fsx::write_if_changed(&o.gen_dir.join(name), text.as_bytes())?;
    }
    let ir: u64 = all.iter().map(|u| u.bytes).sum();
    let largest = all.iter().map(|u| u.bytes).max().unwrap_or(0);
    r.log(format!(
        "lift: {} functions in {} units ({} MB of IR{}, the largest unit {} MB), {} of them edited; {stubs} import \
         stubs, {nvn} NVN functions routed",
        s.plan.functions.len(),
        all.len(),
        ir >> 20,
        if all.iter().any(Listed::is_pending) { ", some estimated" } else { "" },
        largest >> 20,
        s.edits.functions.len()
    ));
    if split > 0 {
        r.log(format!("lift: {split} functions too big for the compiler split into {pieces} pieces"));
    }
    if !unsupported.is_empty() {
        // (each a trap in the lifted code: the guest stops there if it runs it)
        let forms: Vec<String> = unsupported.iter().map(|(form, n)| format!("{n} {form}")).collect();
        r.log(format!(
            "lift: instructions lowering does not do, each a trap where it is (in the units lifted now): {}",
            forms.join(", ")
        ));
    }
    if units_lifted > 0 {
        r.log(format!(
            "lift: page marks shared by {} groups for {} of {} stores, {} left to another block's; simplified: {} reads forwarded, {} pure ops \
             shared, {} dead writes, {} dead values",
            marks.groups,
            marks.grouped,
            marks.stores,
            marks.sunk,
            simplified.forwarded,
            simplified.shared,
            simplified.dead_writes,
            simplified.dead_values
        ));
    }
    let edited = s.edits.functions.len();
    let functions = s.plan.functions.len();
    let mut key_text = format!("{key}\nfunctions {functions}\nedited {edited}\nunits {}\n", all.len());
    // (with the hot units made for hot-cold splitting: a compile on its own checks its switch against it, hot_split_of)
    if let Some(skip) = &o.hot_split {
        key_text.push_str(&format!("{HOT_SPLIT_LINE}{}\n", hot_split_words(skip)));
    }
    fsx::write_atomic(&o.gen_dir.join(KEY_FILE), key_text.as_bytes())?;
    // (the lift is whole in gen/ already: a store that cannot keep it costs another work folder a lift, not this one)
    if let Some(store) = store
        && let Err(e) = store::save(store, &key, &o.gen_dir)
    {
        r.log(format!("lift: not kept in the store for other work folders: {e}"));
    }
    let seconds = t0.elapsed().as_secs_f64();
    r.log(format!("lift: done in {seconds:.1} s ({units_lifted} units lifted, {units_written} written)"));
    let outcome =
        LiftOutcome { key, how: How::Lifted, functions, edited, units: all, units_lifted, units_written, seconds };
    Ok((outcome, Some(Arc::new(session))))
}

/// The `lifted_*.ll` files in gen/ but those `keep` names, deleted.
fn remove_unit_files(gen_dir: &Path, keep: &BTreeSet<String>) -> Result<()> {
    for entry in std::fs::read_dir(gen_dir).at(gen_dir)? {
        let name = entry.at(gen_dir)?.file_name().to_string_lossy().into_owned();
        if name.starts_with("lifted_") && name.ends_with(".ll") && !keep.contains(&name) {
            fsx::remove_file(&gen_dir.join(&name))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
