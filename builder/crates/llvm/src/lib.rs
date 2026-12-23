//! The LLVM IR writer: mid IR functions as one textual LLVM module (a `.ll` file) the pinned clang compiles.
//!
//! **The ABI**: every guest function is `void f_<entry>(A64CtxBiased *)` over the context of builder/rt/a64.h
//! ([`ctx`]), its pointer [`abi::CTX_BIAS`] bytes into the context ([`Options::ctx_bias`]); a C function gets the
//! context itself. A call of another guest function is a C call of it, a tail call is `musttail`, a BLR or a BR that is
//! no table goes through a two-slot site cache as `A64_ICALL` / `A64_IJUMP` do (rt/a64.h), and the runtime's functions
//! are rt's.
//!
//! **Guest state** lives in a local slot per location (an `alloca`, which LLVM turns into SSA values): loaded from the
//! context at entry, stored back before anything outside the function can look (a call, an SVC, a trap, an exit), and
//! loaded again after a call. Only the locations the function writes are stored back. The context parameter is
//! `noalias`: no guest memory access can touch it, so a guest store never forces a register back to memory.
//!
//! **Fast paths** ([`Op::Checked`]): the fast value is computed inline, and a branch weighted unlikely goes around a
//! call of the helper, whose value a phi takes. Each helper is written once per module, `internal`, `noinline` and
//! `cold`, reading no memory: LLVM keeps the slow path out of the hot code and lays it apart.

use mir::{
    BinOp, BlockId, Callee, Dest, Edge, FBinOp, FCast, FClass, FPred, FUnOp, Flag, Function, Global, HostArg, Loc, Op,
    Order, Pred, Reduce, Rmw, Space, Table, Term, Type, UnOp, Value,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;

#[cfg(test)]
mod hotsplit_tests;
mod sync;

pub use sync::{Shape, Summaries, Summary, every as sync_every, summarize_all};

/// The context's layout (builder/rt/a64.h's `GuestContext`, which asserts it): byte offsets of its fields.
pub mod ctx {
    /// `x[0]`; `x[n]` is at `8 * n`, and `x[31]` is SP.
    pub const X: u64 = 0;
    /// `x[31]`.
    pub const SP: u64 = 31 * 8;
    /// `n`, `z`, `c`, `v`: one byte each, from here.
    pub const NZCV: u64 = 264;
    /// `vreg[0]`; `vreg[n]`, V`n`'s 16 bytes (its low byte first), is at `VREG + 16 * n`.
    pub const VREG: u64 = 272;
    /// `tpidr_el0`.
    pub const TPIDR: u64 = 784;
    /// `tpidrro_el0`.
    pub const TPIDRRO: u64 = 792;
    /// `fpcr`.
    pub const FPCR: u64 = 800;
    /// `fpsr`.
    pub const FPSR: u64 = 808;
    /// `poll`, a `uint32_t`.
    pub const POLL: u64 = 856;
    /// `piece`, a `uint32_t`: which entry block the next piece of a split function starts at.
    pub const PIECE: u64 = 860;
    /// `sizeof(Ctx)`.
    pub const SIZE: u64 = 864;
}

/// The lift ABI's fixed choices (builder/rt/a64_config.h, which the runtime is built with): every lift of a game
/// module writes its IR with these, so the module loads into any runtime of the same ABI id.
pub mod abi {
    /// Back edges poll for an interrupt (A64_POLLING).
    pub const POLLS: bool = true;
    /// A store marks its pages only where the GPU bitmap says a GPU mapping is (A64_MARK_BITMAP).
    pub const MARK_BITMAP: bool = true;
    /// The soft write watch's pages (A64_DIRTY_PAGES).
    pub const DIRTY_PAGES: u64 = 1 << 27;
    /// The marks' summary after them in the same table: a byte per 2^this pages (A64_DIRTY_SUM_SHIFT).
    pub const DIRTY_SUM_SHIFT: u32 = 8;
    /// Where guest address 0 is in the host (A64_HOST_BASE).
    pub const MEMORY_BASE: u64 = 0x1000_0000_0000;
    /// How far into its context a lifted function's context pointer is (A64_CTX_BIAS): x86-64 reaches 128 bytes either
    /// side of a pointer with a one-byte displacement, so every X register and SP has one.
    pub const CTX_BIAS: u64 = 128;
}

/// The architecture the IR's inline assembly is written for (an empty `asm` in a vector register: `=x` on x86-64, `=w`
/// on arm64): the builder's own, as the module's target is. IR made for one does not compile for the other, so a lift's
/// keys carry it wherever it is not x86-64 (lift's `codegen_text`; x86-64's keys stay as they were).
pub const ASM_ARCH: &str = if cfg!(target_arch = "x86_64") { "x86_64" } else { "arm64" };

/// What the build asks of the lifted code, decided when the IR is written. The ABI's part (polls, the bitmap, the
/// pages, the base, the context pointer's bias) is fixed for a game module ([`abi`], [`Options::abi_differs`]); a
/// test's standalone IR may differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Back edges poll for an interrupt (A64_POLLING).
    pub polls: bool,
    /// A store marks its pages only where the GPU bitmap says a GPU mapping is (A64_MARK_BITMAP).
    pub mark_bitmap: bool,
    /// The soft write watch's pages (A64_DIRTY_PAGES).
    pub dirty_pages: u64,
    /// Where guest address 0 is in the host (A64_HOST_BASE).
    pub memory_base: u64,
    /// Lifted functions take the context pointer this many bytes into the context (A64_CTX_BIAS); the runtime's and the
    /// host's take the context itself.
    pub ctx_bias: u64,
    /// A guest call gives back X19 to X29 and SP as they were (the calling convention): they are not reloaded after
    /// it (sync.rs).
    pub callee_saved: bool,
    /// Each fast path ([`Op::Checked`]) counts its runs into the external `i64` `lifter_fast_checks`, and those that
    /// took the slow path into `lifter_slow_checks` (for tests/py/test_lifter_semantics.py: both paths run).
    pub count_checks: bool,
    /// A development build's write-watch (docs/dev/reference/reverse-engineering.md): each store to guest memory (not
    /// through SP) that overlaps the unit's watched range (`@watch.range`, two `i64`s, the first byte and the end, set
    /// by host/re_watch.c through `hos_watch_register`) calls `hos_watch_hit` with its function, its guest block, its
    /// place among the block's stores, its address, size and value. Off (the default), the IR is as without it.
    pub watch_stores: bool,
    /// Smaller code for the marks, the polls and the sync ([`Slim`]). Off, the IR is as without it.
    pub slim: Slim,
    /// Every function the module defines is `denormal_fpenv(dynamic)`: the host's MXCSR flushes subnormals as FPCR.FZ
    /// says (`sem::native`, whose float compares read their operands unflushed), so LLVM must not take them for IEEE's
    /// (it would make a compare of a constant a test of the operand's bits, which DAZ does not change). Off, the IR is
    /// as without it.
    pub dynamic_denormals: bool,
}

/// `text`, a module this crate wrote, as `clang` reads it: one that rejects [`Options::dynamic_denormals`]'s
/// `denormal_fpenv(dynamic)` (LLVM 21 and older; CI's is 18) is given `"denormal-fp-math"="dynamic,dynamic"`, the
/// attribute it reads instead (and LLVM 23 parses and ignores, which is why the build's clang is given the other).
/// Which `clang` reads is asked once.
#[doc(hidden)]
pub fn for_clang(text: String, clang: &str) -> String {
    static OLD: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let old = *OLD.get_or_init(|| {
        let ir = "define void @f() #0 {\n  ret void\n}\nattributes #0 = { denormal_fpenv(dynamic) }\n";
        let probe = std::env::temp_dir().join(format!("longshot-builder-fpenv-{}.ll", std::process::id()));
        std::fs::write(&probe, ir).unwrap();
        let read = std::process::Command::new(clang)
            .args(["-S", "-Wno-override-module", "-o"])
            .arg(probe.with_extension("s"))
            .arg(&probe)
            .output()
            .is_ok_and(|o| o.status.success());
        let _ = (std::fs::remove_file(&probe), std::fs::remove_file(probe.with_extension("s")));
        !read
    });
    if old { text.replace(" denormal_fpenv(dynamic)", r#" "denormal-fp-math"="dynamic,dynamic""#) } else { text }
}

/// [`Options::slim`]: the parts of the lifted code written smaller, each the same to the game.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slim {
    /// A mark ([`Op::Mark`]) asks the GPU's page bitmap for its first page alone (inline, that page's byte of it; the
    /// helper then its bit): the host sets each mapping's guest pages, at whatever GPU address, and the page before
    /// (host/nvdrv.c map_add, host/mark_bitmap.c), so a mark of 4 KB and a byte at most that ends on a mapping starts on
    /// a page that is set (a wider one is tested as without Slim). The module's mark helpers keep every
    /// register.
    pub marks: bool,
    /// Pass just the address at common store widths. With marks off the writer never makes a helper.
    pub mark_widths: bool,
    /// What seldom runs in the middle of a function is a call that keeps the general registers: a poll's (one helper of
    /// the module, its branch unlikely) and the fast paths' helpers ([`Op::Checked`]).
    pub slow: bool,
    /// A location written on some ways into a block and not on others is stored on those ways (sync.rs).
    pub sync: bool,
    /// The lift works out the program's summaries ([`summarize_all`], [`Module::set_summaries`]): a direct call stores only
    /// the dirty locations its callee or the caller after it may read (sync.rs).
    pub summaries: bool,
    /// The lift leaves a poll only on the edges that close a loop (`passes::polls_on_cycles`): code that runs once on its
    /// way through does not poll. Control may also come round through functions that jump to each other, so a
    /// tail call back and every indirect jump polls. Guest values are the same; a thread asked for its core gives it at
    /// another place of its code.
    pub loop_polls: bool,
    /// Functions the profile never saw run share the code that checks an indirect call or jump's cache (as hot ones but
    /// the busiest, and what never ran of the others, do with `compact_hot`).
    pub cold_sites: bool,
    /// Keep a rarely used vector or argument register in the context when copying it back at calls costs more than all
    /// its uses.
    pub sparse_registers: bool,
    /// Keep a byte shuffle's indices with its own table on x86-64.
    pub table_indices: bool,
    /// Smaller x86-64 code. In a hot unit ([`Module::split_cold`]), functions made for size, shared site and mark checks
    /// and direct argument slots, but for the busiest ([`Module::set_speed_hot`]), which take none of these.
    /// In every unit, one host address for the accesses at constants from one guest address, code that never ran made
    /// for size alone, and the helpers of all a lift's units in one of them ([`Module::share_helpers`]).
    /// The argument slots need `sparse_registers` too, and the shared site checks `cold_sites`.
    pub compact_hot: bool,
}

impl Slim {
    /// The parts a switch that is on asks for: all.
    pub const ON: Slim = Slim {
        marks: true,
        mark_widths: true,
        slow: true,
        sync: true,
        summaries: true,
        loop_polls: true,
        cold_sites: true,
        sparse_registers: true,
        table_indices: true,
        compact_hot: true,
    };

    /// The comma-separated parts of `list`. An unknown word reports the accepted names.
    pub fn parse(list: &str) -> Result<Slim, String> {
        let mut s = Slim::default();
        for part in list.split(',').map(str::trim) {
            *match part {
                "marks" => &mut s.marks,
                "mark_widths" => &mut s.mark_widths,
                "slow" => &mut s.slow,
                "sync" => &mut s.sync,
                "summaries" => &mut s.summaries,
                "loop_polls" => &mut s.loop_polls,
                "cold_sites" => &mut s.cold_sites,
                "sparse_registers" => &mut s.sparse_registers,
                "table_indices" => &mut s.table_indices,
                "compact_hot" => &mut s.compact_hot,
                _ => {
                    return Err(format!(
                        "no part {part:?}: marks, mark_widths, slow, sync, summaries, loop_polls, cold_sites, sparse_registers, table_indices, compact_hot"
                    ));
                }
            } = true;
        }
        Ok(s)
    }
}

impl Default for Options {
    /// The native build's: polls, the GPU bitmap, 2^27 pages, the window at 16 TB, callee-saved registers kept.
    fn default() -> Options {
        Options {
            polls: abi::POLLS,
            mark_bitmap: abi::MARK_BITMAP,
            dirty_pages: abi::DIRTY_PAGES,
            memory_base: abi::MEMORY_BASE,
            ctx_bias: abi::CTX_BIAS,
            callee_saved: true,
            count_checks: false,
            watch_stores: false,
            slim: Slim::default(),
            dynamic_denormals: false,
        }
    }
}

impl Options {
    /// Whether the code is [`Slim::compact_hot`]'s, which is x86-64's.
    pub fn compact(&self) -> bool {
        ASM_ARCH == "x86_64" && self.slim.compact_hot
    }

    /// The context's byte `offset` as lifted code reaches it: from its context pointer ([`Options::ctx_bias`]).
    fn ctx_disp(&self, offset: u64) -> i64 {
        offset as i64 - self.ctx_bias as i64
    }

    /// The ABI choices these options make differently from the runtime's ([`abi`]), named: empty when the IR they
    /// write can be linked into a game module.
    pub fn abi_differs(&self) -> Vec<&'static str> {
        let mut d = Vec::new();
        if self.polls != abi::POLLS {
            d.push("polls");
        }
        if self.mark_bitmap != abi::MARK_BITMAP {
            d.push("the GPU page bitmap");
        }
        if self.dirty_pages != abi::DIRTY_PAGES {
            d.push("the page marks' size");
        }
        if self.memory_base != abi::MEMORY_BASE {
            d.push("the guest window's base");
        }
        if self.ctx_bias != abi::CTX_BIAS {
            d.push("the context pointer's bias");
        }
        d
    }
}

