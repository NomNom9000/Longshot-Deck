//! The game's image: its code modules laid out where the emulator (Eden) loads them, the mods' ExeFS patches written
//! into main, every relocation applied and every symbol import bound, once, at build time. The lift translates its
//! code; the game loads it whole at run time (`image.bin`, read into guest memory by host/hos_main.c), so a change
//! of the image's data alone (a data-only ExeFS patch) needs no compile: only this file is written again.
//!
//! - The modules (rtld, main, subsdk0..9, sdk, those the exefs has) load back to back from 0x80000000 plus the ASLR
//!   offset (a 39-bit process), each taking its `.data` end plus the header's bss size, page aligned (Eden's
//!   loader/nso.cpp LoadModule); rtld 0x9000 more when program arguments are set. A mod's code module
//!   (`exefs/subsdk<n>`) takes the place its file name has in that order, as the console's loader lays a mod's exefs
//!   over the game's: after the game's modules up to that name, before `sdk` ([`layout`]). A mod made for the console
//!   links its module there and its patch in main branches to it by a fixed distance; the game's `sdk` moves up by the
//!   modules' room then.
//! - Symbols resolve in that order, the first definition winning. A symbol of the HLE set a loaded module defines is
//!   hooked at its definition (the lift calls the host there). An undefined weak symbol resolves to 0, as rtld does,
//!   unless it is in the set; any other unresolved symbol binds to a trampoline (16-byte slots from 0x07000000, no
//!   code: a call there calls the host's `imp_<name>`), so a call to it stops with its name instead of jumping to 0.
//! - Relocations: RELATIVE (and DT_RELR's) write base + addend; ABS64, GLOB_DAT and JUMP_SLOT symbol + addend (the
//!   AArch64 ELF ABI's S + A, as rtld writes them). Any other type stops the build. A mod's module is not here when
//!   [`take_modules`] cannot place it (that module is left out, and the build goes on); a module of the game still
//!   stops the build.
//!
//! `image.json` says what is where: the modules, their segments and bss, the hooks, the unresolved imports, each
//! module's init array (relocated), the exported functions, and the entries discovery starts at beyond the modules'
//! tables (`entries`: the targets of the mod modules' BLs written as B, [`take_modules`]).

use build_base::{Error, IoContext, Result};
use game_files::modules::TOTAL_MAX;
use game_files::nso::{DT_FINI, DT_INIT, MODULE_ORDER, Nso, RelocKind};
use game_files::patches::{self, Applied, PatchFile};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// A 39-bit process's code address, before the ASLR offset.
pub const CODE_39BIT: u64 = 0x8000_0000;
/// Where the trampolines of unresolved imports are.
pub const TRAMP_BASE: u64 = 0x0700_0000;
/// rtld's argument block, when program arguments are set.
pub const ARGS_SIZE: u64 = 0x9000;
const PAGE: u64 = 0x1000;

/// How the image is laid out and bound.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The ASLR offset recomp runs are started with ((rng_seed << 12) & 0xfff000).
    pub aslr: u64,
    /// Whether rtld takes room for program arguments.
    pub program_args: bool,
    /// The symbols the host implements (HLE functions and stubs).
    pub hle: BTreeSet<String>,
}

/// A module where it is loaded.
#[derive(Clone, Debug)]
pub struct Placed {
    /// The module (main's image patched).
    pub nso: Nso,
    /// Its address.
    pub base: u64,
}

/// The built image.
#[derive(Clone, Debug)]
pub struct Image {
    /// The first address.
    pub base: u64,
    /// The address after the last module.
    pub end: u64,
    /// The memory from `base` to `end`.
    pub mem: Vec<u8>,
    /// The modules, in load order.
    pub modules: Vec<Placed>,
    /// The host's functions at guest addresses: address to C name.
    pub hooks: BTreeMap<u64, String>,
    hook_syms: HashMap<String, String>,
    tramps: HashMap<String, u64>,
    /// Imports no module defines, with how often they are referenced, in the order first met.
    pub unresolved: Vec<(String, u32)>,
    /// Each module's init array, relocated.
    pub init_arrays: Vec<(String, Vec<u64>)>,
    /// The exported functions, by symbol, in the order first defined.
    pub exports: Vec<(String, u64)>,
    /// What the ExeFS patches did.
    pub patched: Applied,
}