/// A module being written: functions are added one by one, and [`Module::finish`] gives the text.
pub struct Module {
    opts: Options,
    body: String,
    globals: String,
    defined: BTreeSet<u64>,
    called: BTreeSet<u64>,
    runtime: BTreeSet<&'static str>,
    intrinsics: BTreeSet<String>,
    tables: BTreeSet<Table>,
    /// An instrumented unit's name (`--profile-generate`): its blocks and branches count into `@lsp.counts`.
    unit: Option<String>,
    /// The counters given out so far, and what each counts.
    counted: Vec<profile::Counted>,
    counters: u32,
    /// Metadata nodes after `!0` (branch weights, entry counts), `!1` on.
    meta: Vec<String>,
    /// The helpers written so far, by name; in a debug build with what each computes (its parameters, body and result:
    /// a name is written once, so two helpers of one name, from two functions, must compute the same).
    helpers: BTreeMap<String, Option<Box<mir::Helper>>>,
    /// The out-of-line cache probes it calls, by their miss handlers: one for BLRs and one for BRs.
    site_helpers: BTreeSet<&'static str>,
    /// Whether it calls the poll's helper.
    poll_helper: bool,
    /// The mark helpers it calls: of a common width or taking it (None), and whether by the check of the page's byte.
    mark_helpers: BTreeSet<(Option<u32>, bool)>,
    /// The helpers are one unit's for all of a lift ([`Module::share_helpers`]). None: it has its own.
    shared: Option<Shared>,
    /// What the names of its own helpers end with ([`Module::set_source_filename`]).
    own: String,
    /// The functions of a hot unit made for speed ([`Module::set_speed_hot`]), by entry.
    speed_hot: BTreeSet<u64>,
    /// The node of an unlikely branch's weights (`!{1, 2000}`), once one is needed.
    unlikely: Option<String>,
    /// Every symbol a function of the module is defined as (`f_<entry>`, or a body's own).
    symbols: BTreeSet<String>,
    /// The host's functions the IR calls or takes the address of, by name: their declarations.
    host_functions: BTreeMap<String, String>,
    /// The program's summaries ([`Module::set_summaries`]): a direct call of a function with one stores only what it
    /// or the caller may read (sync.rs). None: every dirty location is stored at every call.
    summaries: Option<std::sync::Arc<Summaries>>,
    /// The host's globals the IR reads or writes, by name: their declarations.
    host_globals: BTreeMap<String, String>,
    /// The module's `source_filename`, when given.
    source_filename: Option<String>,
    /// A hot unit made for hot-cold splitting, and the functions it leaves out ([`Module::split_cold`]).
    split: Option<BTreeSet<u64>>,
}

/// How a module takes part in a lift's shared helpers ([`Module::share_helpers`]).
#[derive(Clone, Copy, Debug)]
struct Shared {
    /// It defines them.
    owner: bool,
    /// The visits from which a hot guest block has a mark's byte test inline.
    min_visits: u64,
    /// The sites' probes are shared too.
    sites: bool,
}

/// What the writer knows of a function's runs: its code's hash (the profile's key), its counts from a profile, and
/// whether it never ran.
#[derive(Clone, Copy, Debug, Default)]
pub struct Runs<'p> {
    /// Its instruction words' [`profile::code_hash`].
    pub hash: u64,
    /// Its counts, when a profile has them for this code.
    pub counts: Option<&'p profile::Function>,
    /// Whether the profile says it never ran (it is then `cold`: laid out apart from the code that runs; the lift puts
    /// it in a cold unit, which the compile builds at its own level).
    pub cold: bool,
}

/// The convention of the poll's helper: on x86-64 every general register but RAX is kept and XMM0 to XMM15, not their
/// upper halves; arm64 has no such convention, nor the reason not to keep every register.
const POLL_CC: &str = if cfg!(target_arch = "x86_64") { "coldcc" } else { "preserve_allcc" };

/// The runtime's functions the IR may call, with their declarations.
const RUNTIME: &[(&str, &str)] = &[
    ("a64_svc", "declare void @a64_svc(ptr nocapture, i32)"),
    ("a64_trap", "declare void @a64_trap(ptr nocapture, i64, i32)"),
    ("a64_icall_site", "declare void @a64_icall_site(ptr nocapture, i64, ptr)"),
    ("a64_ijump_site", "declare void @a64_ijump_site(ptr nocapture, i64, ptr)"),
    ("a64_lookup", "declare ptr @a64_lookup(i64)"),
    ("a64_poll_cur", "declare void @a64_poll_cur()"),
    ("recomp_ldxr", "declare i64 @recomp_ldxr(ptr nocapture, i64, i32)"),
    ("recomp_stxr", "declare i32 @recomp_stxr(ptr nocapture, i64, i32, i64)"),
    ("recomp_ldxp", "declare void @recomp_ldxp(ptr nocapture, i64, i32, ptr nocapture, ptr nocapture)"),
    ("recomp_stxp", "declare i32 @recomp_stxp(ptr nocapture, i64, i32, i64, i64)"),
    ("recomp_clrex", "declare void @recomp_clrex(ptr nocapture)"),
    ("recomp_cntpct", "declare i64 @recomp_cntpct(ptr nocapture)"),
    // (host/hos_setjmp.c keeps the context's address, to find its slots by: compared, never read through. So no
    // `nocapture`; and not `captures(address)` either, which LLVM reads only from 21 on, where CI's clang is 18)
    ("recomp_sj_push", "declare ptr @recomp_sj_push(ptr, i64, i64, i64, i64)"),
    ("recomp_sj_setjmp", "declare i32 @recomp_sj_setjmp(ptr) returns_twice"),
    ("recomp_sj_target", "declare i64 @recomp_sj_target(ptr)"),
    ("recomp_sj_pop", "declare void @recomp_sj_pop(ptr)"),
    ("a64_icall", "declare void @a64_icall(ptr nocapture, i64)"),
];

impl Module {
    /// An empty module.
    pub fn new(opts: Options) -> Module {
        assert!(opts.ctx_bias <= ctx::SIZE, "a context pointer past its context");
        Module {
            opts,
            body: String::new(),
            globals: String::new(),
            defined: BTreeSet::new(),
            called: BTreeSet::new(),
            runtime: BTreeSet::new(),
            intrinsics: BTreeSet::new(),
            tables: BTreeSet::new(),
            unit: None,
            counted: Vec::new(),
            counters: 0,
            meta: Vec::new(),
            helpers: BTreeMap::new(),
            site_helpers: BTreeSet::new(),
            poll_helper: false,
            mark_helpers: BTreeSet::new(),
            shared: None,
            own: String::new(),
            speed_hot: BTreeSet::new(),
            unlikely: None,
            symbols: BTreeSet::new(),
            host_functions: BTreeMap::new(),
            summaries: None,
            host_globals: BTreeMap::new(),
            source_filename: None,
            split: None,
        }
    }

    /// The program's summaries for its functions' direct calls ([`summarize_all`]): each call stores only the dirty
    /// locations its callee or the caller after it may read. None without [`Options::callee_saved`]: they trust the
    /// convention with more than that does.
    pub fn set_summaries(&mut self, summaries: std::sync::Arc<Summaries>) {
        self.summaries = self.opts.callee_saved.then_some(summaries);
    }

    /// The module made for LLVM's hot-cold splitting (a hot unit's, unless `LONGSHOT_HOT_SPLIT=0`; the compile's
    /// `-hot-cold-split`): a
    /// branch whose block ran but that the profile never saw taken is weighted 0 to its block's count (else it has no
    /// weights), so that LLVM moves the region behind it, which never ran, out of the hot code; one into a block that ran
    /// through another edge (a join) is weighted 1, so that the join is not taken for cold. The functions at the entries
    /// of `skip` get no new zero weights; in every function a side that ran is kept from a probability LLVM takes for
    /// cold, and the first branch of a split function's later piece (that block is made at the function's entry address,
    /// so the counts there are not its own) has no weights. A function that calls the host's setjmp
    /// (`Op::SetjmpCall`) is written noinline, which hot-cold splitting leaves whole: an outlined region must never
    /// hold the setjmp, whose frame would be gone when a longjmp comes back to it (LLVM never inlines such a function
    /// anyway: it calls a returns_twice function).
    pub fn split_cold(&mut self, skip: BTreeSet<u64>) {
        self.split = Some(skip);
    }

    /// One copy of the helpers for all of a lift's units: `owner` defines every one (it need not call any itself), and
    /// each other unit declares those it calls. The lift must have exactly one owner among the units it links. A hot
    /// guest block visited `min_visits` times or more has a mark's byte test inline. `share_cold_sites`: the sites'
    /// probes too. Without [`Options::compact`], and in a module on its own, the helpers are internal.
    pub fn share_helpers(&mut self, owner: bool, min_visits: u64, share_cold_sites: bool) {
        if !self.opts.compact() {
            return;
        }
        self.shared = Some(Shared { owner, min_visits, sites: share_cold_sites });
        if !owner {
            return;
        }
        self.poll_helper = self.opts.slim.slow && self.opts.polls;
        if share_cold_sites {
            self.site_helpers.extend(["a64_icall_site", "a64_ijump_site"]);
        }
        if self.slim_marks() {
            let fixed = [1, 2, 4, 8, 16, 32].map(Some);
            let widths = fixed.into_iter().filter(|_| self.opts.slim.mark_widths).chain([None]);
            self.mark_helpers = widths.flat_map(|w| [(w, false), (w, true)]).collect();
        }
    }

    /// The functions of a hot unit that hold most of its visits, by entry: they are not made for size, their sites and
    /// marks are checked inline, and their arguments stay in host registers unless copying one back at calls outweighs
    /// its uses.
    pub fn set_speed_hot(&mut self, entries: BTreeSet<u64>) {
        self.speed_hot = entries;
    }

    /// The module's `source_filename` (the object's file symbol): its file's name, so the object is the same whether
    /// the compiler reads the file or the text on its standard input. Its own helpers' names end with it, so that no
    /// two units have a local function of one name (lld orders sections by their symbols' names, and two of one name
    /// make the order differ from link to link). Before any function is added: their calls name the helpers.
    pub fn set_source_filename(&mut self, name: &str) {
        debug_assert!(self.is_empty(), "named after its functions were written");
        let stem = name.strip_suffix(".ll").unwrap_or(name);
        let plain = |c: char| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' };
        self.own = format!(".{}", stem.chars().map(plain).collect::<String>());
        self.source_filename = Some(name.to_string());
    }

    /// A module whose functions count their blocks' entries and their branches' taken edges, for a profile: `unit` is
    /// its name in the profile's map (host/guest_profile.c gets the counters by it).
    pub fn instrumented(opts: Options, unit: &str) -> Module {
        Module { unit: Some(unit.to_string()), ..Module::new(opts) }
    }

    /// The counters of an instrumented module's functions so far, for the profile's map.
    pub fn counted(&self) -> &[profile::Counted] {
        &self.counted
    }

    /// `f` added, with what a profile says of its runs. `f` must verify (Function::verify).
    pub fn add(&mut self, f: &Function, runs: Runs<'_>) {
        if f.symbol().is_none() {
            self.defined.insert(f.entry);
        }
        self.symbols.insert(f.name());
        for (_, h) in f.helpers() {
            match self.helpers.get(&h.name) {
                Some(Some(seen)) => assert!(**seen == *h, "two helpers named {} compute differently", h.name),
                Some(None) => {}
                None => {
                    let kept = cfg!(debug_assertions).then(|| Box::new(h.clone()));
                    self.helpers.insert(h.name.clone(), kept);
                    let text = FnWriter::new(self, &h.body, Runs::default()).write_helper(h);
                    self.body.push_str(&text);
                }
            }
        }
        let text = FnWriter::new(self, f, runs).write();
        self.body.push_str(&text);
    }

    /// A metadata node's reference (`!N`), the node added.
    fn node(&mut self, text: String) -> String {
        self.meta.push(text);
        format!("!{}", self.meta.len())
    }

    /// The weights of a branch whose first edge is unlikely, as a node reference.
    fn unlikely(&mut self) -> String {
        if let Some(n) = &self.unlikely {
            return n.clone();
        }
        let n = self.node("!{!\"branch_weights\", i32 1, i32 2000}".into());
        self.unlikely = Some(n.clone());
        n
    }

    /// The helpers of [`Slim`] the functions call.
    ///
    /// The mark's keeps every register (`preserve_allcc`): it touches no vector register. One that does, or that calls
    /// a function that may, must not: LLVM gives back the caller's 256-bit registers and then clears their upper halves
    /// (`vzeroupper`, before the return). The poll's keeps the general registers and the vector ones' 128 bits, which is
    /// what guest code lives in ([`POLL_CC`]), so that a loop pays for its poll only when one is asked for. The float
    /// helpers', which give back a value in a vector register, keep the general registers (`preserve_mostcc`), and the
    /// caller its vectors.
    ///
    /// Where the lift's units share them ([`Module::share_helpers`]) all but the owner declare those they call, with
    /// the attributes of the definition.
    fn slim_helpers(&mut self) -> String {
        if self.opts.slim == Slim::default() {
            return String::new();
        }
        let mut text = String::new();
        let (out, pages) = (&mut text, self.opts.dirty_pages - 1);
        // (the site probe and the mark's byte test, which hot code comes to at every call and store: not cold, which
        // would make LLVM take the code around the call for cold too, and outline it)
        const CHECK: &str = "noinline #0";
        let owner = self.shared.is_none_or(|s| s.owner);
        for slow in std::mem::take(&mut self.site_helpers) {
            let head = format!("void @{}(ptr %c, i64 %target, ptr %site) {CHECK}", self.site_helper(slow));
            if self.shares_sites() && !owner {
                let _ = writeln!(out, "declare hidden {head}");
                continue;
            }
            let linkage = if self.shares_sites() { "hidden" } else { "internal" };
            // (the probe a site has inline, with the site's cache as an argument, written in a function of its own)
            let mut f = Function::new(0);
            f.terminate(f.start, Term::Return);
            let mut w = FnWriter::new(self, &f, Runs::default());
            w.site_probe("%target", slow, "%site");
            let _ = writeln!(out, "define {linkage} {head} {{\n{}  ret void\n}}\n", w.out);
        }
        let linkage = if self.shared.is_some() { "hidden" } else { "internal" };
        let own = self.helper_suffix().to_string();
        if self.poll_helper {
            let head = format!("{POLL_CC} void @lifter.poll{own}(ptr nocapture %c) #7");
            if owner {
                self.runtime.insert("a64_poll_cur");
                let _ = writeln!(
                    out,
                    "define {linkage} {head} {{\n  %p = getelementptr inbounds i8, ptr %c, i64 {}\n  store atomic i32 0, ptr %p monotonic, align 4\n  call void @a64_poll_cur()\n  ret void\n}}\n",
                    self.opts.ctx_disp(ctx::POLL)
                );
            } else {
                let _ = writeln!(out, "declare hidden {head}");
            }
        }
        // (a check goes on to its width's helper: where one is defined the other is)
        let marks = std::mem::take(&mut self.mark_helpers);
        let widths: BTreeSet<_> = marks.iter().map(|&(width, _)| (width, false)).collect();
        let written = if owner { &widths } else { &marks };
        for &(width, check) in written {
            let (name, args, last) = if let Some(bytes) = width {
                (format!("lifter.mark.w{bytes}"), "i64 %a", (bytes - 1).to_string())
            } else {
                ("lifter.mark".into(), "i64 %a, i64 %last", "%last".to_string())
            };
            if !owner {
                let (name, attrs) = if check { (format!("{name}.check"), CHECK) } else { (name, "#7") };
                let _ = writeln!(out, "declare hidden preserve_allcc void @{name}({args}) {attrs}");
                continue;
            }
            let start = |out: &mut String, kind: &str, attrs: &str| {
                let _ = writeln!(out, "define {linkage} preserve_allcc void @{name}{kind}{own}({args}) {attrs} {{");
                out.push_str("  %f = lshr i64 %a, 12\n");
                let _ = writeln!(out, "  %first = and i64 %f, {pages}");
                out.push_str(
                    "  %w = lshr i64 %first, 3\n  %wp = getelementptr inbounds i8, ptr @a64_gpu_pages, i64 %w\n",
                );
            };
            if marks.contains(&(width, true)) {
                // Finish the address before loading the byte. R11 alone suffices on x86-64, so an empty byte can
                // return without saving any registers. A neighbour's bit still needs the exact test below.
                start(out, ".check", CHECK);
                out.push_str("  %src = call ptr asm \"\", \"=r,0\"(ptr %wp) nounwind willreturn memory(none)\n");
                out.push_str("  %bits = load atomic i8, ptr %src unordered, align 1\n  %empty = icmp eq i8 %bits, 0\n");
                out.push_str("  br i1 %empty, label %no, label %probe\nno:\n  ret void\nprobe:\n");
                let _ = writeln!(out, "  musttail call preserve_allcc void @{name}{own}({args})\n  ret void\n}}\n");
            }
            start(out, "", "#7");
            out.push_str("  %bits = load atomic i8, ptr %wp unordered, align 1\n");
            out.push_str("  %s = trunc i64 %first to i8\n  %s3 = and i8 %s, 7\n  %b = lshr i8 %bits, %s3\n  %on = trunc i8 %b to i1\n");
            out.push_str("  br i1 %on, label %yes, label %no\nno:\n  ret void\nyes:\n");
            let _ = writeln!(
                out,
                "  %e = add i64 %a, {last}\n  %l = lshr i64 %e, 12\n  %lastp = and i64 %l, {pages}\n  %g = lshr i64 %first, {}\n  %gs = add i64 %g, {}",
                abi::DIRTY_SUM_SHIFT,
                self.opts.dirty_pages
            );
            for (i, at) in ["%first", "%lastp", "%gs"].iter().enumerate() {
                let _ = writeln!(
                    out,
                    "  %p{i} = getelementptr inbounds i8, ptr @a64_dirty, i64 {at}\n  store atomic i8 1, ptr %p{i} release, align 1"
                );
            }
            out.push_str("  ret void\n}\n\n");
        }
        let env = self.fpenv();
        let _ = writeln!(out, "attributes #7 = {{ nounwind uwtable noinline cold{env} }}");
        text
    }

    /// What the names of the poll's and the marks' helpers end with: nothing where the lift's units share them.
    fn helper_suffix(&self) -> &str {
        if self.shared.is_some() { "" } else { &self.own }
    }

    fn shares_sites(&self) -> bool {
        self.shared.is_some_and(|s| s.sites)
    }

    /// The name of the out-of-line probe that misses into `slow`.
    fn site_helper(&self, slow: &str) -> String {
        format!("lifter.{slow}{}", if self.shares_sites() { "" } else { &self.own })
    }

    /// The convention of the fast paths' helpers, every definition and call.
    fn helper_cc(&self) -> &'static str {
        if self.opts.slim.slow { "preserve_mostcc " } else { "" }
    }

    /// The attribute groups' denormal mode ([`Options::dynamic_denormals`]), after a space; or nothing.
    fn fpenv(&self) -> &'static str {
        if self.opts.dynamic_denormals { " denormal_fpenv(dynamic)" } else { "" }
    }

    /// Whether the marks are [`Slim`]'s (which the host's bitmap makes possible).
    fn slim_marks(&self) -> bool {
        self.opts.slim.marks && self.opts.mark_bitmap
    }

    // Only the hot units made for hot-cold splitting carry the split list.
    fn compact_hot(&self, f: &Function) -> bool {
        self.opts.compact() && self.split.is_some() && !f.as_written
    }

    /// Whether `f` is one of the busiest ([`Module::set_speed_hot`]). A split function's pieces have its entry.
    fn is_speed_hot(&self, f: &Function) -> bool {
        self.speed_hot.contains(&f.entry)
    }

    /// Whether hot `f` is made for size: compact, and not one of the busiest.
    fn small_hot(&self, f: &Function) -> bool {
        self.compact_hot(f) && !self.is_speed_hot(f)
    }

    /// How many functions it holds.
    pub fn len(&self) -> usize {
        self.symbols.len()
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.symbols.is_empty()
    }

    /// The host function `name` declared as `decl` (its first declaration stays: one name, one signature).
    fn host_function(&mut self, name: &str, decl: String) {
        self.host_functions.entry(name.to_string()).or_insert(decl);
    }

    /// The host global `g` declared, of type `ty` (an LLVM type; an array of them, of a size the IR does not need,
    /// for an element of one).
    fn host_global(&mut self, g: &Global, ty: &str) {
        let tls = if g.thread_local { "thread_local " } else { "" };
        let ty = if g.index.is_some() { format!("[0 x {ty}]") } else { ty.to_string() };
        self.host_globals
            .entry(g.symbol.clone())
            .or_insert_with(|| format!("@{} = external {tls}global {ty}", g.symbol));
    }

    /// The bytes of its functions' and globals' text so far (the declarations and metadata [`Module::finish`] adds
    /// are left out): a unit's size, and by difference a function's.
    pub fn size(&self) -> usize {
        self.body.len() + self.globals.len()
    }

    /// The module's text.
    pub fn finish(mut self) -> String {
        // (first: they call the runtime's functions, declared below)
        let helpers = self.slim_helpers();
        let mut out = String::new();
        let _ = writeln!(
            out,
            "; Written by longshot-builder (lifter/): {} functions of the game's code. Do not edit.",
            self.len()
        );
        if let Some(name) = &self.source_filename {
            let _ = writeln!(out, "source_filename = \"{}\"", name.replace(['\\', '"'], "_"));
        }
        // (the marks, then their summary: rt/a64.h A64_DIRTY_BYTES; a byte for a part group too, as a test's small table
        // has: the runtime's is whole groups)
        let _ = writeln!(
            out,
            "@a64_dirty = external global [{} x i8]",
            self.opts.dirty_pages + self.opts.dirty_pages.div_ceil(1 << abi::DIRTY_SUM_SHIFT)
        );
        if self.opts.mark_bitmap {
            let _ = writeln!(out, "@a64_gpu_pages = external global [{} x i8]", self.opts.dirty_pages / 8);
        }
        if self.opts.count_checks {
            out.push_str("@lifter_fast_checks = external global i64\n@lifter_slow_checks = external global i64\n");
        }
        out.push_str(&self.globals);
        for t in &self.tables {
            if t.elem() == Type::I8 {
                let bytes: String = t.bytes().iter().map(|b| format!("\\{b:02X}")).collect();
                let _ = writeln!(
                    out,
                    "{} = private unnamed_addr constant [{} x i8] c\"{bytes}\"",
                    table_name(*t),
                    t.entries()
                );
            } else {
                let words: Vec<String> = t.words().iter().map(|w| format!("i32 {}", *w as i32)).collect();
                let _ = writeln!(
                    out,
                    "{} = private unnamed_addr constant [{} x i32] [{}], align 4",
                    table_name(*t),
                    t.entries(),
                    words.join(", ")
                );
            }
        }
        for (name, decl) in RUNTIME {
            if self.runtime.contains(name) {
                let _ = writeln!(out, "{decl}");
            }
        }
        for i in &self.intrinsics {
            let _ = writeln!(out, "{i}");
        }
        for t in self.called.difference(&self.defined) {
            let _ = writeln!(out, "declare void @f_{t:08x}(ptr nocapture)");
        }
        for decl in self.host_globals.values() {
            let _ = writeln!(out, "{decl}");
        }
        for (name, decl) in &self.host_functions {
            if !self.symbols.contains(name) {
                let _ = writeln!(out, "{decl}");
            }
        }
        let mut ctors = Vec::new();
        if let Some(unit) = &self.unit {
            // (the counters, registered with host/guest_profile.c when the game starts)
            let n = self.counters.max(1);
            let _ = writeln!(out, "@lsp.counts = internal global [{n} x i64] zeroinitializer, align 8");
            let _ =
                writeln!(out, "@lsp.unit = private unnamed_addr constant [{} x i8] c\"{unit}\\00\"", unit.len() + 1);
            ctors.push("@lsp.ctor");
            out.push_str("declare void @lsp_register(ptr, i64, ptr)\n");
            let _ = writeln!(
                out,
                "define internal void @lsp.ctor() {{\n  call void @lsp_register(ptr @lsp.counts, i64 {n}, ptr @lsp.unit)\n  ret void\n}}"
            );
        }
        if self.opts.watch_stores {
            // (the unit's watched range, registered with host/re_watch.c when the game starts, which sets it)
            out.push_str("@watch.range = internal global [2 x i64] zeroinitializer, align 8\n");
            out.push_str("declare void @hos_watch_register(ptr)\n");
            out.push_str("declare void @hos_watch_hit(i64, i64, i32, i64, i32, i64)\n");
            out.push_str(
                "define internal void @watch.ctor() {\n  call void @hos_watch_register(ptr @watch.range)\n  ret void\n}\n",
            );
            ctors.push("@watch.ctor");
        }
        if !ctors.is_empty() {
            let list: Vec<String> =
                ctors.iter().map(|c| format!("{{ i32, ptr, ptr }} {{ i32 65535, ptr {c}, ptr null }}")).collect();
            let _ = writeln!(
                out,
                "@llvm.global_ctors = appending global [{} x {{ i32, ptr, ptr }}] [{}]",
                ctors.len(),
                list.join(", ")
            );
        }
        out.push_str(&self.body);
        out.push_str(&helpers);
        let env = self.fpenv();
        let size = if self.opts.compact() { " minsize optsize" } else { "" };
        let _ = writeln!(out, "attributes #0 = {{ nounwind uwtable{env} }}");
        let _ = writeln!(out, "attributes #1 = {{ nounwind uwtable cold{size}{env} }}");
        let _ = writeln!(out, "attributes #2 = {{ nounwind willreturn noinline cold optsize memory(none){env} }}");
        let _ = writeln!(out, "attributes #3 = {{ nounwind willreturn noinline cold optsize memory(read){env} }}");
        let _ = writeln!(out, "attributes #4 = {{ noinline{env} }}");
        out.push_str("!0 = !{!\"branch_weights\", i32 2000, i32 1}\n");
        for (i, m) in self.meta.iter().enumerate() {
            let _ = writeln!(out, "!{} = {m}", i + 1);
        }
        out
    }
}

fn llvm_type(ty: Type) -> String {
    match ty {
        Type::I1 => "i1".into(),
        Type::I8 => "i8".into(),
        Type::I16 => "i16".into(),
        Type::I32 => "i32".into(),
        Type::I64 => "i64".into(),
        Type::I128 => "i128".into(),
        Type::F16 => "half".into(),
        Type::F32 => "float".into(),
        Type::F64 => "double".into(),
        Type::Vec(n, e) => format!("<{n} x {}>", llvm_type(e.scalar())),
    }
}

/// A type as an intrinsic's name spells it: i32, f64, v4f32.
fn mangle(ty: Type) -> String {
    let scalar = |t: Type| if t.is_float() { format!("f{}", t.bits()) } else { format!("i{}", t.bits()) };
    match ty {
        Type::Vec(n, e) => format!("v{n}{}", scalar(e.scalar())),
        t => scalar(t),
    }
}

/// The mask of `llvm.is.fpclass`'s classes that are subnormal (negative and positive).
const FPCLASS_SUBNORMAL: u32 = 0x10 | 0x80;

/// The mask of `llvm.is.fpclass`'s NaN classes (signalling and quiet).
const FPCLASS_NAN: u32 = 0x1 | 0x2;

/// The global a table is written as.
fn table_name(t: Table) -> &'static str {
    match t {
        Table::AesSbox => "@lifter.aes_sbox",
        Table::AesInvSbox => "@lifter.aes_inv_sbox",
        Table::RecipSqrt => "@lifter.recip_sqrt",
        Table::Crc32 => "@lifter.crc32",
        Table::Crc32c => "@lifter.crc32c",
    }
}

fn loc_name(loc: Loc) -> String {
    format!("%r.{loc}")
}

fn loc_offset(loc: Loc) -> u64 {
    match loc {
        Loc::X(n) => ctx::X + 8 * u64::from(n),
        Loc::Sp => ctx::SP,
        Loc::Flag(f) => {
            ctx::NZCV
                + match f {
                    Flag::N => 0,
                    Flag::Z => 1,
                    Flag::C => 2,
                    Flag::V => 3,
                }
        }
        Loc::Tpidr => ctx::TPIDR,
        Loc::TpidrRo => ctx::TPIDRRO,
        Loc::Fpcr => ctx::FPCR,
        Loc::Fpsr => ctx::FPSR,
        Loc::V(n) => ctx::VREG + 16 * u64::from(n),
    }
}

fn rmw_name(op: Rmw) -> &'static str {
    match op {
        Rmw::Xchg => "xchg",
        Rmw::Add => "add",
        Rmw::And => "and",
        Rmw::Or => "or",
        Rmw::Xor => "xor",
        Rmw::Max => "max",
        Rmw::Min => "min",
        Rmw::UMax => "umax",
        Rmw::UMin => "umin",
    }
}

fn order_name(o: Order) -> &'static str {
    match o {
        Order::Relaxed => "monotonic",
        Order::Acquire => "acquire",
        Order::Release => "release",
        Order::SeqCst => "seq_cst",
    }
}

/// Whether the low `w` bits of `bits` are a NaN of that width's float format.
fn is_nan_bits(w: u32, bits: u128) -> bool {
    let frac = match w {
        16 => 10,
        32 => 23,
        _ => 52,
    };
    let exp = (1u128 << (w - 1 - frac)) - 1;
    (bits >> frac) & exp == exp && bits & ((1u128 << frac) - 1) != 0
}

/// A constant of `ty` with these bits, as an LLVM literal: `-1`, `true`, `0x3FF0000000000000` (a float, written as
/// the double of its value), `0xH3C00` (a half), `<i32 1, i32 2>`, `zeroinitializer`.
/// The bits of lane `i` (of `w` bits) of a constant's `bits` ([`FnWriter::constant`]: a vector wider than 128 bits has
/// its low 128 bits there, which repeat)
fn lane_bits(bits: u128, i: u32, w: u32) -> u128 {
    let mask = if w >= 128 { u128::MAX } else { (1u128 << w) - 1 };
    (bits >> ((i * w) % 128)) & mask
}