/// A symbol's host function name: `imp_` and its letters, digits and underscores, any other character an underscore.
pub fn c_ident(sym: &str) -> String {
    "imp_".chars().chain(sym.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' })).collect()
}

fn page_align(v: u64) -> u64 {
    v.div_ceil(PAGE) * PAGE
}

/// LoadModule's size for a module: its `.data` end plus the header's bss size, page aligned.
pub fn eden_size(m: &Nso) -> u64 {
    let d = &m.segments[2];
    page_align(d.offset + d.size + m.bss_size)
}

/// A module's place in the system loader's order ([`MODULE_ORDER`]: rtld, main, subsdk0..9, sdk), by its name or, for
/// a mod's (`mod<n>.<file>`), its file's.
pub fn load_slot(name: &str) -> usize {
    let file = name.split_once('.').map_or(name, |(_, f)| f);
    MODULE_ORDER.iter().position(|n| *n == file).unwrap_or(MODULE_ORDER.len())
}

/// The mod modules the image places, in load order ([`load_slot`] of their file names, the list's order within one
/// name): each where the console's loader puts it, after the game's modules up to its name ([`layout`]). One whose
/// relative relocation is past the address space at the base it would get, that imports a symbol nothing placed before
/// it exports (and the host's `hle` set does not provide), or whose file would take the modules taken before it past
/// [`TOTAL_MAX`], is marked left out on `files` and does not take a base, export anything or count towards that room.
/// The rest are still placed, each BL in their code whose return address nothing reads written as a B and its target
/// kept as an entry ([`game_files::links::unlink`]). The game's own modules are not in `files`.
pub fn take_modules(
    game: &[Nso],
    files: &mut [game_files::modules::ModuleFile],
    opts: &Options,
    log: &mut dyn FnMut(String),
) -> Result<Vec<Nso>> {
    let start = CODE_39BIT + opts.aslr;
    // (the room of the game's modules a module of `slot` loads after: those up to its name, a game's file of that name
    // first)
    let game_room = |slot: usize| -> u64 {
        game.iter()
            .filter(|m| load_slot(&m.name) <= slot)
            .map(|m| eden_size(m) + if m.name == "rtld" && opts.program_args { ARGS_SIZE } else { 0 })
            .sum()
    };
    let mut exports = BTreeSet::new();
    for m in game {
        defined_names(m, &mut exports);
    }
    let mut order: Vec<usize> = (0..files.len()).collect();
    order.sort_by_key(|&i| load_slot(&files[i].file));
    let mut taken = Vec::new();
    let mut index = 0usize;
    let mut total = 0u64;
    let mut mods_room = 0u64;
    for i in order {
        let file = &mut files[i];
        if !file.built {
            continue;
        }
        // (the mods' modules taken so far all load before this one: they are in load order)
        let base = start + game_room(load_slot(&file.file)) + mods_room;
        let raw =
            std::fs::read(&file.path).map_err(|e| Error::format(file.path.display().to_string(), e.to_string()))?;
        let mut nso = Nso::parse(format!("mod{index}.{}", file.file), &raw)?;
        let len = raw.len() as u64;
        let why = cannot_place(&nso, base, &exports, &opts.hle).or_else(|| {
            (total.saturating_add(len) > TOTAL_MAX).then(|| {
                format!("the mods above it in the list take the {} MB the build gives modules", TOTAL_MAX >> 20)
            })
        });
        if let Some(why) = why {
            file.built = false;
            file.note = why.clone();
            log(format!("exefs: left out  {}/exefs/{} ({why})", file.mod_name, file.file));
            continue;
        }
        let jumps = game_files::links::unlink(&mut nso);
        if !jumps.is_empty() {
            let at: Vec<String> = jumps.iter().map(|o| format!("+{o:#x}")).collect();
            let (n, plural) = (jumps.len(), if jumps.len() == 1 { "" } else { "s" });
            log(format!(
                "exefs: {}/exefs/{}: {n} BL{plural} whose return address nothing reads built as B ({})",
                file.mod_name,
                file.file,
                at.join(", ")
            ));
        }
        defined_names(&nso, &mut exports);
        let size = eden_size(&nso);
        file.place = Some((base, size));
        mods_room += size;
        total += len;
        index += 1;
        taken.push(nso);
    }
    Ok(taken)
}

/// The modules the image is built of, in load order: the game's (`game`, as [`game_files::nso::load_exefs`] reads
/// them) and the mods' code modules [`take_modules`] places (`files`, marked built or left out), each mod's `subsdk<n>`
/// after the game's modules up to that name and before those after it, as the console's loader lays a mod's exefs
/// over the game's. The game's `subsdk0` is the game's: a mod's `subsdk0` loads after it, never in its place. With no
/// mod module the game's layout is unchanged.
pub fn layout(
    game: Vec<Nso>,
    files: &mut [game_files::modules::ModuleFile],
    opts: &Options,
    log: &mut dyn FnMut(String),
) -> Result<Vec<Nso>> {
    let mods = take_modules(&game, files, opts, log)?;
    let mut modules = Vec::with_capacity(game.len() + mods.len());
    let mut mods = mods.into_iter().peekable();
    for g in game {
        while let Some(m) = mods.next_if(|m| load_slot(&m.name) < load_slot(&g.name)) {
            modules.push(m);
        }
        modules.push(g);
    }
    modules.extend(mods);
    Ok(modules)
}

fn defined_names(nso: &Nso, exports: &mut BTreeSet<String>) {
    for s in &nso.symbols {
        if s.defined && !s.name.is_empty() {
            exports.insert(s.name.clone());
        }
    }
}

/// Why this module cannot be placed at `base`, given what is already exported.
fn cannot_place(nso: &Nso, base: u64, exports: &BTreeSet<String>, hle: &BTreeSet<String>) -> Option<String> {
    let slot = eden_size(nso);
    if nso.image.len() as u64 > slot {
        return Some(format!(
            "its two headers disagree about its size ({:#x} bytes loaded, {:#x} in the file's header)",
            nso.image.len(),
            slot
        ));
    }
    if let Some(r) =
        nso.relocs.iter().find(|r| r.kind == RelocKind::Relative && base.checked_add_signed(r.addend).is_none())
    {
        return Some(format!("a relative relocation at {:#x} is past the address space", r.offset));
    }
    let lost = missing_imports(nso, exports, hle);
    if lost.is_empty() { None } else { Some(import_note(&lost)) }
}

/// The names this module's symbol relocations (ABS64, GLOB_DAT, JUMP_SLOT) bind that [`Image::relocate`] would leave
/// to a trampoline: the module does not define them, nothing already placed exports them, the host's `hle` set does not
/// have them, and the module binds them strongly ([`weak_bindings`]: a weak one resolves to 0). A symbol no relocation
/// names is never bound.
fn missing_imports(nso: &Nso, exports: &BTreeSet<String>, hle: &BTreeSet<String>) -> Vec<String> {
    let own: BTreeSet<&str> =
        nso.symbols.iter().filter(|s| s.defined && !s.name.is_empty()).map(|s| s.name.as_str()).collect();
    let weak = weak_bindings(nso);
    let mut lost = BTreeSet::new();
    for r in &nso.relocs {
        if !matches!(r.kind, RelocKind::Abs64 | RelocKind::GlobDat | RelocKind::JumpSlot) {
            continue;
        }
        // (a relocation with no symbol: `game_files::modules::refusal` left its module out)
        let Some(name) = nso.symbol_of(r).map(|s| &s.name) else { continue };
        if name.is_empty() || weak.get(name).copied().unwrap_or(false) {
            continue;
        }
        if own.contains(name.as_str()) || exports.contains(name) || hle.contains(name) {
            continue;
        }
        lost.insert(one_line(name));
    }
    lost.into_iter().collect()
}

/// A module's binding of each name: weak when its last symbol of that name is ([`Image::relocate`] binds by it).
fn weak_bindings(nso: &Nso) -> HashMap<String, bool> {
    nso.symbols.iter().map(|s| (s.name.clone(), s.is_weak())).collect()
}

/// One line, at most 80 characters: a tab or a line break in a symbol name stays in the note as a space.
fn one_line(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect()
}

fn import_note(lost: &[String]) -> String {
    let n = lost.len();
    let plural = if n == 1 { "" } else { "s" };
    let shown =
        if n <= 3 { lost.join(", ") } else { format!("{}, {}, {} and {} more", lost[0], lost[1], lost[2], n - 3) };
    format!("it imports {n} symbol{plural} nothing placed before it exports ({shown})")
}

impl Image {
    /// The image of these modules (in load order), with these patch files' writes in main.
    pub fn build(modules: Vec<Nso>, files: &[PatchFile], opts: &Options) -> Result<Image> {
        let mut base = CODE_39BIT + opts.aslr;
        let start = base;
        let mut placed = Vec::with_capacity(modules.len());
        for mut m in modules {
            let size = eden_size(&m) + if m.name == "rtld" && opts.program_args { ARGS_SIZE } else { 0 };
            if m.image.len() as u64 > size {
                return Err(Error::format(&m.name, "the module's image is larger than the room its header gives it"));
            }
            m.image.resize(size as usize, 0);
            placed.push(Placed { nso: m, base });
            base += size;
        }
        let mut patched = Applied::default();
        if let Some(main) = placed.iter_mut().find(|p| p.nso.name == "main") {
            patched = patches::apply(&mut main.nso, files)?;
        }
        let mut mem = Vec::with_capacity((base - start) as usize);
        for p in &placed {
            mem.extend_from_slice(&p.nso.image);
        }
        let mut img = Image {
            base: start,
            end: base,
            mem,
            modules: placed,
            hooks: BTreeMap::new(),
            hook_syms: HashMap::new(),
            tramps: HashMap::new(),
            unresolved: Vec::new(),
            init_arrays: Vec::new(),
            exports: Vec::new(),
            patched,
        };
        // (the first definition of each name, over the modules in load order)
        let mut defined: HashMap<&str, (usize, usize)> = HashMap::new();
        let mut order = Vec::new();
        for (mi, p) in img.modules.iter().enumerate() {
            for (si, s) in p.nso.symbols.iter().enumerate() {
                if s.defined && !s.name.is_empty() && !defined.contains_key(s.name.as_str()) {
                    defined.insert(s.name.as_str(), (mi, si));
                    order.push((mi, si));
                }
            }
        }
        let address = |&(mi, si): &(usize, usize)| img.modules[mi].base + img.modules[mi].nso.symbols[si].value;
        let exports: HashMap<String, u64> = defined.iter().map(|(n, at)| (n.to_string(), address(at))).collect();
        img.exports = order
            .iter()
            .filter(|&&(mi, si)| img.modules[mi].nso.symbols[si].is_function())
            .map(|at| (img.modules[at.0].nso.symbols[at.1].name.clone(), address(at)))
            .collect();
        drop(defined);
        // (an HLE'd symbol a module defines is hooked at its definition: the game's import resolves to it as usual,
        // and lifted SDK code calling it inside the module reaches the same host function)
        for sym in &opts.hle {
            if let Some(&a) = exports.get(sym) {
                let name = c_ident(sym);
                img.hooks.insert(a, name.clone());
                img.hook_syms.insert(name, sym.clone());
            }
        }
        img.relocate(&exports, &opts.hle)?;
        for mi in 0..img.modules.len() {
            let p = &img.modules[mi];
            let words: Vec<u64> =
                p.nso.init_array_offsets()?.iter().map(|&off| img.u64_at(p.base + off)).collect::<Result<_>>()?;
            img.init_arrays.push((p.nso.name.clone(), words));
        }
        Ok(img)
    }

    fn u64_at(&self, addr: u64) -> Result<u64> {
        let at = addr.checked_sub(self.base).map(|o| o as usize);
        at.and_then(|o| self.mem.get(o..o + 8))
            .map(|b| u64::from_le_bytes(b.try_into().unwrap_or_default()))
            .ok_or_else(|| Error::format("image", format!("a word at {addr:#x} is outside the image")))
    }

    fn trampoline(&mut self, sym: &str) -> u64 {
        if let Some(&a) = self.tramps.get(sym) {
            return a;
        }
        let a = TRAMP_BASE + 16 * self.tramps.len() as u64;
        self.tramps.insert(sym.to_string(), a);
        let name = c_ident(sym);
        self.hooks.insert(a, name.clone());
        self.hook_syms.insert(name, sym.to_string());
        a
    }

    fn resolve(&mut self, sym: &str, weak: bool, exports: &HashMap<String, u64>, hle: &BTreeSet<String>) -> u64 {
        if let Some(&a) = exports.get(sym) {
            return a;
        }
        let in_hle = hle.contains(sym);
        if weak && !in_hle {
            return 0;
        }
        if !in_hle {
            match self.unresolved.iter_mut().find(|u| u.0 == sym) {
                Some(u) => u.1 += 1,
                None => self.unresolved.push((sym.to_string(), 1)),
            }
        }
        self.trampoline(sym)
    }

    fn relocate(&mut self, exports: &HashMap<String, u64>, hle: &BTreeSet<String>) -> Result<()> {
        for mi in 0..self.modules.len() {
            let (base, name) = (self.modules[mi].base, self.modules[mi].nso.name.clone());
            // (a name's binding in this module: its last symbol of that name)
            let weak = weak_bindings(&self.modules[mi].nso);
            let relocs = std::mem::take(&mut self.modules[mi].nso.relocs);
            for r in &relocs {
                // (each word inside its own module: a damaged NSO's offset past its end is refused, never written
                // over the next module)
                let module_len = self.modules[mi].nso.image.len() as u64;
                if r.offset.checked_add(8).is_none_or(|end| end > module_len) {
                    return Err(Error::format(
                        &name,
                        format!(
                            "a relocation at {:#x} is outside the module ({module_len:#x} bytes): it is damaged",
                            r.offset
                        ),
                    ));
                }
                let v = match r.kind {
                    RelocKind::Relative => base.checked_add_signed(r.addend).ok_or_else(|| {
                        Error::format(&name, format!("a relative relocation at {:#x} past the address space", r.offset))
                    })?,
                    RelocKind::Abs64 | RelocKind::GlobDat | RelocKind::JumpSlot => {
                        let sym = self.modules[mi].nso.symbol_of(r).map(|s| s.name.clone()).ok_or_else(|| {
                            Error::format(&name, format!("a symbol relocation at {:#x} without a symbol", r.offset))
                        })?;
                        let w = weak.get(&sym).copied().unwrap_or(false);
                        self.resolve(&sym, w, exports, hle).wrapping_add_signed(r.addend)
                    }
                    RelocKind::Other(t) => {
                        return Err(Error::format(
                            &name,
                            format!("relocation type {t} at {:#x} not supported", r.offset),
                        ));
                    }
                };
                let at = base.checked_add(r.offset).and_then(|a| a.checked_sub(self.base)).map(|a| a as usize);
                let slot = at.and_then(|at| self.mem.get_mut(at..at.checked_add(8)?)).ok_or_else(|| {
                    Error::format(&name, format!("a relocation at {:#x} is outside the image", r.offset))
                })?;
                slot.copy_from_slice(&v.to_le_bytes());
            }
            self.modules[mi].nso.relocs = relocs;
        }
        Ok(())
    }

    /// The trampolines made (one per unresolved or HLE'd import no module defines).
    pub fn trampolines(&self) -> usize {
        self.tramps.len()
    }

    /// `image.json`'s text.
    pub fn json(&self) -> String {
        use json::V;
        let n = |v: u64| V::Int(v);
        let modules = self
            .modules
            .iter()
            .map(|p| {
                let m = &p.nso;
                let dynamic = |t| m.dynamic.get(&t).and_then(|v| v.first()).map_or(0, |&v| p.base + v);
                V::Obj(vec![
                    ("name", V::Str(m.name.clone())),
                    ("base", n(p.base)),
                    ("size", n(m.image.len() as u64)),
                    ("build_id", V::Str(m.build_id.clone())),
                    ("init", n(dynamic(DT_INIT))),
                    ("fini", n(dynamic(DT_FINI))),
                    (
                        "segments",
                        V::Arr(
                            m.segments
                                .iter()
                                .map(|s| {
                                    V::Obj(vec![
                                        ("name", V::Str(s.name.into())),
                                        ("addr", n(p.base + s.offset)),
                                        ("size", n(s.size)),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                    ("bss", V::Arr(vec![n(p.base + m.bss.0), n(p.base + m.bss.1)])),
                ])
            })
            .collect();
        let hooks = self
            .hooks
            .iter()
            .map(|(&a, c)| {
                V::Obj(vec![("addr", n(a)), ("c", V::Str(c.clone())), ("sym", V::Str(self.hook_syms[c].clone()))])
            })
            .collect();
        let entries: Vec<V> = self.modules.iter().flat_map(|p| p.nso.entries.iter().map(|&o| n(p.base + o))).collect();
        let mut top = vec![
            ("base", n(self.base)),
            ("end", n(self.end)),
            ("tramp_base", n(TRAMP_BASE)),
            ("modules", V::Arr(modules)),
            ("skipped", V::Arr(Vec::new())),
            ("hooks", V::Arr(hooks)),
            ("unresolved", V::Map(self.unresolved.iter().map(|(s, c)| (s.clone(), n(u64::from(*c)))).collect())),
            (
                "init_arrays",
                V::Map(
                    self.init_arrays
                        .iter()
                        .map(|(m, a)| (m.clone(), V::Arr(a.iter().map(|&v| n(v)).collect())))
                        .collect(),
                ),
            ),
            ("exports", V::Map(self.exports.iter().map(|(s, a)| (s.clone(), n(*a))).collect())),
        ];
        // (only where a mod's module has one: every other image's file stays as it was)
        if !entries.is_empty() {
            top.push(("entries", V::Arr(entries)));
        }
        let mut out = String::with_capacity(4 << 20);
        V::Obj(top).write(&mut out);
        out
    }

    /// `image.bin` and `image.json` written into `dir`, each only when it changed (a rebuild with the same inputs
    /// touches neither, so nothing that depends on them is redone).
    pub fn write(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir).at(dir)?;
        build_base::fsx::write_if_changed(&dir.join("image.bin"), &self.mem)?;
        build_base::fsx::write_if_changed(&dir.join("image.json"), self.json().as_bytes())?;
        Ok(())
    }
}

/// JSON written as Python's `json.dump(..., indent=0)` writes it (the old image.json, byte for byte): a newline
/// after every opening bracket and between items, `": "` after a key, every character past ASCII escaped.
mod json {
    pub(crate) enum V {
        Int(u64),
        Str(String),
        Arr(Vec<V>),
        Obj(Vec<(&'static str, V)>),
        Map(Vec<(String, V)>),
    }

    fn string(s: &str, out: &mut String) {
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\u{8}' => out.push_str("\\b"),
                '\u{c}' => out.push_str("\\f"),
                c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                    let mut b = [0u16; 2];
                    for u in c.encode_utf16(&mut b) {
                        out.push_str(&format!("\\u{u:04x}"));
                    }
                }
                c => out.push(c),
            }
        }
        out.push('"');
    }

    impl V {
        pub(crate) fn write(&self, out: &mut String) {
            let items = |out: &mut String, n: usize, open: char, close: char, f: &mut dyn FnMut(usize, &mut String)| {
                if n == 0 {
                    out.push(open);
                    out.push(close);
                    return;
                }
                out.push(open);
                for i in 0..n {
                    out.push_str(if i == 0 { "\n" } else { ",\n" });
                    f(i, out);
                }
                out.push('\n');
                out.push(close);
            };
            match self {
                V::Int(v) => out.push_str(&v.to_string()),
                V::Str(s) => string(s, out),
                V::Arr(a) => items(out, a.len(), '[', ']', &mut |i, o| a[i].write(o)),
                V::Obj(m) => items(out, m.len(), '{', '}', &mut |i, o| {
                    string(m[i].0, o);
                    o.push_str(": ");
                    m[i].1.write(o);
                }),
                V::Map(m) => items(out, m.len(), '{', '}', &mut |i, o| {
                    string(&m[i].0, o);
                    o.push_str(": ");
                    m[i].1.write(o);
                }),
            }
        }
    }

    #[cfg(test)]
    #[test]
    fn as_python_writes_it() {
        let v = V::Obj(vec![
            ("a", V::Arr(vec![V::Int(1), V::Int(2)])),
            ("b", V::Arr(Vec::new())),
            ("c", V::Str("é\"\u{1F600}".into())),
        ]);
        let mut s = String::new();
        v.write(&mut s);
        assert_eq!(s, "{\n\"a\": [\n1,\n2\n],\n\"b\": [],\n\"c\": \"\\u00e9\\\"\\ud83d\\ude00\"\n}");
    }
}

#[cfg(test)]
#[path = "build_tests.rs"]
mod relocation_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(super) fn module(name: &str) -> Nso {
        // (the synthetic module of game-files' tests is not public: a module of this crate's own, through its bytes)
        Nso::parse(name.into(), &synthetic()).unwrap()
    }

    /// A small module: MOD0, a dynamic section with a symbol table (an export `exp`, an import `imp` and a weak
    /// import `wk`), relocations of every kind the image takes, and an init array.
    pub(crate) fn synthetic() -> Vec<u8> {
        let mut img = vec![0u8; 0x400];
        let w32 = |img: &mut [u8], at: usize, v: u32| img[at..at + 4].copy_from_slice(&v.to_le_bytes());
        let w64 = |img: &mut [u8], at: usize, v: u64| img[at..at + 8].copy_from_slice(&v.to_le_bytes());
        w32(&mut img, 4, 0x10);
        img[0x10..0x14].copy_from_slice(b"MOD0");
        for (k, to) in [0x200i64, 0x380, 0x3c0, 0x3c0, 0x3c0].into_iter().enumerate() {
            w32(&mut img, 0x14 + 4 * k, (to - 0x10) as u32);
        }
        // symbols at 0x100: [1] exp (func, defined at 0x40), [2] imp (undefined), [3] wk (weak, undefined)
        let sym = |img: &mut [u8], i: usize, name: u32, info: u8, shndx: u16, value: u64| {
            let at = 0x100 + 24 * i;
            w32(img, at, name);
            img[at + 4] = info;
            img[at + 6..at + 8].copy_from_slice(&shndx.to_le_bytes());
            w64(img, at + 8, value);
        };
        sym(&mut img, 1, 1, 0x12, 1, 0x40);
        sym(&mut img, 2, 5, 0x12, 0, 0);
        sym(&mut img, 3, 9, 0x22, 0, 0);
        img[0x160..0x16c].copy_from_slice(b"\0exp\0imp\0wk\0");
        // RELA at 0x180: RELATIVE 0x340 (+0x44), ABS64 exp at 0x348 (+4), GLOB_DAT imp at 0x350, JUMP_SLOT wk at 0x358
        for (k, (off, info, add)) in [
            (0x340u64, 1027u64, 0x44u64),
            (0x348, (1 << 32) | 257, 4),
            (0x350, (2 << 32) | 1025, 0),
            (0x358, (3 << 32) | 1026, 0),
        ]
        .into_iter()
        .enumerate()
        {
            w64(&mut img, 0x180 + 24 * k, off);
            w64(&mut img, 0x188 + 24 * k, info);
            w64(&mut img, 0x190 + 24 * k, add);
        }
        w64(&mut img, 0x360, 0x40); // the init array's word (relocated by the RELATIVE below? no: a plain offset)
        let dynamic: [(i64, u64); 8] =
            [(6, 0x100), (5, 0x160), (10, 12), (11, 24), (7, 0x180), (8, 96), (25, 0x340), (27, 8)];
        for (i, (t, v)) in dynamic.into_iter().enumerate() {
            w64(&mut img, 0x200 + 16 * i, t as u64);
            w64(&mut img, 0x208 + 16 * i, v);
        }
        let segs = [(0usize, 0x100usize), (0x100, 0x200), (0x300, 0x80)];
        let mut raw = vec![0u8; 0x100];
        raw[..4].copy_from_slice(b"NSO0");
        let mut body = Vec::new();
        for (i, &(moff, size)) in segs.iter().enumerate() {
            raw[0x10 + 0x10 * i..0x14 + 0x10 * i].copy_from_slice(&((0x100 + body.len()) as u32).to_le_bytes());
            raw[0x14 + 0x10 * i..0x18 + 0x10 * i].copy_from_slice(&(moff as u32).to_le_bytes());
            raw[0x18 + 0x10 * i..0x1c + 0x10 * i].copy_from_slice(&(size as u32).to_le_bytes());
            raw[0x60 + 4 * i..0x64 + 4 * i].copy_from_slice(&(size as u32).to_le_bytes());
            body.extend_from_slice(&img[moff..moff + size]);
        }
        raw[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        raw.extend_from_slice(&body);
        raw
    }

    #[test]
    fn modules_are_laid_out_relocated_and_bound() {
        let opts = Options { hle: ["exp".to_string()].into(), ..Options::default() };
        let img = Image::build(vec![module("rtld"), module("main")], &[], &opts).unwrap();
        // each module: .data ends at 0x380, + 0x40 bss = 0x3c0, a page
        assert_eq!((img.base, img.end, img.modules[1].base), (CODE_39BIT, CODE_39BIT + 0x2000, CODE_39BIT + 0x1000));
        let word = |m: usize, off: u64| img.u64_at(img.modules[m].base + off).unwrap();
        assert_eq!(word(1, 0x340), CODE_39BIT + 0x1000 + 0x44, "RELATIVE: the module's base + addend");
        assert_eq!(word(1, 0x348), CODE_39BIT + 0x40 + 4, "ABS64: the first definition (rtld's) + addend");
        assert_eq!(word(1, 0x350), TRAMP_BASE, "an unresolved import: a trampoline");
        assert_eq!(word(1, 0x358), 0, "a weak import: 0");
        assert_eq!(img.unresolved, [("imp".to_string(), 2)], "referenced from both modules");
        assert_eq!(img.hooks.get(&(CODE_39BIT + 0x40)).map(String::as_str), Some("imp_exp"));
        assert_eq!(img.exports, [("exp".to_string(), CODE_39BIT + 0x40)]);
        assert_eq!(img.init_arrays[1].1, [CODE_39BIT + 0x1000 + 0x44]);
        let json = img.json();
        assert!(json.starts_with("{\n\"base\": 2147483648,\n\"end\": 2147491840,\n\"tramp_base\": 117440512,\n\"modules\": [\n{\n\"name\": \"rtld\""));
        // the lifter reads it back
        let d = std::env::temp_dir().join(format!("image-build-test-{}", std::process::id()));
        img.write(&d).unwrap();
        let back = crate::Image::load(&d).unwrap();
        assert_eq!((back.base(), back.end()), (img.base, img.end));
        assert!(back.in_code(CODE_39BIT + 0x1000) && !back.in_code(CODE_39BIT + 0x1100));
        assert_eq!(back.hooks().len(), 2);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_relocation_outside_its_own_module_refuses_the_image() {
        // (past its end, into the next module's first page; at the very end of the address space: refused, not written
        // and no overflow)
        for off in [0xffcu64, 0x1000, u64::MAX - 3] {
            let mut rtld = module("rtld");
            rtld.relocs[0].offset = off;
            let got = Image::build(vec![rtld, module("main")], &[], &Options::default());
            assert!(
                matches!(&got, Err(Error::Format { detail, .. }) if detail.contains("outside the module")),
                "{off:#x}: {got:?}"
            );
        }
        let mut far = module("main");
        let relative = far.relocs.iter().position(|r| r.kind == RelocKind::Relative).unwrap();
        far.relocs[relative].addend = i64::MIN;
        assert!(Image::build(vec![far], &[], &Options::default()).is_err(), "a relative address below 0");
    }

    #[test]
    fn hle_changes_a_weak_import_and_an_aslr_moves_everything() {
        let opts = Options { aslr: 0x5000, hle: ["wk".to_string()].into(), ..Options::default() };
        let img = Image::build(vec![module("main")], &[], &opts).unwrap();
        assert_eq!(img.base, CODE_39BIT + 0x5000);
        assert_eq!(img.u64_at(img.base + 0x358).unwrap(), TRAMP_BASE + 16, "an HLE'd weak import gets its trampoline");
        assert_eq!(c_ident("_ZN2nn2os4Wait"), "imp__ZN2nn2os4Wait");
        assert_eq!(c_ident("a.b$c"), "imp_a_b_c");
    }

    /// Symbol 2 (`imp`) defined, so the module imports nothing the game must provide.
    fn defines_imp(raw: &mut [u8]) {
        raw[0x236..0x238].copy_from_slice(&1u16.to_le_bytes());
    }

    #[test]
    fn a_mod_module_the_image_cannot_place_is_left_out_and_the_build_finishes() {
        let d = std::env::temp_dir().join(format!("image-mod-leave-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let exefs = d.join("a").join("exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        let mut good = synthetic();
        defines_imp(&mut good);
        let mut unknown = synthetic();
        unknown[0x288..0x290].copy_from_slice(&999u64.to_le_bytes());
        let mut outside = synthetic();
        outside[0x280..0x288].copy_from_slice(&0x0070_0000u64.to_le_bytes());
        let mut no_sym = synthetic();
        no_sym[0x2D0..0x2D8].copy_from_slice(&1026u64.to_le_bytes());
        let mut good2 = synthetic();
        defines_imp(&mut good2);
        std::fs::write(exefs.join("subsdk0"), &good).unwrap();
        std::fs::write(exefs.join("subsdk1"), &unknown).unwrap();
        std::fs::write(exefs.join("subsdk2"), &outside).unwrap();
        std::fs::write(exefs.join("subsdk3"), &no_sym).unwrap();
        std::fs::write(exefs.join("subsdk9"), &good2).unwrap();
        let files = game_files::modules::collect(&[("a".into(), d.join("a"), true)], &mut |_| {});
        let note = |file: &str| files.iter().find(|f| f.file == file).unwrap();
        assert!(!note("subsdk1").built, "unknown relocation built in: {}", note("subsdk1").note);
        assert!(
            note("subsdk1").note.contains("does not apply") && note("subsdk1").note.contains("999"),
            "{}",
            note("subsdk1").note
        );
        assert!(!note("subsdk2").built && note("subsdk2").note.contains("outside"), "{}", note("subsdk2").note);
        assert!(!note("subsdk3").built && note("subsdk3").note.contains("no symbol"), "{}", note("subsdk3").note);
        assert!(note("subsdk0").built && note("subsdk9").built);
        let mut modules = vec![Nso::parse("main".into(), &synthetic()).unwrap()];
        modules.extend(game_files::modules::load(&files).unwrap());
        let patch = game_files::patches::PatchFile {
            mod_name: "a".into(),
            file: "E0.ips".into(),
            hash: "0".into(),
            kind: game_files::patches::Kind::Data,
            note: String::new(),
            on: true,
            writes: vec![(0x40, 0xAB)],
            switch: None,
        };
        let img = Image::build(modules, &[patch], &Options::default()).expect("one bad module stops the build");
        assert_eq!(img.mem[0x40], 0xAB, "main's patch is built in");
        let names: Vec<&str> = img.modules.iter().map(|m| m.nso.name.as_str()).collect();
        assert!(
            names.contains(&"main") && names.contains(&"mod0.subsdk0") && names.contains(&"mod1.subsdk9"),
            "{names:?}"
        );
        assert!(names.iter().all(|n| !n.contains("subsdk1") && !n.contains("subsdk2") && !n.contains("subsdk3")));
        let list = game_files::modules::list_text(&files);
        assert!(list.contains("subsdk1\t") && list.contains("\tleft\t") && list.contains("\tbuilt\t"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A mod made for the console or an emulator links its `subsdk<n>` where their loader puts it: after the game's
    /// modules up to that name (rtld, main, subsdk0), before `sdk`. Its patch in main branches there by a fixed
    /// distance, so the image lays the module out at that address, and the game's `sdk` after it.
    #[test]
    fn a_mods_code_module_loads_where_the_console_loads_it() {
        let d = std::env::temp_dir().join(format!("image-mod-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let game = || ["rtld", "main", "subsdk0", "sdk"].map(|n| Nso::parse(n.into(), &synthetic()).unwrap()).to_vec();
        let mut module = synthetic();
        defines_imp(&mut module);
        let size = eden_size(&Nso::parse("m".into(), &module).unwrap());
        let names = |m: &[Nso]| m.iter().map(|n| n.name.clone()).collect::<Vec<_>>();

        // (none: the game's own layout)
        let plain = layout(game(), &mut [], &Options::default(), &mut |_| {}).unwrap();
        assert_eq!(names(&plain), ["rtld", "main", "subsdk0", "sdk"]);

        let mut files = vec![put_mod(&d, "boost", "subsdk9", &module)];
        let modules = layout(game(), &mut files, &Options::default(), &mut |_| {}).unwrap();
        assert_eq!(names(&modules), ["rtld", "main", "subsdk0", "mod0.subsdk9", "sdk"], "the console's order");
        let img = Image::build(modules, &[], &Options::default()).unwrap();
        let base = |n: &str| img.modules.iter().find(|m| m.nso.name == n).unwrap().base;
        assert_eq!(base("mod0.subsdk9"), base("subsdk0") + size, "right after the game's subsdk0");
        assert_eq!(base("sdk"), base("mod0.subsdk9") + size, "the game's sdk after it");
        assert_eq!(files[0].place, Some((base("mod0.subsdk9"), size)), "the list says where it is");

        // (two mods: by file name, as the loader takes them, whatever the list's order; a mod's subsdk0 after the
        // game's)
        let mut files = vec![
            put_mod(&d, "nine", "subsdk9", &module),
            put_mod(&d, "two", "subsdk2", &module),
            put_mod(&d, "zero", "subsdk0", &module),
        ];
        let modules = layout(game(), &mut files, &Options::default(), &mut |_| {}).unwrap();
        assert_eq!(
            names(&modules),
            ["rtld", "main", "subsdk0", "mod0.subsdk0", "mod1.subsdk2", "mod2.subsdk9", "sdk"],
            "{:?}",
            files.iter().map(|f| &f.note).collect::<Vec<_>>()
        );
        let img = Image::build(modules, &[], &Options::default()).unwrap();
        let base = |n: &str| img.modules.iter().find(|m| m.nso.name == n).unwrap().base;
        let placed: Vec<u64> = files.iter().map(|f| f.place.unwrap().0).collect();
        assert_eq!(placed, [base("mod2.subsdk9"), base("mod1.subsdk2"), base("mod0.subsdk0")]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    pub(crate) fn put_mod(
        dir: &std::path::Path,
        name: &str,
        file: &str,
        bytes: &[u8],
    ) -> game_files::modules::ModuleFile {
        let exefs = dir.join(name).join("exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        std::fs::write(exefs.join(file), bytes).unwrap();
        game_files::modules::collect(&[(name.to_string(), dir.join(name), true)], &mut |_| {})
            .into_iter()
            .find(|f| f.file == file)
            .unwrap()
    }

    #[test]
    fn an_import_nothing_placed_before_it_exports_is_left_out() {
        let d = std::env::temp_dir().join(format!("image-mod-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let game = vec![Nso::parse("main".into(), &synthetic()).unwrap()];
        let mut defined = synthetic();
        defines_imp(&mut defined);
        let mut imports_exp = defined.clone();
        imports_exp[0x21E..0x220].copy_from_slice(&0u16.to_le_bytes());
        let mut odd = synthetic();
        let phrase = b"a name\twith a tab\nand a second line\tmodule\t";
        odd[0x400..0x400 + phrase.len()].copy_from_slice(phrase);
        odd[0x230..0x234].copy_from_slice(&0x1A0u32.to_le_bytes());

        let mut lost = vec![put_mod(&d, "lost", "subsdk0", &synthetic())];
        let none = take_modules(&game, &mut lost, &Options::default(), &mut |_| {}).unwrap();
        assert!(none.is_empty() && !lost[0].built && lost[0].note.contains("imp"), "{}", lost[0].note);

        let mut weak = vec![put_mod(&d, "weak", "subsdk0", &defined)];
        assert_eq!(take_modules(&game, &mut weak, &Options::default(), &mut |_| {}).unwrap().len(), 1, "a weak import");

        let mut known = vec![put_mod(&d, "known", "subsdk0", &imports_exp)];
        assert_eq!(
            take_modules(&game, &mut known, &Options::default(), &mut |_| {}).unwrap().len(),
            1,
            "the game exports it: {}",
            known[0].note
        );

        let mut hosted = vec![put_mod(&d, "hosted", "subsdk0", &synthetic())];
        let opts = Options { hle: ["imp".to_string()].into(), ..Options::default() };
        assert_eq!(take_modules(&game, &mut hosted, &opts, &mut |_| {}).unwrap().len(), 1, "the host provides it");

        let mut earlier = vec![put_mod(&d, "def", "subsdk0", &defined), put_mod(&d, "use", "subsdk0", &synthetic())];
        assert_eq!(take_modules(&game, &mut earlier, &Options::default(), &mut |_| {}).unwrap().len(), 2);

        let mut later = vec![put_mod(&d, "use2", "subsdk0", &synthetic()), put_mod(&d, "def2", "subsdk0", &defined)];
        let taken = take_modules(&game, &mut later, &Options::default(), &mut |_| {}).unwrap();
        assert!(!later[0].built && later[1].built && taken.len() == 1, "a later module's export: {}", later[0].note);
        assert_eq!(taken[0].name, "mod0.subsdk0");

        let mut named = vec![put_mod(&d, "odd", "subsdk0", &odd)];
        let _ = take_modules(&game, &mut named, &Options::default(), &mut |_| {}).unwrap();
        let note = &named[0].note;
        assert!(
            !named[0].built
                && !note.contains('\t')
                && !note.contains('\n')
                && note.contains("a name with a tab and a second line module"),
            "{note}"
        );
        assert_eq!(
            import_note(&["a".into(), "b".into(), "c".into(), "d".into()]),
            "it imports 4 symbols nothing placed before it exports (a, b, c and 1 more)"
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_relative_relocation_past_the_address_space_is_left_out() {
        let d = std::env::temp_dir().join(format!("image-mod-relative-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut relative = synthetic();
        defines_imp(&mut relative);
        relative[0x290..0x298].copy_from_slice(&i64::MIN.to_le_bytes());
        let mut good = synthetic();
        defines_imp(&mut good);
        let mut files = vec![put_mod(&d, "far", "subsdk0", &relative), put_mod(&d, "ok", "subsdk1", &good)];
        let game = vec![Nso::parse("main".into(), &synthetic()).unwrap()];
        let taken = take_modules(&game, &mut files, &Options::default(), &mut |_| {}).unwrap();
        assert!(!files[0].built && files[0].note.contains("past the address space"), "{}", files[0].note);
        assert!(files[1].built && taken.len() == 1 && taken[0].name == "mod0.subsdk1");
        let mut modules = game;
        modules.extend(taken);
        let patch = game_files::patches::PatchFile {
            mod_name: "ok".into(),
            file: "E0.ips".into(),
            hash: "0".into(),
            kind: game_files::patches::Kind::Data,
            note: String::new(),
            on: true,
            writes: vec![(0x40, 0xAB)],
            switch: None,
        };
        let img = Image::build(modules, &[patch], &Options::default()).expect("the relative module stops the build");
        assert_eq!(img.mem[0x40], 0xAB);
        assert_eq!(img.modules[1].base, CODE_39BIT + 0x1000, "a left-out module takes no room");
        let list = game_files::modules::list_text(&files);
        assert!(list.contains("subsdk0\t") && list.contains("\tleft\t") && list.contains("past the address space"));
        assert!(list.contains("subsdk1\t") && list.contains("\tbuilt\t"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn only_a_name_a_relocation_binds_is_an_import() {
        let d = std::env::temp_dir().join(format!("image-mod-unbound-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        // (imp stays an undefined, non-weak symbol, but the GLOB_DAT at 0x350 names exp: no relocation binds imp)
        let mut unbound = synthetic();
        unbound[0x2B8..0x2C0].copy_from_slice(&((1u64 << 32) | 1025).to_le_bytes());
        // (symbol 3, weak, renamed imp: the module's last symbol of that name is weak, so its GLOB_DAT binds weak)
        let mut weak_last = synthetic();
        weak_last[0x248..0x24C].copy_from_slice(&5u32.to_le_bytes());
        let game = vec![Nso::parse("main".into(), &unbound).unwrap()];
        let mut files = vec![put_mod(&d, "unbound", "subsdk0", &unbound), put_mod(&d, "weak", "subsdk1", &weak_last)];
        let taken = take_modules(&game, &mut files, &Options::default(), &mut |_| {}).unwrap();
        assert!(files[0].built, "an undefined symbol no relocation names is left out: {}", files[0].note);
        assert!(files[1].built, "a name the module binds weak is left out: {}", files[1].note);
        // (the image binds them as the check said: nothing unresolved, the weak-bound slot 0)
        let mut modules = game;
        modules.extend(taken);
        let img = Image::build(modules, &[], &Options::default()).unwrap();
        assert!(img.unresolved.is_empty(), "{:?}", img.unresolved);
        assert_eq!(img.u64_at(img.modules[2].base + 0x350).unwrap(), 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_module_left_out_at_placement_leaves_its_room_to_later_ones() {
        // (the modules' files may take 128 MB: lost and big are 64 MB each, so small fits only when lost, whose import
        // nothing exports, is not counted; over, 64 MB more, is still past the limit)
        let d = std::env::temp_dir().join(format!("image-mod-room-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut good = synthetic();
        defines_imp(&mut good);
        let put = |name: &str, bytes: &[u8], len: u64| {
            let exefs = d.join(name).join("exefs");
            std::fs::create_dir_all(&exefs).unwrap();
            std::fs::write(exefs.join("subsdk0"), bytes).unwrap();
            let f = std::fs::OpenOptions::new().write(true).open(exefs.join("subsdk0")).unwrap();
            f.set_len(len.max(bytes.len() as u64)).unwrap();
            (name.to_string(), d.join(name), true)
        };
        let most = game_files::modules::FILE_MAX;
        let mods = [
            put("lost", &synthetic(), most),
            put("big", &good, most),
            put("small", &good, 0),
            put("over", &good, most),
        ];
        let mut files = game_files::modules::collect(&mods, &mut |_| {});
        let game = vec![Nso::parse("main".into(), &synthetic()).unwrap()];
        let taken = take_modules(&game, &mut files, &Options::default(), &mut |_| {}).unwrap();
        let state: Vec<(&str, bool, &str)> =
            files.iter().map(|f| (f.mod_name.as_str(), f.built, f.note.as_str())).collect();
        assert!(!files[0].built && files[0].note.contains("imports"), "{state:?}");
        assert!(files[1].built && files[2].built, "the room of a module left out is still taken: {state:?}");
        assert!(!files[3].built && files[3].note.contains("128 MB"), "{state:?}");
        assert_eq!(taken.len(), 2);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