fn literal(ty: Type, bits: u128) -> String {
    match ty {
        Type::Vec(n, e) => {
            if bits == 0 {
                return "zeroinitializer".into();
            }
            let et = e.scalar();
            let w = et.bits();
            let lanes: Vec<String> = (0..u32::from(n))
                .map(|i| format!("{} {}", llvm_type(et), literal(et, lane_bits(bits, i, w))))
                .collect();
            format!("<{}>", lanes.join(", "))
        }
        Type::I1 => if bits & 1 == 1 { "true" } else { "false" }.into(),
        Type::F16 => format!("0xH{:04X}", bits as u16),
        Type::F32 => format!("0x{:016X}", f64::from(f32::from_bits(bits as u32)).to_bits()),
        Type::F64 => format!("0x{:016X}", bits as u64),
        _ => {
            // (as a signed number of its width: LLVM reads a literal as that)
            let w = ty.bits();
            let signed = if w == 128 { bits as i128 } else { ((bits << (128 - w)) as i128) >> (128 - w) };
            signed.to_string()
        }
    }
}

/// A join may read a register on only one way out, yet make every call on the way in copy it back. Compare those
/// reloads alone to *all* its reads and writes in place, both in the code and weighted by the guest profile.
fn sparse_registers(f: &Function, sync: &sync::Sync, counts: &profile::Function) -> u128 {
    let mut args = [(0i64, 0i128); 8];
    let mut vectors = [(0i64, 0i128); 32];
    let mut indirect = false;
    for (_, b) in f.blocks() {
        let n = if b.guest_start { counts.blocks.get(&b.pc).copied().unwrap_or(0) } else { 0 };
        let mut add = |loc: Loc, delta: i64| {
            let (code, run) = match loc {
                Loc::X(i @ 0..=7) => &mut args[usize::from(i)],
                Loc::V(i) => &mut vectors[usize::from(i)],
                _ => return,
            };
            *code += delta;
            *run += i128::from(delta) * i128::from(n);
        };
        for &v in &b.insts {
            match f.inst(v).op {
                Op::Get(loc) | Op::Set(loc, _) => add(loc, -1),
                ref op if op.exposes_state() => {
                    indirect |= matches!(op, Op::CallIndirect { .. });
                    for &loc in &sync.around[&v].1 {
                        add(loc, 1);
                    }
                }
                _ => {}
            }
        }
    }
    // V8-V15 keep their slots across calls. A BLR need not reload X8 or V16-V31 (sync::indirect).
    let end = if indirect { 8 } else { 32 };
    let candidates = (0..8).map(Loc::X).zip(args).chain((0..end).map(Loc::V).zip(vectors));
    candidates.filter(|(_, (code, run))| *code > 0 && *run > 0).fold(0, |mask, (loc, _)| mask | loc.bit())
        & !sync::own()
}

/// One function's text.
struct FnWriter<'m, 'f> {
    m: &'m mut Module,
    f: &'f Function,
    out: String,
    tmp: u32,
    used: BTreeSet<Loc>,
    /// Those of them that live in the context alone.
    in_ctx: BTreeSet<Loc>,
    /// The values it has come to and not written ([`Self::noted`]): the value one is, or its bits.
    same: HashMap<Value, Value>,
    constants: HashMap<Value, u128>,
    /// The guest addresses written with their host address beside them, `%v<n>.frame` ([`Self::frame_roots`]).
    frames: HashSet<Value>,
    /// What it syncs where (sync.rs).
    sync: sync::Sync,
    /// The stores it leaves out (sync.rs).
    saves: BTreeSet<Value>,
    /// The block being written (its exits spill what is dirty at its end).
    cur: usize,
    sites: u32,
    /// The blocks the edges that need code of their own go through: their label and their edge.
    trampolines: Vec<(String, Edge)>,
    /// The same by edge (a switch's cases to one block share theirs).
    trampoline_of: HashMap<Edge, String>,
    /// The label of the LLVM block being written (a phi names its predecessors by it).
    at: String,
    /// What a profile says of its runs.
    runs: Runs<'f>,
    /// Its counters, when the module is instrumented.
    counters: Vec<(profile::Counter, u32)>,
    /// With [`Options::watch_stores`]: the guest stores written so far in each guest block (by its address).
    stores: BTreeMap<u64, u32>,
}

impl<'m, 'f> FnWriter<'m, 'f> {
    fn new(m: &'m mut Module, f: &'f Function, runs: Runs<'f>) -> FnWriter<'m, 'f> {
        let mut used = BTreeSet::new();
        for (_, b) in f.blocks() {
            for &v in &b.insts {
                match f.inst(v).op {
                    Op::Get(loc) | Op::Set(loc, _) => {
                        used.insert(loc);
                    }
                    _ => {}
                }
            }
        }
        let sync = sync::sync(f, m.opts.callee_saved, m.opts.slim.sync, m.summaries.as_deref());
        let saves = m.summaries.as_deref().map(|sums| sync::saves(f, sums)).unwrap_or_default();
        // (one the host or a callee reads after a guest call may be no instruction's, and in a block no way leads to, which
        // is written too, one that no reload names)
        let around = sync.around.values().flat_map(|(spill, back)| [spill, back]);
        let stored = sync.exit.iter().chain(&sync.after).chain(sync.edges.values());
        used.extend([&sync.entry].into_iter().chain(around).chain(stored).flatten().copied());
        // (a function that never ran is to be small and quick to compile: what the context may hold
        // at any time lives there alone, with no copies at the entry, the calls and the exits. Not [`sync::own`]'s, which
        // it may not hold over a call, nor the flags, which it holds as bytes; nor in a setjmp owner, run twice)
        let setjmp = |&v: &Value| matches!(f.inst(v).op, Op::SetjmpCall { .. });
        let candidates = if runs.cold && m.opts.slim.sync {
            !sync::own()
        } else if m.opts.slim.sparse_registers
            && sync.around.len() >= 2
            && let Some(counts) = runs.counts
        {
            let sparse = sparse_registers(f, &sync, counts);
            if m.small_hot(f) {
                // Both banks of arguments can live in the context. Keep the saved and scratch registers' rules.
                (0..8).fold(sparse, |mask, i| mask | Loc::X(i).bit() | Loc::V(i).bit())
            } else {
                sparse
            }
        } else {
            0
        };
        let direct = candidates != 0 && !f.blocks().any(|(_, b)| b.insts.iter().any(setjmp));
        let direct = |l: &Loc| direct && l.bit() & candidates != 0 && l.ty() != Type::I1;
        let in_ctx = used.iter().copied().filter(direct).collect();
        FnWriter {
            m,
            f,
            in_ctx,
            same: HashMap::new(),
            constants: HashMap::new(),
            frames: HashSet::new(),
            out: String::new(),
            tmp: 0,
            used,
            sync,
            saves,
            cur: 0,
            sites: 0,
            trampolines: Vec::new(),
            trampoline_of: HashMap::new(),
            at: "entry".into(),
            runs,
            counters: Vec::new(),
            stores: BTreeMap::new(),
        }
    }

    fn temp(&mut self) -> String {
        self.tmp += 1;
        format!("%t{}", self.tmp)
    }

    /// A new block label's name (without the `%`).
    fn fresh_label(&mut self) -> String {
        self.tmp += 1;
        format!("t{}", self.tmp)
    }

    fn line(&mut self, text: impl AsRef<str>) {
        self.out.push_str("  ");
        self.out.push_str(text.as_ref());
        self.out.push('\n');
    }

    fn label(&mut self, name: &str) {
        let _ = writeln!(self.out, "{name}:");
        self.at = name.to_string();
    }

    fn ty(&self, v: Value) -> Type {
        self.f.ty(v).expect("a value")
    }

    /// `v` as an operand: a constant's literal, a helper's parameter's name, else its own name.
    fn val(&self, v: Value) -> String {
        let v = self.same.get(&v).copied().unwrap_or(v);
        if let Op::Param { index, .. } = self.f.inst(v).op {
            return format!("%p{index}");
        }
        match self.constant(v) {
            Some(bits) => literal(self.ty(v), bits),
            None => format!("%v{}", v.0),
        }
    }

    /// The bits of `v` when it is a constant ([`Self::noted`]).
    fn constant(&self, v: Value) -> Option<u128> {
        self.constants.get(self.same.get(&v).unwrap_or(&v)).copied()
    }

    /// Whether the op `v` is not written, which it notes: a constant, or a bitcast, splat or sum of them, is a literal
    /// where it is used (not a float NaN: LLVM's float literals are written as doubles, which keep no NaN's payload); and
    /// what 0 is added, or-ed or xor-ed to is that value (a MOV, an address without an offset). LLVM leaves the sums and
    /// the latter in the code at -O0. (A value is used only after its op, in its own block: each use finds the note.)
    /// A vector wider than 128 bits (a splat's: `<4 x i64>` of SQRDMULH's rounding) has its low 128 bits noted, which
    /// repeat across it ([`lane_bits`]); no other constant that wide is made.
    fn noted(&mut self, v: Value) -> bool {
        let Some(ty) = self.f.ty(v) else { return false };
        let bits = match self.f.inst(v).op {
            Op::Const { value, .. } => {
                assert!(ty.bits() <= 128, "a constant of {ty:?}: wider than its 128 bits of value");
                Some(value)
            }
            Op::Bitcast(_, x) => self.constant(x),
            Op::Splat(_, x) => self.constant(x).map(|e| {
                let w = ty.elem().bits();
                (0..ty.lanes()).take_while(|i| i * w < 128).fold(0u128, |acc, i| acc | (e << (i * w)))
            }),
            Op::Bin(op @ (BinOp::Add | BinOp::Or | BinOp::Xor), a, b) => match (self.constant(a), self.constant(b)) {
                (x, y) if x == Some(0) || y == Some(0) => {
                    let one = if y == Some(0) { a } else { b };
                    self.same.insert(v, self.same.get(&one).copied().unwrap_or(one));
                    return true;
                }
                (Some(x), Some(y)) if op == BinOp::Add && !ty.is_vector() => Some(x.wrapping_add(y) & ty.mask()),
                _ => None,
            },
            _ => None,
        };
        let w = ty.elem().bits();
        let nan = |bits| ty.is_float() && (0..ty.lanes()).any(|i| is_nan_bits(w, lane_bits(bits, i, w)));
        let Some(bits) = bits.filter(|&bits| !nan(bits)) else { return false };
        self.constants.insert(v, bits);
        true
    }

    /// `v` with its type: `i64 %v3`.
    fn typed(&self, v: Value) -> String {
        format!("{} {}", llvm_type(self.ty(v)), self.val(v))
    }

    fn ctx_ptr(&mut self, offset: u64) -> String {
        let p = self.temp();
        let disp = self.m.opts.ctx_disp(offset);
        self.line(format!("{p} = getelementptr inbounds i8, ptr %c, i64 {disp}"));
        p
    }

    /// The context itself, for a function of the runtime's or the host's (C's `Ctx *`): the function's own pointer is
    /// [`Options::ctx_bias`] bytes past it, and goes as it is to lifted functions alone (and to the site probes, which
    /// call them). Made at each use: LLVM keeps one where that is cheaper.
    fn ctx_unbiased(&mut self) -> String {
        if self.m.opts.ctx_bias == 0 { "%c".to_string() } else { self.ctx_ptr(0) }
    }

    /// The value `addr` is at a constant from, and that constant: back through the sums with one, and what changes
    /// nothing (as [`Self::noted`] has it), eight of them at most (a longer chain of post-indexed accesses is followed
    /// no further). None: past 32 bits. By the ops alone, so that it says the same before they are written and after.
    fn base_offset(&self, mut addr: Value) -> Option<(Value, i32)> {
        let constant =
            |v: Value| if let Op::Const { value, .. } = self.f.inst(v).op { Some(value as i64) } else { None };
        let mut offset = 0i64;
        for _ in 0..8 {
            let Op::Bin(op, a, b) = self.f.inst(addr).op else { break };
            (addr, offset) = match (op, constant(a), constant(b)) {
                (BinOp::Add, _, Some(n)) => (a, offset.wrapping_add(n)),
                (BinOp::Add, Some(n), _) => (b, offset.wrapping_add(n)),
                (BinOp::Sub, _, Some(n)) => (a, offset.wrapping_sub(n)),
                (BinOp::Or | BinOp::Xor, _, Some(0)) => (a, offset),
                (BinOp::Or | BinOp::Xor, Some(0), _) => (b, offset),
                _ => break,
            };
        }
        Some((addr, i32::try_from(offset).ok()?))
    }

    /// With [`Options::compact`], the values of `block` whose host address is worked out once, for the accesses at
    /// constants from it: one that two accesses or more use, and SP for any.
    fn frame_roots(&self, block: &mir::Block) -> HashSet<Value> {
        if !self.m.opts.compact() || self.f.as_written {
            return HashSet::new();
        }
        let mut uses: HashMap<Value, u32> = HashMap::new();
        for &v in &block.insts {
            let addr = match self.f.inst(v).op {
                Op::Store { .. } if self.saves.contains(&v) => continue,
                Op::Load { addr, .. }
                | Op::Store { addr, .. }
                | Op::AtomicRmw { addr, .. }
                | Op::CmpXchg { addr, .. } => addr,
                _ => continue,
            };
            if let Some((root, _)) = self.base_offset(addr) {
                *uses.entry(root).or_default() += 1;
            }
        }
        let sp = |v: Value| matches!(self.f.inst(v).op, Op::Get(Loc::Sp));
        block.insts.iter().copied().filter(|&v| uses.get(&v).is_some_and(|&n| n >= 2 || sp(v))).collect()
    }

    /// The host address of guest address `v`, just written, beside it. (None of one that is not written, a constant or
    /// another value: [`Self::noted`].)
    fn frame(&mut self, v: Value) {
        if self.same.contains_key(&v) || self.constants.contains_key(&v) {
            return;
        }
        let (n, base) = (v.0, self.m.opts.memory_base);
        self.line(format!("%v{n}.host = add i64 %v{n}, {base}"));
        self.line(format!("%v{n}.frame = inttoptr i64 %v{n}.host to ptr"));
        self.frames.insert(v);
    }

    fn guest_ptr(&mut self, addr: Value) -> String {
        let p = self.temp();
        // A plain GEP preserves address wrap. Marks and watches keep the guest sum.
        if let Some((root, offset)) = self.base_offset(addr)
            && self.frames.contains(&root)
        {
            self.line(format!("{p} = getelementptr i8, ptr %v{}.frame, i64 {offset}", root.0));
            return p;
        }
        let a = self.val(addr);
        self.line(format!("{p} = getelementptr i8, ptr %mem, i64 {a}"));
        p
    }

    fn write(mut self) -> String {
        let name = self.f.name();
        // (made for hot-cold splitting, a setjmp owner noinline: split_cold)
        let setjmp = self.m.split.is_some()
            && self
                .f
                .blocks()
                .any(|(_, b)| b.insts.iter().any(|&v| matches!(self.f.inst(v).op, Op::SetjmpCall { .. })));
        let group = if !self.runs.cold {
            "#0"
        } else if self.f.as_written && self.m.opts.compact() {
            // (#1 is then for size, which LLVM refuses beside optnone)
            "#0 cold"
        } else {
            "#1"
        };
        let attrs = if setjmp { format!("{group} #4") } else { group.to_string() };
        let size = if self.m.small_hot(self.f) { " optsize" } else { "" };
        let as_written = if self.f.as_written { " noinline optnone" } else { "" };
        let prof = match self.runs.counts {
            Some(c) => format!(" !prof {}", self.m.node(format!("!{{!\"function_entry_count\", i64 {}}}", c.entries))),
            None => String::new(),
        };
        let linkage = if self.f.pieces.as_ref().is_some_and(|p| p.index > 0) { "internal " } else { "" };
        let _ = writeln!(
            self.out,
            "define {linkage}void @{name}(ptr noalias nocapture %c){size} {attrs}{as_written}{prof} {{"
        );
        self.label("entry");
        for loc in self.used.difference(&self.in_ctx).copied().collect::<Vec<_>>() {
            self.line(format!("{} = alloca {}", loc_name(loc), llvm_type(loc.ty())));
        }
        // (an LDXP's two halves, which the runtime writes)
        if self.f.blocks().any(|(_, b)| b.insts.iter().any(|&v| matches!(self.f.inst(v).op, Op::Ldxp { .. }))) {
            self.line("%x.lo = alloca i64");
            self.line("%x.hi = alloca i64");
        }
        // (guest memory's window, named once: LLVM folds it back to the constant)
        let base = self.m.opts.memory_base;
        self.line(format!("%mem = inttoptr i64 {base} to ptr"));
        let entry = self.sync.entry.clone();
        self.reload(&entry);
        if self.f.entries.is_empty() {
            self.line(format!("br label %b{}", self.f.start.0));
        } else {
            // (a piece entered by another: the entry block it names)
            let p = self.ctx_ptr(ctx::PIECE);
            let k = self.temp();
            self.line(format!("{k} = load i32, ptr {p}, align 4"));
            let arms: String =
                self.f.entries.iter().enumerate().map(|(i, b)| format!(" i32 {i}, label %b{}", b.0)).collect();
            self.line(format!("switch i32 {k}, label %b{} [{arms} ]", self.f.start.0));
        }
        for (id, block) in self.f.blocks() {
            self.cur = id.0 as usize;
            self.label(&format!("b{}", id.0));
            if block.guest_start {
                self.count(profile::Counter::Block(block.pc), None);
            }
            let roots = self.frame_roots(block);
            for &v in &block.insts {
                self.inst(v);
                if roots.contains(&v) {
                    self.frame(v);
                }
                // Even in an optnone function, instruction selection can reuse an earlier float
                // result in the same block. Start a new block after a possible change to MXCSR.
                if self.f.as_written {
                    let op = &self.f.inst(v).op;
                    if op.exposes_state() || matches!(op, Op::HostCall { .. }) {
                        let next = self.fresh_label();
                        self.line(format!("br label %{next}"));
                        self.label(&next);
                    }
                }
            }
            let term = block.term.clone().expect("a verified function");
            self.term(&term);
            self.trampoline_of.clear();
            for (label, edge) in std::mem::take(&mut self.trampolines) {
                self.label(&label);
                self.edge_code(edge);
            }
        }
        self.out.push_str("}\n\n");
        if self.m.unit.is_some() && !self.f.wrapper {
            let counters = std::mem::take(&mut self.counters);
            // (the pieces of a split function count as the function: their counters one list)
            match self.m.counted.last_mut() {
                Some(last) if self.f.pieces.is_some() && last.entry == self.f.entry => last.counters.extend(counters),
                _ => self.m.counted.push(profile::Counted { entry: self.f.entry, hash: self.runs.hash, counters }),
            }
        }
        self.out
    }

    /// A helper's definition: its parameters `%p0` on, its body, and the return of its result.
    fn write_helper(mut self, h: &mir::Helper) -> String {
        let params: Vec<String> =
            h.params.iter().enumerate().map(|(i, &t)| format!("{} %p{i}", llvm_type(t))).collect();
        let reads = h.body.blocks().any(|(_, b)| b.insts.iter().any(|&v| matches!(h.body.inst(v).op, Op::Lookup(..))));
        let attrs = if reads { "#3" } else { "#2" };
        let ret = llvm_type(h.ret());
        let cc = self.m.helper_cc();
        let name = format!("{}{}", h.name, self.m.own);
        let _ = writeln!(self.out, "define internal {cc}{ret} @{name}({}) {attrs} {{", params.join(", "));
        self.label("entry");
        for &v in &self.f.block(self.f.start).insts {
            self.inst(v);
        }
        let r = self.val(h.result);
        self.line(format!("ret {ret} {r}"));
        self.out.push_str("}\n\n");
        self.out
    }

    /// Where `loc` lives inside the function: its slot, or its place in the context, and the access's alignment there.
    fn place(&mut self, loc: Loc) -> (String, &'static str) {
        if self.in_ctx.contains(&loc) { (self.ctx_ptr(loc_offset(loc)), ", align 8") } else { (loc_name(loc), "") }
    }

    /// The context's values of `locs` into their slots (at entry and after a call).
    fn reload(&mut self, locs: &[Loc]) {
        for &loc in locs {
            if self.in_ctx.contains(&loc) {
                continue;
            }
            let p = self.ctx_ptr(loc_offset(loc));
            let t = self.temp();
            match loc.ty() {
                Type::I1 => {
                    let b = self.temp();
                    self.line(format!("{b} = load i8, ptr {p}, align 1"));
                    self.line(format!("{t} = icmp ne i8 {b}, 0"));
                }
                ty => self.line(format!("{t} = load {0}, ptr {p}, align 8", llvm_type(ty))),
            }
            self.line(format!("store {} {t}, ptr {}", llvm_type(loc.ty()), loc_name(loc)));
        }
    }

    /// The slots of `locs` back into the context (before a call or an exit).
    fn spill(&mut self, locs: &[Loc]) {
        for &loc in locs {
            if self.in_ctx.contains(&loc) {
                continue;
            }
            let t = self.temp();
            self.line(format!("{t} = load {}, ptr {}", llvm_type(loc.ty()), loc_name(loc)));
            let p = self.ctx_ptr(loc_offset(loc));
            match loc.ty() {
                Type::I1 => {
                    let b = self.temp();
                    self.line(format!("{b} = zext i1 {t} to i8"));
                    self.line(format!("store i8 {b}, ptr {p}, align 1"));
                }
                ty => self.line(format!("store {} {t}, ptr {p}, align 8", llvm_type(ty))),
            }
        }
    }

    /// What is spilled before and reloaded after the call or SVC `v`.
    fn around(&self, v: Value) -> (Vec<Loc>, Vec<Loc>) {
        self.sync.around.get(&v).cloned().expect("every call and SVC is synced")
    }

    /// The current block's dirty slots into the context: the state leaves the function here.
    fn spill_exit(&mut self) {
        let locs = self.sync.exit[self.cur].clone();
        self.spill(&locs);
    }

    /// In an instrumented module, a counter for `what` (a block's entries, or by `cond` a branch's taken edge).
    fn count(&mut self, what: profile::Counter, cond: Option<&str>) {
        if self.m.unit.is_none() || self.f.wrapper {
            return;
        }
        let i = self.m.counters;
        self.m.counters += 1;
        self.counters.push((what, i));
        let (p, old, new) = (self.temp(), self.temp(), self.temp());
        self.line(format!("{p} = getelementptr inbounds i64, ptr @lsp.counts, i64 {i}"));
        self.line(format!("{old} = load i64, ptr {p}, align 8"));
        let step = match cond {
            Some(c) => {
                let z = self.temp();
                self.line(format!("{z} = zext i1 {c} to i64"));
                z
            }
            None => "1".to_string(),
        };
        self.line(format!("{new} = add i64 {old}, {step}"));
        self.line(format!("store i64 {new}, ptr {p}, align 8"));
    }

    /// A conditional branch's weights from the profile (its block's entries, its taken count), as `, !prof !N`; `then`
    /// is the taken edge.
    fn weights(&mut self, pc: u64, then: Edge, otherwise: Edge) -> String {
        let Some(c) = self.runs.counts else { return String::new() };
        let Some(&n) = c.blocks.get(&pc) else { return String::new() };
        // (made for hot-cold splitting ([`Module::split_cold`]): `guard`, the weights kept from marking a block that ran
        // cold, in every function of the module; `split`, the new zero weights too, unless the function is left out)
        let guard = self.m.split.is_some();
        let split = self.m.split.as_ref().is_some_and(|skip| !skip.contains(&self.f.entry));
        // (the first block of a split function's piece: passes::split makes it at the function's entry address, so the
        // profile's counts there are the entry block's, not its own. Made for hot-cold splitting, its branch has no
        // weights at all: any of them could be 0 for a side that ran)
        if guard && self.piece_start(BlockId(self.cur as u32)) {
            return String::new();
        }
        // (a branch never taken has no taken count in a profile; made for hot-cold splitting it is weighted 0 to n)
        let t = match c.taken.get(&pc) {
            Some(&t) => t,
            None if split && n > 0 => 0,
            None => return String::new(),
        };
        // (taken at most the block's entries, as a profile read says, profile::Function::clamp_taken: a profile made in
        // code may not be)
        let t = t.min(n);
        let not = n - t;
        // (LLVM's weights are 32 bits: both scaled alike to fit, their sum, n, too)
        let scale = (n.max(1) >> 31) + 1;
        let (mut tw, mut nw) = (t / scale, not / scale);
        if guard {
            // (hot-cold splitting takes the block behind an edge of probability 2^-31 or less for cold
            // (build_compile::hotsplit). That is only right where the block never ran: a side that was taken, or that
            // goes to a block that ran through another edge (a join), is weighted at least 1, and the other side kept to
            // 2^30 times it, so that its probability stays above the cutoff after LLVM's rounding. In a function left
            // out too: its weights without the switch can be (n, 0) into a join)
            // (a piece's first block: its counts are not its own, so it is taken to have run)
            let ran = |e: Edge| match e.to {
                Dest::Block(b) => self.piece_start(b) || c.blocks.get(&self.f.block(b).pc).is_some_and(|&k| k > 0),
                _ => false,
            };
            if t > 0 || ran(then) {
                tw = tw.max(1);
                nw = nw.min(tw << 30);
            }
            if not > 0 || ran(otherwise) {
                nw = nw.max(1);
                tw = tw.min(nw << 30);
            }
        }
        let node = self.m.node(format!("!{{!\"branch_weights\", i32 {tw}, i32 {nw}}}"));
        format!(", !prof {node}")
    }

    /// Whether `b` is the first block of a split function's piece, which passes::split makes at the function's entry
    /// address whatever block it holds (a piece's first block is the entry's only in the piece that holds the entry).
    fn piece_start(&self, b: BlockId) -> bool {
        self.f.pieces.as_ref().is_some_and(|p| p.index > 0) && b == self.f.start
    }

    fn call_guest(&mut self, target: u64) {
        self.m.called.insert(target);
        self.line(format!("call void @f_{target:08x}(ptr %c)"));
    }

    /// A call of the overloaded intrinsic `llvm.<name>.<mangled types>` returning `ret`, declared once; `args` are
    /// (type, operand) pairs.
    fn call_intrinsic(&mut self, dst: &str, name: &str, ret: Type, overloads: &[Type], args: &[(String, String)]) {
        let mut full = format!("@llvm.{name}");
        for t in overloads {
            full.push('.');
            full.push_str(&mangle(*t));
        }
        let params: Vec<&str> = args.iter().map(|(t, _)| t.as_str()).collect();
        let r = llvm_type(ret);
        self.m.intrinsics.insert(format!("declare {r} {full}({})", params.join(", ")));
        let operands: Vec<String> = args.iter().map(|(t, v)| format!("{t} {v}")).collect();
        self.line(format!("{dst} = call {r} {full}({})", operands.join(", ")));
    }

    /// `v` as an intrinsic's argument: its type and its operand.
    fn arg(&self, v: Value) -> (String, String) {
        (llvm_type(self.ty(v)), self.val(v))
    }

    /// `dst`: `x`, of type `t`, through an empty `asm` in a vector register (an SSE one, or arm64's class `w`): the same
    /// bits, which LLVM does not look into. `memory`: what it is told the `asm` touches.
    fn hide(&mut self, dst: &str, t: &str, x: &str, memory: &str) {
        let reg = if ASM_ARCH == "x86_64" { "=x,0" } else { "=w,0" };
        self.line(format!("{dst} = call {t} asm \"\", \"{reg}\"({t} {x}) nounwind willreturn memory({memory})"));
    }

    /// `x` typed and [hidden](Self::hide) from LLVM: a single or double float, or a vector of them (a 64-bit one goes
    /// through a double), else as it is ([`Self::fenced`]).
    fn opaque(&mut self, x: Value) -> String {
        let ty = self.ty(x);
        if !matches!(ty.elem(), Type::F32 | Type::F64) || ty.bits() > 128 {
            return self.typed(x);
        }
        let t = llvm_type(ty);
        let carrier = match ty.bits() {
            32 => "float",
            64 => "double",
            _ => t.as_str(),
        }
        .to_string();
        let mut v = self.val(x);
        if carrier != t {
            let b = self.temp();
            self.line(format!("{b} = bitcast {t} {v} to {carrier}"));
            v = b;
        }
        let o = self.temp();
        // (it reads memory, to LLVM, so that no value of it goes past a write of FPCR, a call that may write some: the
        // same max on the other side flushes otherwise)
        self.hide(&o, &carrier, &v, "read");
        if carrier == t {
            return format!("{t} {o}");
        }
        let back = self.temp();
        self.line(format!("{back} = bitcast {carrier} {o} to {t}"));
        format!("{t} {back}")
    }

    /// `x`, a float operand of type `ty`, behind a fence LLVM does not look through, where the host flushes it
    /// ([`Options::dynamic_denormals`]; a half never, nor what one widens to: a normal number). LLVM drops or replaces
    /// an operation without a thought for its flush: the maximum of x and x, or of x and −∞, is x to it, a conversion
    /// to double and back too (and one of a constant is made as it compiles), and a compare and the select of the same
    /// two values are one `minss`, whose result DAZ flushes.
    fn fenced(&mut self, ty: Type, x: String) -> String {
        if !self.m.opts.dynamic_denormals || ty.elem() == Type::F16 || ty.bits() > 128 {
            return x;
        }
        let fence = self.temp();
        self.call_intrinsic(&fence, "arithmetic.fence", ty, &[ty], &[(llvm_type(ty), x)]);
        fence
    }

    fn inst(&mut self, v: Value) {
        let inst = self.f.inst(v).clone();
        let dst = format!("%v{}", v.0);
        match inst.op {
            _ if self.noted(v) => {}
            Op::Const { .. } => unreachable!("an integer is noted"),
            Op::Get(loc) => {
                let (p, align) = self.place(loc);
                self.line(format!("{dst} = load {}, ptr {p}{align}", llvm_type(loc.ty())));
            }
            Op::Set(loc, x) => {
                let x = self.typed(x);
                let (p, align) = self.place(loc);
                self.line(format!("store {x}, ptr {p}{align}"));
            }
            Op::Bin(op, a, b) => {
                let intrinsic = match op {
                    BinOp::SAddSat => Some("sadd.sat"),
                    BinOp::UAddSat => Some("uadd.sat"),
                    BinOp::SSubSat => Some("ssub.sat"),
                    BinOp::USubSat => Some("usub.sat"),
                    BinOp::SMin => Some("smin"),
                    BinOp::SMax => Some("smax"),
                    BinOp::UMin => Some("umin"),
                    BinOp::UMax => Some("umax"),
                    _ => None,
                };
                if let Some(name) = intrinsic {
                    let ty = self.ty(a);
                    let args = [self.arg(a), self.arg(b)];
                    self.call_intrinsic(&dst, name, ty, &[ty], &args);
                    return;
                }
                let name = match op {
                    BinOp::Add => "add",
                    BinOp::Sub => "sub",
                    BinOp::Mul => "mul",
                    BinOp::UDiv => "udiv",
                    BinOp::SDiv => "sdiv",
                    BinOp::And => "and",
                    BinOp::Or => "or",
                    BinOp::Xor => "xor",
                    BinOp::Shl => "shl",
                    BinOp::LShr => "lshr",
                    _ => "ashr",
                };
                let (a, b) = (self.typed(a), self.val(b));
                self.line(format!("{dst} = {name} {a}, {b}"));
            }
            Op::Un(op, a) => {
                let ty = self.ty(a);
                let t = llvm_type(ty);
                let x = self.val(a);
                let (ones, zero) = if ty.is_vector() {
                    (format!("splat ({} -1)", llvm_type(ty.elem())), "zeroinitializer".to_string())
                } else {
                    ("-1".to_string(), "0".to_string())
                };
                match op {
                    UnOp::Not => self.line(format!("{dst} = xor {t} {x}, {ones}")),
                    UnOp::Neg => self.line(format!("{dst} = sub {t} {zero}, {x}")),
                    UnOp::Ctlz => {
                        let args = [self.arg(a), ("i1".to_string(), "false".to_string())];
                        self.call_intrinsic(&dst, "ctlz", ty, &[ty], &args);
                    }
                    UnOp::Ctpop | UnOp::BitReverse | UnOp::ByteSwap => {
                        let name = match op {
                            UnOp::Ctpop => "ctpop",
                            UnOp::BitReverse => "bitreverse",
                            _ => "bswap",
                        };
                        let args = [self.arg(a)];
                        self.call_intrinsic(&dst, name, ty, &[ty], &args);
                    }
                }
            }
            Op::Cmp(p, a, b) => {
                let pred = match p {
                    Pred::Eq => "eq",
                    Pred::Ne => "ne",
                    Pred::Ult => "ult",
                    Pred::Ule => "ule",
                    Pred::Ugt => "ugt",
                    Pred::Uge => "uge",
                    Pred::Slt => "slt",
                    Pred::Sle => "sle",
                    Pred::Sgt => "sgt",
                    Pred::Sge => "sge",
                };
                let (a, b) = (self.typed(a), self.val(b));
                self.line(format!("{dst} = icmp {pred} {a}, {b}"));
            }
            Op::Select(c, a, b) => {
                let (c, a, b) = (self.typed(c), self.typed(a), self.typed(b));
                self.line(format!("{dst} = select {c}, {a}, {b}"));
            }
            Op::Cast(cast, to, a) => {
                let name = match cast {
                    mir::Cast::Zext => "zext",
                    mir::Cast::Sext => "sext",
                    mir::Cast::Trunc => "trunc",
                };
                let a = self.typed(a);
                self.line(format!("{dst} = {name} {a} to {}", llvm_type(to)));
            }
            Op::Bitcast(to, a) => {
                let a = self.typed(a);
                self.line(format!("{dst} = bitcast {a} to {}", llvm_type(to)));
            }
            Op::FBin(op, a, b) => {
                let name = match op {
                    FBinOp::Add => "fadd",
                    FBinOp::Sub => "fsub",
                    FBinOp::Mul => "fmul",
                    FBinOp::Div => "fdiv",
                    FBinOp::Maximum | FBinOp::Minimum => {
                        let name = if op == FBinOp::Maximum { "maximum" } else { "minimum" };
                        let ty = self.ty(a);
                        let (x, t) = (self.val(a), llvm_type(ty));
                        // (of one value twice, two fences would be one to LLVM: the second is an empty asm)
                        let y = if self.m.opts.dynamic_denormals { self.opaque(b) } else { self.typed(b) };
                        let args = [(t.clone(), self.fenced(ty, x)), (t.clone(), y[t.len() + 1..].to_string())];
                        self.call_intrinsic(&dst, name, ty, &[ty], &args);
                        return;
                    }
                };
                let (a, b) = (self.typed(a), self.val(b));
                self.line(format!("{dst} = {name} {a}, {b}"));
            }
            Op::FUn(op, a) => {
                let name = match op {
                    FUnOp::Sqrt => "sqrt",
                    FUnOp::RoundEven => "roundeven",
                    FUnOp::Round => "round",
                    FUnOp::Floor => "floor",
                    FUnOp::Ceil => "ceil",
                    FUnOp::Trunc => "trunc",
                };
                let ty = self.ty(a);
                let args = [self.arg(a)];
                self.call_intrinsic(&dst, name, ty, &[ty], &args);
            }
            Op::Fma(a, b, c) => {
                let ty = self.ty(a);
                let args = [self.arg(a), self.arg(b), self.arg(c)];
                self.call_intrinsic(&dst, "fma", ty, &[ty], &args);
            }
            Op::FCmp(p, a, b) => {
                let pred = match p {
                    FPred::Oeq => "oeq",
                    FPred::Ogt => "ogt",
                    FPred::Oge => "oge",
                    FPred::Olt => "olt",
                    FPred::Ole => "ole",
                    FPred::Uno => "uno",
                };
                let ty = self.ty(a);
                let x = if a == b { self.val(a) } else { self.fenced(ty, self.val(a)) };
                let b = self.val(b);
                self.line(format!("{dst} = fcmp {pred} {} {x}, {b}", llvm_type(ty)));
            }
            Op::FCast(cast, to, a) => {
                let from = self.ty(a);
                let name = match cast {
                    FCast::Ext => "fpext",
                    FCast::Trunc => "fptrunc",
                    FCast::FromSigned => "sitofp",
                    FCast::FromUnsigned => "uitofp",
                    FCast::ToSigned | FCast::ToUnsigned => {
                        let name = if cast == FCast::ToSigned { "fptosi.sat" } else { "fptoui.sat" };
                        let args = [self.arg(a)];
                        self.call_intrinsic(&dst, name, to, &[to, from], &args);
                        return;
                    }
                };
                let x = if from.is_float() { self.fenced(from, self.val(a)) } else { self.val(a) };
                self.line(format!("{dst} = {name} {} {x} to {}", llvm_type(from), llvm_type(to)));
            }
            Op::Extract(a, lane) => {
                let a = self.typed(a);
                self.line(format!("{dst} = extractelement {a}, i32 {lane}"));
            }
            Op::ByteShuffle(table, indices) => {
                // LLVM recognises one shuffle if it knows nothing about either end. Across a slow path
                // it may otherwise reuse scalar indices for a different table, spilling it to the stack.
                let t = "<16 x i8>";
                let (table, indices) = (self.val(table), self.val(indices));
                let mask = self.temp();
                if self.m.opts.slim.table_indices && ASM_ARCH == "x86_64" {
                    // The empty asm returns its first input. The second keeps the mask local to this table.
                    self.line(format!(
                        "{mask} = call {t} asm \"\", \"=x,0,x\"({t} {indices}, {t} {table}) nounwind willreturn memory(none)"
                    ));
                } else {
                    self.hide(&mask, t, &indices, "none");
                }
                let mut bytes = "zeroinitializer".to_string();
                for lane in 0..16 {
                    let (at, byte, next) = (self.temp(), self.temp(), self.temp());
                    self.line(format!("{at} = extractelement {t} {mask}, i32 {lane}"));
                    self.line(format!("{byte} = extractelement {t} {table}, i8 {at}"));
                    self.line(format!("{next} = insertelement {t} {bytes}, i8 {byte}, i32 {lane}"));
                    bytes = next;
                }
                self.hide(&dst, t, &bytes, "none");
            }
            Op::Insert(a, lane, x) => {
                let (a, x) = (self.typed(a), self.typed(x));
                self.line(format!("{dst} = insertelement {a}, {x}, i32 {lane}"));
            }
            Op::Shuffle(a, b, mask) => {
                let (a, b) = (self.typed(a), self.typed(b));
                let lanes: Vec<String> = mask.iter().map(|m| format!("i32 {m}")).collect();
                let mask = format!("<{} x i32> <{}>", mask.len(), lanes.join(", "));
                self.line(format!("{dst} = shufflevector {a}, {b}, {mask}"));
            }
            Op::Splat(ty, x) => {
                let t = llvm_type(ty);
                let one = self.temp();
                let x = self.typed(x);
                self.line(format!("{one} = insertelement {t} poison, {x}, i32 0"));
                let n = ty.lanes();
                self.line(format!("{dst} = shufflevector {t} {one}, {t} poison, <{n} x i32> zeroinitializer"));
            }
            Op::Reduce(op, a) => {
                let name = match op {
                    Reduce::Add => "vector.reduce.add",
                    Reduce::Or => "vector.reduce.or",
                    Reduce::SMax => "vector.reduce.smax",
                    Reduce::SMin => "vector.reduce.smin",
                    Reduce::UMax => "vector.reduce.umax",
                    Reduce::UMin => "vector.reduce.umin",
                };
                let ty = self.ty(a);
                let args = [self.arg(a)];
                self.call_intrinsic(&dst, name, ty.elem(), &[ty], &args);
            }
            Op::Lookup(table, index) => {
                self.m.tables.insert(table);
                let i = if self.ty(index) == Type::I64 {
                    self.val(index)
                } else {
                    let t = self.temp();
                    let x = self.typed(index);
                    self.line(format!("{t} = zext {x} to i64"));
                    t
                };
                let p = self.temp();
                let n = table.entries();
                let (e, align) = if table.elem() == Type::I8 { ("i8", 1) } else { ("i32", 4) };
                self.line(format!(
                    "{p} = getelementptr inbounds [{n} x {e}], ptr {}, i64 0, i64 {i}",
                    table_name(table)
                ));
                self.line(format!("{dst} = load {e}, ptr {p}, align {align}"));
            }
            Op::Load { ty, addr, order } => {
                let p = self.guest_ptr(addr);
                let t = llvm_type(ty);
                match order {
                    None => self.line(format!("{dst} = load {t}, ptr {p}, align 1")),
                    Some(o) => {
                        let align = ty.bits() / 8;
                        self.line(format!("{dst} = load atomic {t}, ptr {p} {}, align {align}", order_name(o)));
                    }
                }
            }
            Op::Store { .. } if self.saves.contains(&v) => {}
            Op::Store { addr, value, order, space } => {
                let p = self.guest_ptr(addr);
                let x = self.typed(value);
                match order {
                    None => self.line(format!("store {x}, ptr {p}, align 1")),
                    Some(o) => {
                        let align = self.ty(value).bits() / 8;
                        self.line(format!("store atomic {x}, ptr {p} {}, align {align}", order_name(o)));
                    }
                }
                if self.m.opts.watch_stores && space == Space::Guest {
                    self.watch(addr, value);
                }
            }
            Op::Mark { addr, bytes } => self.mark(addr, bytes),
            Op::AtomicRmw { op, addr, value, order } => {
                let name = rmw_name(op);
                let p = self.guest_ptr(addr);
                let align = self.ty(value).bits() / 8;
                let x = self.typed(value);
                self.line(format!("{dst} = atomicrmw {name} ptr {p}, {x} {}, align {align}", order_name(order)));
            }
            Op::CmpXchg { addr, expected, new } => {
                let p = self.guest_ptr(addr);
                let ty = self.ty(expected);
                let pair = self.temp();
                let (e, n) = (self.typed(expected), self.typed(new));
                let align = ty.bits() / 8;
                self.line(format!("{pair} = cmpxchg ptr {p}, {e}, {n} seq_cst seq_cst, align {align}"));
                self.line(format!("{dst} = extractvalue {{ {}, i1 }} {pair}, 0", llvm_type(ty)));
            }
            Op::Fence => self.line("fence seq_cst"),
            Op::Ldxr { addr, bytes } => {
                self.m.runtime.insert("recomp_ldxr");
                let a = self.val(addr);
                let c = self.ctx_unbiased();
                self.line(format!("{dst} = call i64 @recomp_ldxr(ptr {c}, i64 {a}, i32 {bytes})"));
            }
            Op::Stxr { addr, bytes, value } => {
                self.m.runtime.insert("recomp_stxr");
                let (a, x) = (self.val(addr), self.val(value));
                let c = self.ctx_unbiased();
                self.line(format!("{dst} = call i32 @recomp_stxr(ptr {c}, i64 {a}, i32 {bytes}, i64 {x})"));
            }
            Op::Ldxp { addr, bytes } => {
                self.m.runtime.insert("recomp_ldxp");
                let a = self.val(addr);
                let c = self.ctx_unbiased();
                self.line(format!("call void @recomp_ldxp(ptr {c}, i64 {a}, i32 {bytes}, ptr %x.lo, ptr %x.hi)"));
                let (lo, hi) = (self.temp(), self.temp());
                self.line(format!("{lo} = load i64, ptr %x.lo"));
                self.line(format!("{hi} = load i64, ptr %x.hi"));
                let (wl, wh, sh) = (self.temp(), self.temp(), self.temp());
                self.line(format!("{wl} = zext i64 {lo} to i128"));
                self.line(format!("{wh} = zext i64 {hi} to i128"));
                self.line(format!("{sh} = shl i128 {wh}, 64"));
                self.line(format!("{dst} = or i128 {sh}, {wl}"));
            }
            Op::Stxp { addr, bytes, lo, hi } => {
                self.m.runtime.insert("recomp_stxp");
                let (a, l, h) = (self.val(addr), self.val(lo), self.val(hi));
                let c = self.ctx_unbiased();
                self.line(format!("{dst} = call i32 @recomp_stxp(ptr {c}, i64 {a}, i32 {bytes}, i64 {l}, i64 {h})"));
            }
            Op::Clrex => {
                self.m.runtime.insert("recomp_clrex");
                let c = self.ctx_unbiased();
                self.line(format!("call void @recomp_clrex(ptr {c})"));
            }
            Op::Counter => {
                self.m.runtime.insert("recomp_cntpct");
                let c = self.ctx_unbiased();
                self.line(format!("{dst} = call i64 @recomp_cntpct(ptr {c})"));
            }
            Op::Call { target } => {
                let (spill, reload) = self.around(v);
                self.spill(&spill);
                self.call_guest(target);
                self.reload(&reload);
            }
            Op::SetjmpCall { target, rets } => {
                // (host/hos_setjmp.c: the slot pushed, a host setjmp on it; a guest longjmp to one of the owner's
                // setjmp return addresses comes back with 1, and the owner's code runs from there)
                let (spill, reload) = self.around(v);
                self.spill(&spill);
                for name in ["recomp_sj_push", "recomp_sj_setjmp", "recomp_sj_target", "recomp_sj_pop", "a64_icall"] {
                    self.m.runtime.insert(name);
                }
                let (slot, jumped, first) = (self.temp(), self.temp(), self.temp());
                let (call, resume, join) = (self.fresh_label(), self.fresh_label(), self.fresh_label());
                let c = self.ctx_unbiased();
                self.line(format!(
                    "{slot} = call ptr @recomp_sj_push(ptr {c}, i64 {}, i64 {}, i64 {}, i64 {})",
                    rets[0], rets[1], rets[2], rets[3]
                ));
                self.line(format!("{jumped} = call i32 @recomp_sj_setjmp(ptr {slot}) returns_twice"));
                self.line(format!("{first} = icmp eq i32 {jumped}, 0"));
                self.line(format!("br i1 {first}, label %{call}, label %{resume}"));
                self.label(&call);
                self.call_guest(target);
                self.line(format!("br label %{join}"));
                self.label(&resume);
                let at = self.temp();
                self.line(format!("{at} = call i64 @recomp_sj_target(ptr {slot})"));
                let c = self.ctx_unbiased();
                self.line(format!("call void @a64_icall(ptr {c}, i64 {at})"));
                self.line(format!("br label %{join}"));
                self.label(&join);
                self.line(format!("call void @recomp_sj_pop(ptr {slot})"));
                self.reload(&reload);
            }
            Op::CallIndirect { target, usual } => {
                let (spill, reload) = self.around(v);
                self.spill(&spill);
                let t = self.val(target);
                match usual {
                    Some(u) => {
                        let hit = self.temp();
                        let (direct, indirect, join) = (self.fresh_label(), self.fresh_label(), self.fresh_label());
                        let (direct, indirect, join) = (direct.as_str(), indirect.as_str(), join.as_str());
                        self.line(format!("{hit} = icmp eq i64 {t}, {}", u.address));
                        self.line(format!("br i1 {hit}, label %{direct}, label %{indirect}, !prof !0"));
                        self.label(direct);
                        self.call_guest(u.callee);
                        self.line(format!("br label %{join}"));
                        self.label(indirect);
                        self.site_call(&t, "a64_icall_site");
                        self.line(format!("br label %{join}"));
                        self.label(join);
                    }
                    None => self.site_call(&t, "a64_icall_site"),
                }
                self.reload(&reload);
            }
            Op::Param { .. } => {} // (named by the helper's definition)
            Op::FClass(class, a) => {
                let ty = self.ty(a);
                let mask = match class {
                    FClass::Subnormal => FPCLASS_SUBNORMAL,
                    FClass::NanOrSubnormal => FPCLASS_SUBNORMAL | FPCLASS_NAN,
                };
                let args = [self.arg(a), ("i32".to_string(), mask.to_string())];
                self.call_intrinsic(&dst, "is.fpclass", ty.with_elem(Type::I1), &[ty], &args);
            }
            Op::Checked { fast, slow, helper, args } => {
                let f: &Function = self.f;
                let h = f.helper(helper);
                let ty = llvm_type(self.ty(v));
                let cond = self.val(slow);
                let (call, join) = (self.temp(), self.temp());
                let (call, join) = (format!("h{}", &call[2..]), format!("j{}", &join[2..]));
                self.count_check("@lifter_fast_checks");
                let from = self.at.clone();
                let unlikely = self.m.unlikely();
                self.line(format!("br i1 {cond}, label %{call}, label %{join}, !prof {unlikely}"));
                self.label(&call);
                self.count_check("@lifter_slow_checks");
                let args: Vec<String> = args.iter().map(|&a| self.typed(a)).collect();
                let r = self.temp();
                let cc = self.m.helper_cc();
                let name = format!("{}{}", h.name, self.m.own);
                self.line(format!("{r} = call {cc}{ty} @{name}({})", args.join(", ")));
                self.line(format!("br label %{join}"));
                self.label(&join);
                let fast = self.val(fast);
                self.line(format!("{dst} = phi {ty} [ {fast}, %{from} ], [ {r}, %{call} ]"));
            }
            Op::Svc { imm } => {
                let (spill, reload) = self.around(v);
                self.spill(&spill);
                self.m.runtime.insert("a64_svc");
                let c = self.ctx_unbiased();
                self.line(format!("call void @a64_svc(ptr {c}, i32 {imm})"));
                self.reload(&reload);
            }
            Op::HostLoad { global, ty } => {
                let t = llvm_type(ty);
                self.m.host_global(&global, &t);
                let p = self.global_ptr(&global);
                let p = self.element_ptr(&global, &t, p);
                self.line(format!("{dst} = load volatile {t}, ptr {p}, align {}", ty.bits() / 8));
            }
            Op::HostStore { global, value } => {
                let ty = self.ty(value);
                self.m.host_global(&global, &llvm_type(ty));
                let p = self.global_ptr(&global);
                let p = self.element_ptr(&global, &llvm_type(ty), p);
                let x = self.typed(value);
                self.line(format!("store volatile {x}, ptr {p}, align {}", ty.bits() / 8));
            }
            Op::HostAtomicLoad { global, ty, order } => {
                let t = llvm_type(ty);
                self.m.host_global(&global, &t);
                let p = self.global_ptr(&global);
                let p = self.element_ptr(&global, &t, p);
                let o = order_name(order);
                self.line(format!("{dst} = load atomic volatile {t}, ptr {p} {o}, align {}", ty.bits() / 8));
            }
            Op::HostRmw { global, op, value, order } => {
                let ty = self.ty(value);
                self.m.host_global(&global, &llvm_type(ty));
                let p = self.global_ptr(&global);
                let p = self.element_ptr(&global, &llvm_type(ty), p);
                let x = self.typed(value);
                let (name, o) = (rmw_name(op), order_name(order));
                self.line(format!("{dst} = atomicrmw volatile {name} ptr {p}, {x} {o}, align {}", ty.bits() / 8));
            }
            Op::HostCall { callee, args, ret } => {
                let with_state = args.iter().any(HostArg::gives_state);
                let around = with_state.then(|| self.around(v));
                if let Some((spill, _)) = &around {
                    self.spill(spill);
                }
                self.host_call(&dst, &callee, &args, ret);
                if let Some((_, reload)) = &around {
                    self.reload(reload);
                }
            }
        }
    }

    /// A pointer to the host global `g`: the global itself, or this thread's copy of a thread-local one, asked anew
    /// at each access from an accessor LLVM cannot see into (`@tls.<symbol>`, weak: any unit's copy may be the one
    /// linked). `llvm.threadlocal.address` is a pure function of its global to LLVM, which may reuse one address across
    /// a call; a guest thread's fiber can resume on another host thread across a call, with another copy.
    /// A pointer to the element of `g` it names (of LLVM type `ty`), from the global's pointer `p`: `p` itself for a
    /// global that is no array's element.
    fn element_ptr(&mut self, g: &Global, ty: &str, p: String) -> String {
        let Some(i) = g.index else { return p };
        let q = self.temp();
        // (not inbounds: the array is declared of no size)
        self.line(format!("{q} = getelementptr {ty}, ptr {p}, i64 {i}"));
        q
    }

    fn global_ptr(&mut self, g: &Global) -> String {
        if !g.thread_local {
            return format!("@{}", g.symbol);
        }
        self.m.intrinsics.insert("declare ptr @llvm.threadlocal.address.p0(ptr)".into());
        let sym = &g.symbol;
        self.m.intrinsics.insert(format!(
            "define weak hidden ptr @tls.{sym}() noinline nounwind {{\n  %p = call ptr @llvm.threadlocal.address.p0(ptr @{sym})\n  ret ptr %p\n}}"
        ));
        let p = self.temp();
        self.line(format!("{p} = call ptr @tls.{sym}()"));
        p
    }

    /// A host function's call (the C ABI): `dst` its value when it returns one.
    fn host_call(&mut self, dst: &str, callee: &Callee, args: &[HostArg], ret: Option<Type>) {
        let mut params = Vec::new();
        let mut operands = Vec::new();
        for a in args {
            match a {
                HostArg::Ctx => {
                    params.push("ptr".to_string());
                    let c = self.ctx_unbiased();
                    operands.push(format!("ptr {c}"));
                }
                HostArg::LiftedCtx => {
                    params.push("ptr".to_string());
                    operands.push("ptr %c".to_string());
                }
                HostArg::Value(x) => {
                    params.push(llvm_type(self.ty(*x)));
                    operands.push(self.typed(*x));
                }
                HostArg::Function(name) => {
                    self.m.host_function(name, format!("declare void @{name}(ptr)"));
                    params.push("ptr".to_string());
                    operands.push(format!("ptr @{name}"));
                }
                // (no argument: what the summaries read)
                HostArg::Reads(_) => {}
            }
        }
        let r = ret.map_or_else(|| "void".to_string(), llvm_type);
        let target = match callee {
            Callee::Named(name) => {
                self.m.host_function(name, format!("declare {r} @{name}({})", params.join(", ")));
                format!("@{name}")
            }
            Callee::Slot(g) => {
                self.m.host_global(g, "ptr");
                let p = self.global_ptr(g);
                let fp = self.temp();
                self.line(format!("{fp} = load volatile ptr, ptr {p}, align 8"));
                fp
            }
        };
        let call = format!("call {r} {target}({})", operands.join(", "));
        if ret.is_some() { self.line(format!("{dst} = {call}")) } else { self.line(call) }
    }

    /// With [`Options::count_checks`], one more in the counter `global`.
    fn count_check(&mut self, global: &str) {
        if self.m.opts.count_checks {
            let (old, new) = (self.temp(), self.temp());
            self.line(format!("{old} = load i64, ptr {global}, align 8"));
            self.line(format!("{new} = add i64 {old}, 1"));
            self.line(format!("store i64 {new}, ptr {global}, align 8"));
        }
    }

    /// The profile's visits of the guest block being written, if it has any of the function (a profile leaves zero
    /// counts out) and the block is one of the guest's.
    fn visits(&self) -> Option<u64> {
        let b = self.f.block(BlockId(self.cur as u32));
        let counts = self.runs.counts.filter(|_| b.guest_start)?;
        Some(counts.blocks.get(&b.pc).copied().unwrap_or(0))
    }

    /// Whether the sites and marks of the block being written are checked out of line: those of code that never ran
    /// and, with [`Options::compact`], of hot code but the busiest ([`Module::set_speed_hot`]), which has them inline: a
    /// call and its return at each cost more there than the bytes. In a unit that is not hot, where the helpers are
    /// shared, also those of a block that did not run in a function that did.
    fn shares_checks(&self) -> bool {
        if self.runs.cold || self.m.small_hot(self.f) {
            return true;
        }
        self.m.shared.is_some()
            && self.m.split.is_none()
            && !self.f.as_written
            && self.f.block(BlockId(self.cur as u32)).pc != self.f.entry
            && self.visits() == Some(0)
    }

    /// A call through a site's two-slot cache (rt/a64.h's A64_SITE_CALL): the target's function straight from the
    /// cache when its first slot holds it, else `slow` (a64_icall_site or a64_ijump_site), which fills it.
    fn site_call(&mut self, target: &str, slow: &'static str) {
        self.sites += 1;
        let site = format!("@s.{}.{}", self.f.name(), self.sites);
        let _ = writeln!(self.m.globals, "{site} = internal global [2 x i64] zeroinitializer, align 8");
        if !self.m.opts.slim.cold_sites || !self.shares_checks() {
            return self.site_probe(target, slow, &site);
        }
        self.m.site_helpers.insert(slow);
        let helper = self.m.site_helper(slow);
        self.line(format!("call void @{helper}(ptr %c, i64 {target}, ptr {site})"));
    }

    /// The probe of the cache at `site`, and the call it finds.
    fn site_probe(&mut self, target: &str, slow: &'static str, site: &str) {
        self.m.runtime.insert(slow);
        self.m.runtime.insert("a64_lookup");
        let (e, top, same, set, hit) = (self.temp(), self.temp(), self.temp(), self.temp(), self.temp());
        let (fast, miss, join) = (self.fresh_label(), self.fresh_label(), self.fresh_label());
        self.line(format!("{e} = load atomic i64, ptr {site} monotonic, align 8"));
        self.line(format!("{top} = lshr i64 {e}, 32"));
        self.line(format!("{same} = icmp eq i64 {top}, {target}"));
        self.line(format!("{set} = icmp ne i64 {e}, 0"));
        self.line(format!("{hit} = and i1 {same}, {set}"));
        self.line(format!("br i1 {hit}, label %{fast}, label %{miss}, !prof !0"));
        self.label(&fast);
        let (lo, off, base, at, fnp) = (self.temp(), self.temp(), self.temp(), self.temp(), self.temp());
        self.line(format!("{lo} = trunc i64 {e} to i32"));
        self.line(format!("{off} = sext i32 {lo} to i64"));
        self.line(format!("{base} = ptrtoint ptr @a64_lookup to i64"));
        self.line(format!("{at} = add i64 {base}, {off}"));
        self.line(format!("{fnp} = inttoptr i64 {at} to ptr"));
        self.line(format!("call void {fnp}(ptr %c)"));
        self.line(format!("br label %{join}"));
        self.label(&miss);
        self.line(format!("call void @{slow}(ptr %c, i64 {target}, ptr {site})"));
        self.line(format!("br label %{join}"));
        self.label(&join);
    }

    /// [`Options::watch_stores`]: after a guest store of `value` at `addr`, a call of `hos_watch_hit` when the store
    /// overlaps the unit's watched range (an unlikely branch; the range is empty, `[0, 0)`, until a watch is set).
    fn watch(&mut self, addr: Value, value: Value) {
        let pc = self.f.block(mir::BlockId(self.cur as u32)).pc;
        let nth = self.stores.entry(pc).or_insert(0);
        let n = *nth;
        *nth += 1;
        let bits = self.ty(value).bits();
        let a = self.val(addr);
        let (lo, hi_p, hi, end, below, above, hit) =
            (self.temp(), self.temp(), self.temp(), self.temp(), self.temp(), self.temp(), self.temp());
        self.line(format!("{lo} = load atomic i64, ptr @watch.range monotonic, align 8"));
        self.line(format!("{hi_p} = getelementptr inbounds i8, ptr @watch.range, i64 8"));
        self.line(format!("{hi} = load atomic i64, ptr {hi_p} monotonic, align 8"));
        self.line(format!("{end} = add i64 {a}, {}", bits / 8));
        self.line(format!("{below} = icmp ult i64 {a}, {hi}"));
        self.line(format!("{above} = icmp ugt i64 {end}, {lo}"));
        self.line(format!("{hit} = and i1 {below}, {above}"));
        let (yes, done) = (self.fresh_label(), self.fresh_label());
        let weights = self.m.unlikely();
        self.line(format!("br i1 {hit}, label %{yes}, label %{done}, !prof {weights}"));
        self.label(&yes);
        // (the value's bits as an i64: zero-extended, or its low 64 bits)
        let raw = self.temp();
        self.line(format!("{raw} = bitcast {} to i{bits}", self.typed(value)));
        let v = match bits.cmp(&64) {
            std::cmp::Ordering::Equal => raw,
            o => {
                let w = self.temp();
                let op = if o == std::cmp::Ordering::Less { "zext" } else { "trunc" };
                self.line(format!("{w} = {op} i{bits} {raw} to i64"));
                w
            }
        };
        let entry = self.f.entry;
        self.line(format!(
            "call void @hos_watch_hit(i64 {entry}, i64 {pc}, i32 {n}, i64 {a}, i32 {}, i64 {v})",
            bits / 8
        ));
        self.line(format!("br label %{done}"));
        self.label(&done);
    }

    /// The soft write watch's marks for `bytes` bytes at `addr`: its first and its last byte's pages (A64_MARK).
    fn mark(&mut self, addr: Value, bytes: u32) {
        if bytes == 0 {
            return; // (no byte written: no page)
        }
        let a = self.val(addr);
        let pages = self.m.opts.dirty_pages - 1;
        // (a wider mark than 4 KB and a byte: the test of its first and last pages below, as without Slim, whose first
        // page alone answers for two pages only)
        if self.m.slim_marks() && bytes <= 4097 {
            let fixed = self.m.opts.slim.mark_widths && bytes.is_power_of_two() && bytes <= 32;
            // Only a few hot blocks justify a second copy of the empty-byte test. A profile
            // chooses where to put it, never whether a store must publish its dirty pages.
            let inline = self.m.small_hot(self.f)
                && self.m.shared.is_some_and(|s| self.visits().is_some_and(|n| n >= s.min_visits));
            // (a function that never ran, in a module on its own: the helper's own test alone)
            let gate = self.shares_checks() && !inline && (!self.runs.cold || self.m.shared.is_some());
            self.m.mark_helpers.insert((fixed.then_some(bytes), gate));
            let kind = if gate { ".check" } else { "" };
            let own = self.m.helper_suffix();
            let call = if fixed {
                format!("call preserve_allcc void @lifter.mark.w{bytes}{kind}{own}(i64 {a})")
            } else {
                format!("call preserve_allcc void @lifter.mark{kind}{own}(i64 {a}, i64 {})", bytes - 1)
            };
            if self.runs.cold || gate {
                return self.line(call);
            }
            // (the first page's byte of the bitmap, not its bit: a byte of no GPU page, most stores', skips the call; the
            // helper tests the bit, so a neighbour's bit in the same byte marks nothing. The build's table has a bit for
            // every page of guest memory, host/mark_bitmap.c, and the store before this wrote there: no wrap)
            let t: Vec<String> = (0..6).map(|_| self.temp()).collect();
            self.line(format!("{} = lshr i64 {a}, 12", t[0]));
            let mask = if !inline && pages + 1 == abi::DIRTY_PAGES { u64::MAX >> 12 } else { pages };
            self.line(format!("{} = and i64 {}, {mask}", t[1], t[0]));
            self.line(format!("{} = lshr i64 {}, 3", t[2], t[1]));
            self.line(format!("{} = getelementptr inbounds i8, ptr @a64_gpu_pages, i64 {}", t[3], t[2]));
            let order = if inline {
                // Keep the lookup after the successful store, even on a polled loop.
                self.line("fence syncscope(\"singlethread\") seq_cst");
                "monotonic"
            } else {
                "unordered"
            };
            self.line(format!("{} = load atomic i8, ptr {} {order}, align 1", t[4], t[3]));
            self.line(format!("{} = icmp ne i8 {}, 0", t[5], t[4]));
            let (yes, done) = (self.fresh_label(), self.fresh_label());
            let weights = self.m.unlikely();
            self.line(format!("br i1 {}, label %{yes}, label %{done}, !prof {weights}", t[5]));
            self.label(&yes);
            self.line(call);
            self.line(format!("br label %{done}"));
            self.label(&done);
            return;
        }
        let (first, first_page) = (self.temp(), self.temp());
        self.line(format!("{first} = lshr i64 {a}, 12"));
        self.line(format!("{first_page} = and i64 {first}, {pages}"));
        let (end, last, last_page) = (self.temp(), self.temp(), self.temp());
        self.line(format!("{end} = add i64 {a}, {}", bytes - 1));
        self.line(format!("{last} = lshr i64 {end}, 12"));
        self.line(format!("{last_page} = and i64 {last}, {pages}"));
        let done = if self.m.opts.mark_bitmap {
            // (only a store that writes a page the GPU maps marks: host/mark_bitmap.c's bit per page, of its first
            // page or its last (a shared mark may start on a CPU page and end on a GPU one))
            let mut on = Vec::new();
            for page in [&first_page, &last_page] {
                let (byte_at, byte_p, byte, shift, shift8, bits, bit) =
                    (self.temp(), self.temp(), self.temp(), self.temp(), self.temp(), self.temp(), self.temp());
                self.line(format!("{byte_at} = lshr i64 {page}, 3"));
                self.line(format!("{byte_p} = getelementptr inbounds i8, ptr @a64_gpu_pages, i64 {byte_at}"));
                // (unordered: the host sets bits while this reads them; on x86 the same byte load)
                self.line(format!("{byte} = load atomic i8, ptr {byte_p} unordered, align 1"));
                self.line(format!("{shift} = and i64 {page}, 7"));
                self.line(format!("{shift8} = trunc i64 {shift} to i8"));
                self.line(format!("{bits} = lshr i8 {byte}, {shift8}"));
                self.line(format!("{bit} = trunc i8 {bits} to i1"));
                on.push(bit);
            }
            let either = self.temp();
            self.line(format!("{either} = or i1 {}, {}", on[0], on[1]));
            let (yes, done) = (self.fresh_label(), self.fresh_label());
            self.line(format!("br i1 {either}, label %{yes}, label %{done}"));
            self.label(&yes);
            Some(done)
        } else {
            None
        };
        // (the marks' summary, rt/a64.h A64_DIRTY_SUM: the byte of the first page's group of 256, after the marks in the
        // same table, set after them with a release store, so a scan that takes the byte sees the marks. Only the first
        // page's: the marks pass's shared marks span 4 KB at most (passes/src/marks.rs SPAN), so the last page is the
        // first or the next, and a group's byte answers for the next group's first page too (host/rx_backend.c))
        let (group, sum_at) = (self.temp(), self.temp());
        self.line(format!("{group} = lshr i64 {first_page}, {}", abi::DIRTY_SUM_SHIFT));
        self.line(format!("{sum_at} = add i64 {group}, {}", self.m.opts.dirty_pages));
        for page in [first_page, last_page] {
            let p = self.temp();
            self.line(format!("{p} = getelementptr inbounds i8, ptr @a64_dirty, i64 {page}"));
            self.line(format!("store atomic i8 1, ptr {p} release, align 1"));
        }
        let sum_p = self.temp();
        self.line(format!("{sum_p} = getelementptr inbounds i8, ptr @a64_dirty, i64 {sum_at}"));
        self.line(format!("store atomic i8 1, ptr {sum_p} release, align 1"));
        if let Some(done) = done {
            self.line(format!("br label %{done}"));
            self.label(&done);
        }
    }

    /// The label an edge's branch goes to: its block's, or a trampoline's that does the edge's work first.
    fn edge_label(&mut self, e: Edge) -> String {
        match e.to {
            Dest::Block(b)
                if !(e.poll && self.m.opts.polls) && !self.sync.edges.contains_key(&(self.cur, b.0 as usize)) =>
            {
                format!("%b{}", b.0)
            }
            _ => {
                let t = self.temp();
                let label = format!("e{}", &t[2..]);
                // (a switch's cases to one block: one way there, its stores once)
                if self.m.opts.slim.sync {
                    if let Some(l) = self.trampoline_of.get(&e) {
                        return format!("%{l}");
                    }
                    self.trampoline_of.insert(e, label.clone());
                }
                self.trampolines.push((label.clone(), e));
                format!("%{label}")
            }
        }
    }

    /// An edge's own code, ending in its jump (a poll, a tail call, a trap).
    fn edge_code(&mut self, e: Edge) {
        match e.to {
            Dest::Block(b) => {
                if e.poll && self.m.opts.polls {
                    self.poll();
                }
                if let Some(locs) = self.sync.edges.get(&(self.cur, b.0 as usize)).cloned() {
                    self.spill(&locs);
                }
                self.line(format!("br label %b{}", b.0));
            }
            Dest::Tail(t) => {
                if e.poll && self.m.opts.polls {
                    self.poll();
                }
                self.spill_exit();
                self.m.called.insert(t);
                self.line(format!("musttail call void @f_{t:08x}(ptr %c)"));
                self.line("ret void");
            }
            Dest::BadTarget(t) => self.trap(t, 0),
            Dest::Version { entry, state } => {
                // (the version is in the same unit: the lift writes a function's versions beside it)
                self.spill_exit();
                self.line(format!("musttail call void @{}(ptr %c)", mir::version_symbol(entry, state)));
                self.line("ret void");
            }
            Dest::Piece { piece, entry } => {
                let base = self.f.pieces.as_ref().expect("a piece's edge, in a piece (verified)").base.clone();
                // (a loop's back edge that a cut made a piece edge still polls)
                if e.poll && self.m.opts.polls {
                    self.poll();
                }
                self.spill_exit();
                let p = self.ctx_ptr(ctx::PIECE);
                self.line(format!("store i32 {entry}, ptr {p}, align 4"));
                self.line(format!("musttail call void @{}(ptr %c)", mir::Pieces::symbol(&base, piece)));
                self.line("ret void");
            }
        }
    }

    /// A64_POLL: when the context's interrupt flag is set, clear it and hand the core on.
    fn poll(&mut self) {
        let p = self.ctx_ptr(ctx::POLL);
        let (flag, set) = (self.temp(), self.temp());
        let (yes, done) = (self.fresh_label(), self.fresh_label());
        self.line(format!("{flag} = load atomic i32, ptr {p} monotonic, align 4"));
        self.line(format!("{set} = icmp ne i32 {flag}, 0"));
        if self.m.opts.slim.slow {
            let weights = self.m.unlikely();
            self.line(format!("br i1 {set}, label %{yes}, label %{done}, !prof {weights}"));
            self.label(&yes);
            // The context already lives across the call. Compute the flag's address in
            // the shared handler so callers only need the load at a constant offset.
            self.m.poll_helper = true;
            let own = self.m.helper_suffix();
            let call = format!("call {POLL_CC} void @lifter.poll{own}(ptr %c)");
            self.line(call);
        } else {
            self.line(format!("br i1 {set}, label %{yes}, label %{done}"));
            self.label(&yes);
            self.m.runtime.insert("a64_poll_cur");
            self.line(format!("store atomic i32 0, ptr {p} monotonic, align 4"));
            self.line("call void @a64_poll_cur()");
        }
        self.line(format!("br label %{done}"));
        self.label(&done);
    }

    fn trap(&mut self, pc: u64, word: u32) {
        self.spill_exit();
        self.m.runtime.insert("a64_trap");
        let c = self.ctx_unbiased();
        self.line(format!("call void @a64_trap(ptr {c}, i64 {pc}, i32 {word})"));
        self.line("ret void");
    }

    fn term(&mut self, term: &Term) {
        match term {
            Term::Jump(e) => {
                let l = self.edge_label(*e);
                self.line(format!("br label {l}"));
            }
            Term::Branch { cond, then, otherwise } => {
                let c = self.val(*cond);
                let block = self.f.block(BlockId(self.cur as u32));
                let (pc, guest) = (block.pc, block.guest_term);
                if guest {
                    self.count(profile::Counter::Taken(pc), Some(&c));
                }
                let (t, f) = (self.edge_label(*then), self.edge_label(*otherwise));
                let weights = if guest { self.weights(pc, *then, *otherwise) } else { String::new() };
                self.line(format!("br i1 {c}, label {t}, label {f}{weights}"));
            }
            Term::Switch { value, cases } => {
                let v = self.val(*value);
                let default = self.fresh_label();
                let mut arms = String::new();
                for (addr, e) in cases {
                    let l = self.edge_label(*e);
                    let _ = write!(arms, " i64 {addr}, label {l}");
                }
                self.line(format!("switch i64 {v}, label %{default} [{arms} ]"));
                self.label(&default);
                self.indirect_jump(&v);
            }
            Term::Return => {
                self.spill_exit();
                self.line("ret void");
            }
            Term::IndirectJump(v) => {
                let v = self.val(*v);
                self.indirect_jump(&v);
            }
            Term::Trap { pc, word } => self.trap(*pc, *word),
        }
    }

    /// A BR that is no table (A64_IJUMP): the target's function called through the site's cache, then return.
    fn indirect_jump(&mut self, target: &str) {
        if self.m.opts.slim.loop_polls && self.m.opts.polls {
            self.poll();
        }
        self.spill_exit();
        self.site_call(target, "a64_ijump_site");
        let after = self.sync.after[self.cur].clone();
        self.spill(&after);
        self.line("ret void");
    }
}

#[cfg(test)]
mod tests;
