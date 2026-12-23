//! `mod check [folder] [--types]`: the mod as the game would take it, without running it.
//!
//! - its manifest, by the game's own reader, and the rest of [`crate::lint`]'s rules (permissions, imports, data
//!   reads, the package's files, budgets);
//! - every module it ships compiled as the game compiles it (TypeScript by `script::ts`, oxc; JavaScript parsed), and
//!   linked from its entry and its content module as the game links them: each import an API module this version has
//!   (the content module's only those it may), a `mod:` dependency, or a file of the mod that ships;
//! - its images (PNG, as the game decodes them) and its glTF models (as the world layer reads them);
//! - its own hook sites (`sites.toml`), by the builder's reader of them;
//! - its typed patches (`patches/`), each read as the game reads it (one a package leaves out as a warning), and in an
//!   event flow patch a warning for an op that names an id only a later op gives ([`content::evfl::later_ids`]);
//! - with `--types`, its types: the API's types written (`mod types`) and TypeScript 7's `tsgo --noEmit -p <folder>`
//!   run, when it is installed (the mod's `node_modules/.bin`, else the PATH); without it, it says so and exits 77.
//!
//! The result (`--output json`): `{"id", "version", "problems": [{file, line?, col?, severity, code, text}], "errors",
//! "warnings", "types": "checked" | "not installed" | null}`. Errors fail it; warnings and hints do not.

use std::collections::{BTreeSet, VecDeque};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use serde_json::json;

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::files::{self, Shipped};
use crate::lint;
use crate::moddir::{self, ModDir};
use crate::out::Out;
use crate::report::{Pos, Report, Severity};
use crate::scan::Scan;

/// A module's source at most (the game's own limit is lower; this keeps a stray large file from being read whole).
const SOURCE_MAX: u64 = 16 << 20;

/// Runs `mod check`.
pub(crate) fn run(args: &[OsString], _cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("check", args, &["--types"], &[])?;
    let dir = moddir::folder(a.at_most("check", 1)?);
    let built_in = moddir::is_built_in(&dir);
    let m = ModDir::open_here(&dir)?;
    let mut report = Report::default();
    if built_in {
        check_built_in(&dir, &mut report)?;
    } else {
        check(&m, &mut report)?;
    }
    let types = if a.has("--types") { Some(types(&m, &mut report)?) } else { None };
    report.print(out);
    let (errors, warnings) = (report.count(Severity::Error), report.count(Severity::Warning));
    let (id, version) = match &m.manifest {
        Ok(man) => (Some(man.id.clone()), Some(man.version.to_string())),
        Err(_) => (m.raw_str("id").map(str::to_owned), m.raw_str("version").map(str::to_owned)),
    };
    // (settings.read's list, as the player's prompt names it)
    let reads = m.manifest.as_ref().map(|man| man.reads.clone()).unwrap_or_default();
    out.result(json!({
        "id": id, "version": version, "problems": report.json(), "errors": errors, "warnings": warnings,
        "types": types.map(|t| if t { "checked" } else { "not installed" }), "reads": reads,
    }));
    let name = id.as_deref().unwrap_or("the mod");
    if !reads.is_empty() {
        out.line(format!("check: {name} reads other mods' settings (settings.read): {}", reads.join(", ")));
    }
    let plural = if errors == 1 { "" } else { "s" };
    if errors > 0 {
        out.line(format!("check: {name}: {errors} problem{plural}"));
        return Err(Error::Failed(format!("{errors} problem{plural} (above)")));
    }
    if types == Some(false) {
        return Err(Error::Missing(
            "--types: TypeScript 7's tsgo is not installed (npm install -g @typescript/native-preview, or in the \
             mod's folder): everything else was checked"
                .into(),
        ));
    }
    out.line(format!("check: {name}: no problems"));
    Ok(())
}

/// Everything but the types, into `report`.
pub(crate) fn check(m: &ModDir, report: &mut Report) -> Result<()> {
    let shipped = files::shipped(&m.dir)?;
    lint::lint(m, &shipped, report);
    compile(&shipped, report);
    if let Ok(man) = &m.manifest {
        for (key, module, content) in [("entry", &man.entry, false), ("content", &man.content, true)] {
            let Some(rel) = module.as_deref() else { continue };
            if shipped.iter().any(|f| f.rel == rel) {
                link(m, &shipped, rel, content, report);
            } else if m.dir.join(rel).is_file() {
                report.error(
                    "manifest.module",
                    Some(m.file_name()),
                    format!("\"{key}\" is \"{rel}\", which a package leaves out (a test or types only)"),
                );
            } else {
                report.error(
                    "manifest.module",
                    Some(m.file_name()),
                    format!(
                        "\"{key}\" is \"{rel}\", and there is no such file (a TypeScript mod's entry is its source: \
                         \"src/main.ts\")"
                    ),
                );
            }
        }
    }
    listing(m, &shipped, report);
    assets(m, &shipped, report);
    sites(m, report);
    rules(m, report);
    textures(m, report);
    exefs(m, report);
    strings(m, report);
    patches(m, report);
    game_languages(m, report);
    themes(m, report);
    declarations(m, report);
    Ok(())
}

/// The mod's listing (`icon`, `images`, `longDescription`, docs/modding/manifest.md#the-mods-listing): each file
/// among the ones a package ships, each picture a PNG or JPEG of the listing's size, the Markdown UTF-8 and small
/// enough ([`api::manifest::listing`]). Each problem names the key and the file.
fn listing(m: &ModDir, shipped: &[files::Shipped], report: &mut Report) {
    use api::manifest::listing as l;
    let Ok(man) = &m.manifest else { return };
    let pictures = man.icon.iter().map(|p| ("icon", p)).chain(man.images.iter().map(|p| ("images", p)));
    let text = man.long_description.iter().map(|p| ("longDescription", p));
    for (key, rel) in pictures.chain(text) {
        if !shipped.iter().any(|f| f.rel == *rel) {
            let why =
                if m.dir.join(rel).is_file() { "which a package leaves out" } else { "and there is no such file" };
            report.error("manifest.listing", Some(m.file_name()), format!("\"{key}\" is \"{rel}\", {why}"));
            continue;
        }
        let max = if key == "longDescription" { l::LONG_DESCRIPTION_MAX } else { l::IMAGE_BYTES_MAX };
        // (one byte past the limit read, so a file too big is said so)
        let got = std::fs::File::open(m.dir.join(rel)).and_then(|f| {
            let mut b = Vec::new();
            std::io::Read::read_to_end(&mut std::io::Read::take(f, max + 1), &mut b).map(|_| b)
        });
        let judged = match got {
            Err(e) => Err(e.to_string()),
            Ok(b) if key == "longDescription" => l::check_long_description(&b),
            Ok(b) => l::check_picture(&b).map(|_| ()),
        };
        if let Err(why) = judged {
            report.error("manifest.listing", Some(rel), format!("\"{key}\" is \"{rel}\": {why}"));
        }
    }
}

/// A texture pack's `textures/` (`gfx.textures`, docs/modding/textures.md): each image a PNG or a KTX2 that decodes, as
/// the game decodes it. Whether its name is one of the game's textures needs the game's own files: the game's log says.
fn textures(m: &ModDir, report: &mut Report) {
    const DIR: &str = "textures";
    let root = m.dir.join(DIR);
    if !root.is_dir() {
        return;
    }
    if m.manifest.as_ref().is_ok_and(|man| !man.asks(api::bindings::Permission::GfxTextures)) {
        report.warning("textures", Some(DIR), "the mod does not ask for gfx.textures, so the game reads no textures/");
    }
    let mut stack = vec![root.clone()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            let path = e.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let rel = format!("{DIR}/{}", path.strip_prefix(&root).unwrap_or(&path).display());
            let ext = path.extension().and_then(|x| x.to_str()).map(str::to_ascii_lowercase);
            let Ok(bytes) = std::fs::read(&path) else {
                report.error("textures", Some(&rel), "it cannot be read");
                continue;
            };
            let decoded = match ext.as_deref() {
                Some("png") => content::assets::png::decode_rgba(&bytes, 0).map(|_| ()).map_err(|e| e.to_string()),
                Some("ktx2") => content::assets::ktx2::decode_rgba(&bytes, 0).map(|_| ()).map_err(|e| e.to_string()),
                // (a pack's recipe and notes beside the images)
                Some("json" | "md" | "txt") => Ok(()),
                _ => Err("not a .png or .ktx2 image".to_owned()),
            };
            if let Err(why) = decoded {
                report.error("textures", Some(&rel), why);
            }
        }
    }
}

/// A mod's ExeFS patches (`exefs`, docs/modding/unsafe.md): each `.ips` or `.pchtxt` parsed as the build parses it. Its
/// build id matching the game's main, and its writes clashing with no hook site, need the game's main: the build checks
/// them, and the Mods tab says what applied.
fn exefs(m: &ModDir, report: &mut Report) {
    const DIR: &str = "exefs";
    let Ok(entries) = std::fs::read_dir(m.dir.join(DIR)) else { return };
    if m.manifest.as_ref().is_ok_and(|man| !man.asks(api::bindings::Permission::Exefs)) {
        report.warning("exefs", Some(DIR), "the mod does not ask for exefs, so the build applies no exefs/ patch");
    }
    // (main's image is not known here: any offset a 32-bit IPS can name)
    const SIZE: u64 = 1 << 32;
    let mut names: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    names.sort();
    for path in names {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let rel = format!("{DIR}/{name}");
        let ext = path.extension().and_then(|x| x.to_str()).map(str::to_ascii_lowercase);
        let parsed = match ext.as_deref() {
            Some("ips") => std::fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|b| game_files::patches::parse_ips(&b, SIZE).map(|_| ())),
            Some("pchtxt") => std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| {
                match game_files::patches::parse_pchtxt(&t, SIZE)? {
                    (None, _) => Err("no @nsobid- line: the build cannot tell which game it is for".to_owned()),
                    (Some(_), w) if w.is_empty() => {
                        Err("it writes nothing (no line between @enabled and @disabled)".to_owned())
                    }
                    _ => Ok(()),
                }
            }),
            _ => continue,
        };
        if let Err(why) = parsed {
            report.error("exefs", Some(&rel), why);
        }
    }
}

/// The mod's translations, `strings/<lang>.json` (`longshot/i18n`): each named by a language code and a JSON object of
/// texts, as the game reads them (a file that is not is left out there).
fn strings(m: &ModDir, report: &mut Report) {
    use api::services::i18n;
    let Ok(entries) = std::fs::read_dir(m.dir.join(i18n::STRINGS_DIR)) else { return };
    let mut names: Vec<String> = entries.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect();
    names.sort();
    for name in names {
        let rel = format!("{}/{name}", i18n::STRINGS_DIR);
        let Some(code) = name.strip_suffix(".json") else {
            report.error(
                "strings.file",
                Some(rel.as_str()),
                "not a strings file: strings/ holds <lang>.json files alone",
            );
            continue;
        };
        if !i18n::lang_code_ok(code) {
            report.error(
                "strings.lang",
                Some(rel.as_str()),
                format!("\"{code}\" is not a language code (en, pt-BR, zh-Hans)"),
            );
            continue;
        }
        match std::fs::read(m.dir.join(&rel)).map_err(|e| e.to_string()).and_then(|b| i18n::parse(&b)) {
            Ok(_) => {}
            Err(why) => report.error("strings.json", Some(rel.as_str()), why),
        }
    }
}

/// The mod's typed patches (`patches/`, docs/modding/files.md#typed-patches-changing-keys-not-whole-files): each
/// `.json` file there, at any depth, as the game finds them (a link or a name starting with `.` left out), read as the game reads
/// it. An event flow patch's op that names an id only a later op gives is named too: the game leaves it out (the ops
/// apply in order). What needs the game's own file (its keys, a flow's events) is checked as the game applies it.
fn patches(m: &ModDir, report: &mut Report) {
    const DIR: &str = "patches";
    let mut found = Vec::new();
    patch_files(&m.dir.join(DIR), DIR, 0, &mut found);
    for rel in found {
        // (a file a package leaves out, under node_modules: the game reads it from a folder mod, so it is told, but
        // as a warning: it never stops a package that won't hold it)
        let shipped = files::ships(&rel);
        let mut say = |code: &'static str, text: String| {
            if shipped {
                report.error(code, Some(rel.as_str()), text);
            } else {
                report.warning(code, Some(rel.as_str()), format!("{text} (a package leaves it out)"));
            }
        };
        let text = match read_patch(&m.dir.join(&rel)) {
            Ok(text) => text,
            Err(why) => {
                say("patches.read", why);
                continue;
            }
        };
        match content::patch::Patch::parse(&text) {
            Ok(p) if p.kind == content::patch::PatchKind::Flow => {
                // (a warning: the patch alone can't tell whether the flow has an event of that name)
                for (i, why) in content::evfl::later_ids(&p.ops) {
                    report.warning("patches.flow", Some(rel.as_str()), format!("op {}: {why}", i + 1));
                }
            }
            Ok(_) => {}
            Err(e) => say("patches.json", e.to_string()),
        }
    }
}

/// A typed patch file's bytes, read no further than the game reads one: a file of [`content::patch::MAX`] bytes or
/// more is refused, never read whole.
fn read_patch(path: &Path) -> std::result::Result<Vec<u8>, String> {
    use std::io::Read as _;
    let max = content::patch::MAX;
    let mut text = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(u64::try_from(max).unwrap_or(u64::MAX)).read_to_end(&mut text))
        .map_err(|e| format!("cannot be read: {e}"))?;
    if text.len() >= max {
        return Err(format!("is {} KiB or more, which the game refuses (a patch is under {max} bytes)", max / 1024));
    }
    Ok(text)
}

/// The typed patch files under `dir` (its path in the mod's folder: `rel`), as the game's loader lists them: `.json`
/// files (any case) at any depth to 16, a link or a name starting with `.` left out, in name order.
fn patch_files(dir: &Path, rel: &str, depth: usize, out: &mut Vec<String>) {
    if depth > 16 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    // (a link is left out, as the game's loader lists none)
    let mut entries: Vec<(String, bool, bool)> = entries
        .filter_map(|e| {
            let e = e.ok()?;
            let ty = e.file_type().ok()?;
            Some((e.file_name().into_string().ok()?, ty.is_dir(), ty.is_file()))
        })
        .filter(|(n, ..)| !n.starts_with('.'))
        .collect();
    entries.sort();
    for (name, is_dir, is_file) in entries {
        let sub = format!("{rel}/{name}");
        if is_dir {
            patch_files(&dir.join(&name), &sub, depth + 1, out);
        } else if is_file && name.to_ascii_lowercase().ends_with(".json") {
            out.push(sub);
        }
    }
}

/// The Menu themes the mod adds (`themes`): each file there and a theme as the game reads it.
fn themes(m: &ModDir, report: &mut Report) {
    let Ok(manifest) = m.manifest.as_ref() else { return };
    for rel in &manifest.themes {
        let read = std::fs::read_to_string(m.dir.join(rel)).map_err(|e| e.to_string());
        if let Err(why) = read.and_then(|text| game_ui::theme::parse(&text)) {
            report.error("themes.file", Some(rel), why);
        }
    }
}

/// The texts of the game languages the mod adds (`gameLanguages`, `languages/<id>/<message file>.json`): each folder a
/// language the manifest declares, each file a message file's (`.msbt.json`) JSON object of texts by label, each text
/// with tags as the game reads them. The labels are not checked: that needs the player's game.
fn game_languages(m: &ModDir, report: &mut Report) {
    use api::loader::language;
    let declared: Vec<String> =
        m.manifest.as_ref().map(|man| man.game_languages.iter().map(|l| l.id.clone()).collect()).unwrap_or_default();
    let root = m.dir.join(language::DIR);
    let mut dirs: Vec<String> = std::fs::read_dir(&root)
        .map(|es| es.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect())
        .unwrap_or_default();
    dirs.sort();
    for id in &declared {
        if !dirs.iter().any(|d| d == id) {
            report.warning(
                "languages.missing",
                Some(&language::rel(id)),
                format!("the game language {id} has no folder of texts: it is played in its base as the game has it"),
            );
        }
    }
    for d in dirs {
        let rel = language::rel(&d);
        if !root.join(&d).is_dir() {
            report.error("languages.file", Some(&rel), "languages/ holds a folder for each game language alone");
            continue;
        }
        if !declared.contains(&d) {
            report.error(
                "languages.undeclared",
                Some(&rel),
                format!(
                    "no game language of the manifest's (gameLanguages) has the id \"{d}\": its texts are never applied"
                ),
            );
            continue;
        }
        let mut files = Vec::new();
        walk_files(&root.join(&d), "", &mut files);
        files.sort();
        for f in files {
            let rel = format!("{rel}/{f}");
            let Some(member) = f.strip_suffix(".json").filter(|m| m.ends_with(".msbt")) else {
                report.error("languages.file", Some(&rel), "not a message file's texts (<name>.msbt.json)");
                continue;
            };
            let made = std::fs::read(m.dir.join(&rel))
                .map_err(|e| e.to_string())
                .and_then(|b| language::made("Mals/USen.Product.110.sarc.zs", member, &b));
            let made = match made {
                Ok(made) => {
                    for why in made.left_out {
                        report.error("languages.json", Some(&rel), why);
                    }
                    made.patches
                }
                Err(why) => {
                    report.error("languages.json", Some(&rel), why);
                    continue;
                }
            };
            for p in &made {
                match content::patch::Patch::parse(p) {
                    Ok(p) => {
                        for op in &p.ops {
                            let text = op.value.as_ref().and_then(content::json::Json::as_str).unwrap_or_default();
                            if let Err(e) = content::text::tagged_check(text) {
                                let label = op.key.as_deref().unwrap_or_default();
                                report.error("languages.text", Some(&rel), format!("\"{label}\": {e}"));
                            }
                        }
                    }
                    Err(e) => report.error("languages.text", Some(&rel), e.to_string()),
                }
            }
        }
    }
}

/// Each file under `dir`, by its path from it (`/` between folders).
fn walk_files(dir: &std::path::Path, rel: &str, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let sub = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        if e.path().is_dir() {
            walk_files(&e.path(), &sub, out);
        } else {
            out.push(sub);
        }
    }
}

/// A declarations file without its first comment lines (which name the tool that wrote it).
fn body(text: &str) -> String {
    text.lines().skip_while(|l| l.starts_with("//")).map(|l| format!("{}\n", l.trim_end())).collect()
}

/// A library's `mod.d.ts`, when it has one, against what `mod types --lib` makes now: a stale one tells dependents
/// types the library no longer has.
fn declarations(m: &ModDir, report: &mut Report) {
    let file = crate::declarations::FILE;
    let Ok(have) = std::fs::read_to_string(m.dir.join(file)) else { return };
    let Ok(man) = &m.manifest else { return };
    match crate::declarations::of_mod(&m.dir, man) {
        Ok(Ok(fresh)) if body(&fresh) == body(&have) => {}
        Ok(Ok(_)) => report.error(
            "declarations.stale",
            Some(file),
            "not what the exports' types say now: run Longshot.exe mod types --lib",
        ),
        Ok(Err(problems)) => report.error(
            "declarations.stale",
            Some(file),
            format!(
                "cannot be made again from the exports ({}): fix them, then run Longshot.exe mod types --lib",
                problems.join("; ")
            ),
        ),
        Err(e) => report.error("declarations.stale", Some(file), format!("{e}: mod types --lib writes it")),
    }
}

/// A built-in mod of a checkout (`game/mods/<name>`), into `report`, as the build takes it: a script one by the system
/// mods' reader and every rule of [`check`]; a Rust one (a folder with a `Cargo.toml`) by
/// `api::manifest::native`, and its own `sites.toml` as the game's table of sites (the core's format, not a player's).
pub(crate) fn check_built_in(dir: &Path, report: &mut Report) -> Result<()> {
    let name = api::manifest::file::NAME;
    if !api::manifest::file::has(dir) {
        return Err(Error::Failed(format!("{}: no {name}", dir.display())));
    }
    let file = dir.join(name);
    let text = std::fs::read_to_string(&file).map_err(|e| Error::io(&file, e))?;
    // (each built-in mod says what it does, its settings, permissions and sites, and how to test it)
    if !dir.join("README.md").is_file() {
        report.error(
            "readme",
            None,
            "a built-in mod has a README.md: what it does, its settings, permissions and sites, how to test it",
        );
    }
    let rust = dir.join("Cargo.toml").is_file();
    if !rust {
        return check(&ModDir::open_as(dir, api::manifest::Reader::System)?, report);
    }
    if let Err(e) = api::manifest::native::parse(&text) {
        report.error("manifest", Some(name), moddir::refusal(&e));
    }
    const SITES: &str = "sites.toml";
    let sites = dir.join(SITES);
    if sites.is_file() {
        let text = std::fs::read_to_string(&sites).map_err(|e| Error::io(&sites, e))?;
        if let Err(e) = sites::parse_definitions(&text, SITES) {
            report.error("sites", Some(SITES), e.to_string());
        }
    }
    Ok(())
}

/// A module's source, or why the game would not take it.
fn source(f: &Shipped) -> Result<String, String> {
    let len = std::fs::metadata(&f.path).map_err(|e| e.to_string())?.len();
    if len > SOURCE_MAX {
        return Err(format!("{len} bytes: a module is at most {SOURCE_MAX}"));
    }
    let bytes = std::fs::read(&f.path).map_err(|e| e.to_string())?;
    match String::from_utf8(bytes) {
        Ok(s) if !s.contains('\0') => Ok(s),
        _ => Err("not UTF-8 text (a module is JavaScript or TypeScript source; bytecode is never loaded)".into()),
    }
}

/// Every module the mod ships compiled as the game compiles it.
fn compile(shipped: &[Shipped], report: &mut Report) {
    for f in shipped.iter().filter(|f| lint::is_module(&f.rel)) {
        let src = match source(f) {
            Ok(s) => s,
            Err(why) => {
                report.error("compile", Some(&f.rel), why);
                continue;
            }
        };
        let failed = if script::modules::is_ts(&f.rel) {
            script::ts::transform_caught(&src, &f.rel, f.rel.ends_with(".tsx")).err()
        } else {
            script::ts::syntax_error(&src, &f.rel)
        };
        if let Some(e) = failed {
            report.compiler("compile", &f.rel, &e);
        }
    }
}

/// The modules reached from `start` linked as the game links them. `content`: the content module's, which imports
/// fewer of the API and no other mod (spec 6.2).
fn link(m: &ModDir, shipped: &[Shipped], start: &str, content: bool, report: &mut Report) {
    let names: BTreeSet<&str> = shipped.iter().map(|f| f.rel.as_str()).collect();
    let mut seen = BTreeSet::from([start.to_owned()]);
    let mut queue = VecDeque::from([start.to_owned()]);
    while let Some(rel) = queue.pop_front() {
        let Ok(src) = std::fs::read_to_string(m.dir.join(&rel)) else { continue };
        // (a module that does not parse is the compile's to say)
        let Ok(scan) = Scan::read(&src, &rel) else { continue };
        for imp in scan.imports.iter().filter(|i| !i.type_only) {
            let spec = imp.specifier.as_str();
            let at = scan.pos(imp.at);
            let mut refuse = |text: String| report.at(Severity::Error, "link", &rel, at, text);
            if spec == "longshot" || spec.starts_with("longshot/") {
                if content && lint::api_module(spec) && !script::modules::content_module(spec) {
                    refuse(format!(
                        "imports \"{spec}\" in the content module: it runs before the game, with no game API; it \
                         imports \"longshot\", \"longshot/log\", \"longshot/content\", \"longshot/settings\", \
                         \"longshot/files\" and its mod's own files (spec 6.2)"
                    ));
                }
                continue;
            }
            if spec.starts_with("@oxc-project/runtime/") && script::ts::helper(spec).is_some() {
                continue;
            }
            if spec.starts_with("mod:") {
                if content {
                    refuse(format!("imports \"{spec}\" in the content module: no other mod runs yet (spec 6.2)"));
                }
                continue;
            }
            if !spec.starts_with("./") && !spec.starts_with("../") {
                refuse(format!(
                    "imports \"{spec}\": a mod imports the API's modules (\"longshot/game\"), its own files by relative \
                     path (\"./x.js\"), and nothing else (spec 7.2): copy an npm package into the mod first (mod \
                     vendor)"
                ));
                continue;
            }
            let path = match script::modules::resolve_relative(&format!("/{rel}"), spec) {
                Ok(p) => script::modules::find_module(p.trim_start_matches('/'), |f| names.contains(f)),
                Err(why) => {
                    refuse(why);
                    continue;
                }
            };
            if imp.json || path.ends_with(".json") {
                continue; // (the data's checks are lint's)
            }
            if !lint::is_module(&path) {
                refuse(format!(
                    "imports \"{spec}\": a module is a .js, .mjs, .ts, .tsx or .mts file (or a .json one, imported \
                     with {{ type: \"json\" }})"
                ));
            } else if !names.contains(path.as_str()) {
                refuse(if m.dir.join(&path).is_file() {
                    format!("imports \"{spec}\" ({path}), which a package leaves out (a test or types only)")
                } else {
                    format!("imports \"{spec}\": no such file in the mod ({path})")
                });
            } else if seen.insert(path.clone()) {
                queue.push_back(path);
            }
        }
    }
}

/// The file a model names (by a path relative to its own folder) inside the mod's folder `root`, or `None` when it
/// would be outside.
fn inside(root: &Path, model_dir: &Path, uri: &str) -> Option<PathBuf> {
    let mut out = model_dir.strip_prefix(root).ok()?.to_path_buf();
    for c in Path::new(uri).components() {
        match c {
            Component::Normal(p) => out.push(p),
            Component::ParentDir if out.pop() => {}
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(root.join(out))
}

/// The mod's images and models, as the game reads them.
fn assets(m: &ModDir, shipped: &[Shipped], report: &mut Report) {
    for f in shipped {
        let lower = f.rel.to_ascii_lowercase();
        let png = lower.ends_with(".png");
        if !png && !lower.ends_with(".gltf") && !lower.ends_with(".glb") {
            continue;
        }
        let Ok(bytes) = std::fs::read(&f.path) else { continue };
        if png {
            if let Err(e) = content::assets::png::decode_rgba(&bytes, 4096) {
                report.error(
                    "asset.png",
                    Some(&f.rel),
                    format!("{e} (an image the game takes is a PNG of 1 to 4096 pixels a side)"),
                );
            }
            continue;
        }
        // (a glTF with no mesh is an animation's source, not a model the world layer draws)
        let has_mesh = if bytes.starts_with(b"glTF") {
            bytes.windows(8).any(|w| w == b"\"meshes\"")
        } else {
            serde_json::from_slice::<serde_json::Value>(&bytes).is_ok_and(|v| v.get("meshes").is_some())
        };
        if !has_mesh {
            continue;
        }
        let model_dir = f.path.parent().unwrap_or(&m.dir).to_path_buf();
        let mut external = |uri: &str, max: usize| -> Result<Vec<u8>, String> {
            let p = inside(&m.dir, &model_dir, uri).ok_or_else(|| format!("{uri}: outside the mod's folder"))?;
            let len = std::fs::metadata(&p).map_err(|e| format!("{uri}: {e}"))?.len();
            if len > max as u64 {
                return Err(format!("{uri}: {len} bytes, more than the {max} it may have"));
            }
            std::fs::read(&p).map_err(|e| format!("{uri}: {e}"))
        };
        let limits = content::assets::gltf::Limits::default();
        if let Err(e) = content::assets::gltf::read(&bytes, &mut external, &limits) {
            report.error("asset.gltf", Some(&f.rel), format!("{e} (a model as the world layer reads it)"));
        }
    }
}

/// The mod's rules (`rules.toml`), by the game's own reader and checks: each against its site's arguments, the
/// mod's snapshot and the permissions its `mod.toml` asks for.
fn rules(m: &ModDir, report: &mut Report) {
    let file = site_table::rules::FILE;
    let path = m.dir.join(file);
    if !path.is_file() {
        return;
    }
    let Ok(text) = std::fs::read_to_string(&path) else {
        report.error("rules", Some(file), "not UTF-8 text");
        return;
    };
    let defs = match site_table::rules::parse(&text) {
        Ok(d) => d,
        Err(e) => {
            report.error("rules", Some(file), e);
            return;
        }
    };
    let Ok(man) = &m.manifest else { return };
    // (a sites.toml the builder's reader refuses: `sites` reports it, and a rule naming no site of the game's is not
    // told again that there is no such site)
    let own = own_rule_sites(m);
    let table_bad = own.is_none();
    let own = own.unwrap_or_default();
    // (a cell for the snapshot's checks, let go after)
    let snap = if man.snapshot.is_empty() { None } else { game_sites::snapshot::claim(man.snapshot.words()) };
    for (i, d) in defs.iter().enumerate() {
        if table_bad && game_sites::SiteId::by_name(&d.site).is_none() {
            continue;
        }
        let compiled = match own.iter().find(|(name, _)| *name == d.site) {
            None => game_sites::program::compile(&man.id, d, &man.snapshot, snap),
            Some((_, RuleSite::Engine(target))) => {
                let d = site_table::rules::RuleDef { site: target.clone(), ..d.clone() };
                game_sites::program::compile(&man.id, &d, &man.snapshot, snap)
            }
            Some((_, RuleSite::Function)) => {
                Err(format!("{} is a function of sites.toml (called with hooks.call), not a hook site", d.site))
            }
            Some((_, RuleSite::Data)) => Err(format!(
                "the site {} is a data rule: its slot applies the value setValue sets, and takes no rules",
                d.site
            )),
            // (checked against each build's arguments: an entry may move them to other registers, which a rule naming
            // a register sees, and a row without `args` names them in each entry)
            Some((_, RuleSite::Own(layouts))) => own_compiled(&man.id, d, layouts, &man.snapshot, snap),
        };
        match compiled {
            Ok(c) => {
                let need = c.tier().permission();
                if !held_by_name(need).iter().any(|p| man.asks(*p)) {
                    report.error(
                        "rules.permission",
                        Some(file),
                        format!("rule {} (site {}) needs {need}, and mod.toml does not ask for it", i + 1, d.site),
                    );
                }
            }
            Err(e) => report.error("rules", Some(file), format!("rule {} (site {}): {e}", i + 1, d.site)),
        }
    }
    if let Some(s) = snap {
        game_sites::snapshot::release(s);
    }
}

/// What a rule can find under one of the names of the mod's `sites.toml`.
enum RuleSite {
    /// A site of the mod's own (its slot a stand-in: the build gives it one), as each build has it: which build (its
    /// `builds` key, or `None` for every other, by the signature or the row alone) and its arguments there.
    Own(Vec<(Option<String>, game_sites::program::OwnSite)>),
    /// A row hooking one of the game's sites by name: that site.
    Engine(String),
    /// A data rule (its slot applies `setValue`'s value).
    Data,
    /// A function to call.
    Function,
}

/// The names of the mod's `sites.toml` a rule may name, by the builder's reader (none for a built-in mod, whose sites
/// are the game's own table), or `None` when its `sites.toml` is there and the reader refuses it (`sites` says why).
fn own_rule_sites(m: &ModDir) -> Option<Vec<(String, RuleSite)>> {
    use sites::modsites::ModSite;
    let path = m.dir.join("sites.toml");
    if m.manifest.as_ref().is_ok_and(|man| man.id.starts_with("system/")) || !path.is_file() {
        return Some(Vec::new());
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let rows = sites::modsites::parse_mod_table(&text, "sites.toml").ok()?;
    let form = |s: &site_table::table::Site| {
        let answers = s.code().is_some_and(|c| {
            c.can_return || matches!(c.form, site_table::table::Form::Branch | site_table::table::Form::Allow)
        });
        game_sites::program::OwnSite {
            name: s.name.clone(),
            slot: 0,
            args: s.args.clone(),
            serial: s.thread == site_table::table::Thread::Serial,
            answers,
        }
    };
    Some(
        rows.iter()
            .map(|r| {
                let what = match r {
                    ModSite::Engine { target, .. } => RuleSite::Engine(target.clone()),
                    ModSite::Function { .. } => RuleSite::Function,
                    ModSite::Own { site, .. } if site.shape == site_table::table::Shape::Data => RuleSite::Data,
                    ModSite::Own { site, row } => RuleSite::Own(own_layouts(r, site, row, &form)),
                };
                (r.name().to_owned(), what)
            })
            .collect(),
    )
}

/// A site of the mod's own as each build has it: each `builds` entry's (`in_build` of its key), and the signature's
/// for any other build (or the row's alone, with neither). A build the reader refuses is `sites`' to report.
fn own_layouts(
    r: &sites::modsites::ModSite,
    site: &site_table::table::Site,
    row: &toml::Table,
    form: &dyn Fn(&site_table::table::Site) -> game_sites::program::OwnSite,
) -> Vec<(Option<String>, game_sites::program::OwnSite)> {
    let keys: Vec<String> =
        row.get("builds").and_then(toml::Value::as_table).map(|b| b.keys().cloned().collect()).unwrap_or_default();
    let mut out: Vec<(Option<String>, game_sites::program::OwnSite)> =
        keys.iter().filter_map(|key| r.in_build(key).ok().map(|(s, _)| (Some(key.clone()), form(&s)))).collect();
    if keys.is_empty() || site_table::table::found_alone(row).is_some() {
        out.push((None, form(site)));
    }
    out
}

/// A rule at a site of the mod's own compiled against each of its builds' arguments: the first refusal, naming the
/// build of a `builds` entry (and the signature's when the row has entries too), else the compile that needs the
/// highest tier.
fn own_compiled(
    owner: &str,
    d: &site_table::rules::RuleDef,
    layouts: &[(Option<String>, game_sites::program::OwnSite)],
    layout: &site_table::snapshot::Layout,
    snap: Option<game_sites::snapshot::SnapshotId>,
) -> Result<game_sites::program::Compiled, String> {
    let mut best: Option<game_sites::program::Compiled> = None;
    for (build, o) in layouts {
        let c =
            game_sites::program::compile_own(owner, d, std::slice::from_ref(o), layout, snap).map_err(
                |e| match build {
                    Some(key) => format!("build {key}: {e}"),
                    None if layouts.len() > 1 => format!("the builds its signature finds it in: {e}"),
                    None => e,
                },
            )?;
        if best.as_ref().is_none_or(|b| c.tier() > b.tier()) {
            best = Some(c);
        }
    }
    best.ok_or_else(|| format!("no game build places the site {}", d.site))
}

/// The mod's own hook sites, by the builder's reader of `sites.toml`.
fn sites(m: &ModDir, report: &mut Report) {
    const FILE: &str = "sites.toml";
    let path = m.dir.join(FILE);
    if !path.is_file() {
        return;
    }
    let Ok(text) = std::fs::read_to_string(&path) else {
        report.error("sites", Some(FILE), "not UTF-8 text");
        return;
    };
    // (a built-in mod's sites are the game's own table, in the core's format, placed with the core's: not a player's)
    if m.manifest.as_ref().is_ok_and(|man| man.id.starts_with("system/")) {
        if let Err(e) = sites::parse_definitions(&text, FILE) {
            report.error("sites", Some(FILE), e.to_string());
        }
        return;
    }
    match sites::modsites::parse_mod_table(&text, FILE) {
        Ok(rows) => {
            let Ok(man) = &m.manifest else { return };
            for need in sites::modsites::table_permissions(&rows) {
                // (itself, or for a hooks tier one above it)
                let itself = api::bindings::Permission::by_name(need).is_some_and(|p| man.asks(p));
                if itself || held_by_name(need).iter().any(|p| man.asks(*p)) {
                    continue;
                }
                let n = rows.iter().filter(|r| r.tier() == need).count();
                let s = if n == 1 { "" } else { "s" };
                let (what, user) = match need {
                    sites::modsites::HOOKS_CALL => (format!("{n} function{s} to call"), "calling"),
                    "hooks.unsafe" => (format!("{n} site{s} of the mod's own"), "a listener of"),
                    _ => (format!("{n} row{s} naming the game's sites"), "a listener of"),
                };
                report.error(
                    "sites.permission",
                    Some(FILE),
                    format!("{what}, and mod.toml does not ask for {need}, the permission {user} them needs"),
                );
            }
        }
        Err(e) => {
            let text = match &e.site {
                Some(site) => format!("site {site}: {}", e.what),
                None => e.what.clone(),
            };
            report.error("sites", Some(FILE), text);
        }
    }
}

/// The types (`--types`): the API's types written, then `tsgo --noEmit -p .` in the mod, its errors as findings. Whether
/// `tsgo` was there.
fn types(m: &ModDir, report: &mut Report) -> Result<bool> {
    crate::apitypes::write(&m.dir, m.manifest.as_ref().ok())?;
    let Some(tsgo) = find_tsgo(&m.dir) else { return Ok(false) };
    let run = std::process::Command::new(&tsgo)
        .args(["--noEmit", "--pretty", "false", "-p", "."])
        .current_dir(&m.dir)
        .output()
        .map_err(|e| Error::Failed(format!("{}: did not start: {e}", tsgo.display())))?;
    let text = String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    let mut said = false;
    for line in text.lines() {
        if let Some((file, pos, code, msg)) = tsc_line(line) {
            let file = Path::new(file)
                .strip_prefix(&m.dir)
                .map_or_else(|_| file.replace('\\', "/"), |p| p.to_string_lossy().replace('\\', "/"));
            report.at(Severity::Error, "types", &file, pos, format!("{msg} ({code})"));
            said = true;
        }
    }
    if !run.status.success() && !said {
        report.error("types", None, format!("tsgo --noEmit failed: {}", text.trim()));
    }
    Ok(true)
}

/// A line of tsc's plain output, `file(line,col): error TS2322: text`: the file, the place, the code and the text.
fn tsc_line(line: &str) -> Option<(&str, Pos, &str, &str)> {
    let (head, rest) = line.split_once("): error ")?;
    let (file, place) = head.rsplit_once('(')?;
    let (l, c) = place.split_once(',')?;
    let (code, msg) = rest.split_once(": ")?;
    Some((file, Pos { line: l.trim().parse().ok()?, col: c.trim().parse().ok()? }, code, msg))
}

/// TypeScript 7's `tsgo`: the mod's own (`node_modules/.bin`), else the first on the PATH.
fn find_tsgo(dir: &Path) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) { &["tsgo.exe", "tsgo.cmd"] } else { &["tsgo"] };
    let local = dir.join("node_modules").join(".bin");
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::iter::once(local)
        .chain(std::env::split_paths(&path))
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
}

/// The permissions whose grant holds the hooks tier named `name` ([`api::manifest::permission::held_by`]); none for
/// another name.
fn held_by_name(name: &str) -> &'static [api::bindings::Permission] {
    api::bindings::Permission::by_name(name).map_or(&[], api::manifest::permission::held_by)
}
#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::cx::OutputMode;
    use crate::lint::test_mod;
    use crate::testing::{FakeBuilder, Scratch};

    /// `check`'s findings of the mod at `dir`, each as `<code> <file>:<line>: <text>`.
    fn check_of(dir: &Path) -> Vec<String> {
        findings_of(dir, Severity::Error)
    }

    fn findings_of(dir: &Path, severity: Severity) -> Vec<String> {
        let m = ModDir::open(dir).expect("a mod");
        let mut r = Report::default();
        check(&m, &mut r).expect("checked");
        r.findings
            .iter()
            .filter(|f| f.severity == severity)
            .map(|f| {
                let line = f.line.map(|l| format!(":{l}")).unwrap_or_default();
                format!("{} {}{line}: {}", f.code, f.file.as_deref().unwrap_or("-"), f.text)
            })
            .collect()
    }

    fn has(all: &[String], pieces: &[&str]) -> bool {
        all.iter().any(|l| pieces.iter().all(|p| l.contains(p)))
    }

    #[test]
    fn every_built_in_mod_passes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/mods");
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
            .expect("game/mods")
            .flatten()
            .map(|e| e.path())
            .filter(|d| api::manifest::file::has(d))
            .collect();
        dirs.sort();
        assert!(dirs.len() >= 16, "{} built-in mods", dirs.len());
        let mut failed = Vec::new();
        for d in &dirs {
            let mut r = Report::default();
            check_built_in(d, &mut r).expect("checked");
            for f in r.findings.iter().filter(|f| f.severity == Severity::Error) {
                failed.push(format!("{}: {} {}: {}", d.display(), f.code, f.file.as_deref().unwrap_or("-"), f.text));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    #[test]
    fn a_built_in_mod_is_checked_in_game_mods_and_its_id_refused_elsewhere() {
        let mods = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/mods");
        let fov = mods.join("fov");
        assert!(moddir::is_built_in(&fov), "{} is a built-in mod's folder", fov.display());
        let mut r = Report::default();
        check_built_in(&fov, &mut r).expect("checked");
        assert_eq!(r.count(Severity::Error), 0, "game/mods/fov has problems");
        // (the same folder copied out of game/mods/ is a player's, and a player's mod may not claim a system/ id)
        let s = Scratch::new("check-system-id");
        let copy = s.path().join("fov");
        std::fs::create_dir_all(&copy).expect("copy dir");
        let name = api::manifest::file::NAME;
        std::fs::copy(fov.join(name), copy.join(name)).expect("the manifest");
        assert!(!moddir::is_built_in(&copy));
        let m = ModDir::open(&copy).expect("a mod folder");
        assert!(m.manifest.is_err(), "a player's folder claiming system/fov is refused");
    }

    #[test]
    fn every_example_passes_but_the_one_that_breaks_every_rule() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/modding/examples");
        let mut mods = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(d) = stack.pop() {
            if api::manifest::file::has(&d) {
                mods.push(d);
                continue;
            }
            for e in std::fs::read_dir(&d).expect("the examples").flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if e.path().is_dir() && name != "node_modules" && name != "variants" && !name.starts_with('.') {
                    stack.push(e.path());
                }
            }
        }
        assert!(mods.len() >= 30, "{} examples", mods.len());
        let mut failed = Vec::new();
        for d in &mods {
            let errors = check_of(d);
            let name = d.strip_prefix(&root).unwrap_or(d).display().to_string();
            // (misbehaving breaks the API's rules at run time on purpose, for the tests of the game's limits)
            if name == "misbehaving" {
                continue;
            }
            if !errors.is_empty() {
                failed.push(format!("{name}:\n  {}", errors.join("\n  ")));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    #[test]
    fn a_module_that_does_not_compile_is_named_where_the_game_names_it() {
        let s = test_mod(
            "check-compile",
            json!({"entry": "src/main.ts"}),
            &[
                ("src/main.ts", "import { helper } from \"./util.js\";\nhelper();\n"),
                ("src/util.ts", "export function helper(): void {\n  let x: number = ;\n}\n"),
            ],
        );
        let e = check_of(s.path());
        assert!(has(&e, &["compile src/util.ts:2:"]), "{e:#?}");
        assert!(!has(&e, &["link"]), "./util.js is ./util.ts: {e:#?}");
    }

    #[test]
    fn the_link_follows_the_games_rules() {
        let s = test_mod(
            "check-link",
            json!({
                "entry": "src/main.ts", "content": "src/content.ts", "permissions": ["state.read", "content.add"],
                "multiplayer": "all",
            }),
            &[
                (
                    "src/main.ts",
                    "import { a } from \"./a.js\";\nimport x from \"lodash\";\nimport { b } from \"./gone.js\";\nimport \"./view.js\";\nexport { a, x, b };\n",
                ),
                ("src/a.ts", "export const a: number = 1;\n"),
                ("src/view.tsx", "import { Text } from \"longshot/ui\";\nexport const v = <Text>hi</Text>;\n"),
                (
                    "src/content.ts",
                    "import game from \"longshot/game\";\nimport log from \"longshot/log\";\nlog.info(String(game));\n",
                ),
            ],
        );
        let e = check_of(s.path());
        assert!(has(&e, &["link src/main.ts:2", "\"lodash\"", "mod vendor"]), "{e:#?}");
        assert!(has(&e, &["link src/main.ts:3", "no such file", "src/gone.js"]), "{e:#?}");
        assert!(has(&e, &["link src/content.ts:1", "in the content module"]), "{e:#?}");
        assert!(!has(&e, &["src/content.ts:2"]), "{e:#?}");
        assert!(!has(&e, &["compile"]), "the .tsx compiles: {e:#?}");
    }

    #[test]
    fn the_entry_must_be_there_and_ship() {
        let s = test_mod("check-entry", json!({"entry": "src/main.test.ts"}), &[("src/main.test.ts", "export {};\n")]);
        assert!(has(&check_of(s.path()), &["manifest.module", "a package leaves out"]));
        let s = test_mod("check-entry-gone", json!({"entry": "src/none.ts"}), &[]);
        assert!(has(&check_of(s.path()), &["manifest.module", "no such file"]));
    }

    #[test]
    fn the_listing_must_ship_and_be_pictures_and_markdown() {
        use api::manifest::listing::LONG_DESCRIPTION_MAX;
        let png = |w: u32, h: u32| {
            let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
            b.extend_from_slice(&w.to_be_bytes());
            b.extend_from_slice(&h.to_be_bytes());
            b.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]); // (and the CRC)
            b
        };
        let jpeg: &[u8] = &[0xFF, 0xD8, 0xFF, 0xC0, 0, 11, 8, 4, 56, 7, 128, 1, 1, 0x11, 0];
        let man = json!({"icon": "media/icon.png", "images": ["media/cover.jpg"], "longDescription": "DESCRIPTION.md"});
        let s = test_mod("check-listing", man, &[("DESCRIPTION.md", "# Hi\n")]);
        std::fs::create_dir_all(s.path().join("media")).unwrap();
        std::fs::write(s.path().join("media/icon.png"), png(512, 512)).unwrap();
        std::fs::write(s.path().join("media/cover.jpg"), jpeg).unwrap();
        let all = check_of(s.path());
        assert!(!has(&all, &["manifest.listing"]), "{all:#?}");

        // (bad magic, too small, too big, not UTF-8, missing, left out of a package)
        std::fs::write(s.path().join("media/icon.png"), b"GIF89a, not a picture").unwrap();
        std::fs::write(s.path().join("media/cover.jpg"), png(8, 8)).unwrap();
        std::fs::write(s.path().join("DESCRIPTION.md"), b"\xff\xfe").unwrap();
        let all = check_of(s.path());
        assert!(has(&all, &["manifest.listing", "media/icon.png", "\"icon\"", "PNG or a JPEG"]), "{all:#?}");
        assert!(has(&all, &["manifest.listing", "media/cover.jpg", "\"images\"", "16 to 4096"]), "{all:#?}");
        assert!(has(&all, &["manifest.listing", "DESCRIPTION.md", "\"longDescription\"", "UTF-8"]), "{all:#?}");
        let mut big = png(64, 64);
        big.resize(5 << 20, 0);
        std::fs::write(s.path().join("media/icon.png"), big).unwrap();
        std::fs::write(s.path().join("DESCRIPTION.md"), vec![b'a'; usize::try_from(LONG_DESCRIPTION_MAX).unwrap() + 1])
            .unwrap();
        let all = check_of(s.path());
        assert!(has(&all, &["\"icon\"", "4 MiB"]), "{all:#?}");
        assert!(has(&all, &["\"longDescription\"", "64 KiB"]), "{all:#?}");

        let s = test_mod(
            "check-listing-gone",
            json!({"icon": "media/none.png", "images": [".hidden/cover.png"]}),
            &[(".hidden/cover.png", "x")],
        );
        let all = check_of(s.path());
        assert!(
            has(&all, &["manifest.listing", "\"icon\" is \"media/none.png\", and there is no such file"]),
            "{all:#?}"
        );
        assert!(has(&all, &["manifest.listing", "\".hidden/cover.png\", which a package leaves out"]), "{all:#?}");
    }

    #[test]
    fn game_language_texts_are_checked_as_the_game_reads_them() {
        let s = test_mod(
            "check-languages",
            json!({"gameLanguages": [
                {"id": "en-US-x-retold", "name": "English (Retold)", "base": "en-US"},
                {"id": "sv", "name": "Svenska", "base": "en-GB"},
            ]}),
            &[
                ("languages/en-US-x-retold/ActorMsg/Npc.msbt.json", "{\"Hello\": \"Hi,\\n{{Link}}!\"}"),
                ("languages/en-US-x-retold/ActorMsg/Bad.msbt.json", "{\"Hello\": \"{bold}\"}"),
                ("languages/en-US-x-retold/ActorMsg/Num.msbt.json", "{\"Hello\": 1}"),
                ("languages/en-US-x-retold/notes.txt", "hi"),
                ("languages/fr-x-other/A.msbt.json", "{}"),
            ],
        );
        let e = check_of(s.path());
        assert!(!has(&e, &["Npc.msbt.json"]), "a good file: {e:#?}");
        assert!(has(&e, &["languages.text", "Bad.msbt.json", "{bold}"]), "{e:#?}");
        assert!(has(&e, &["languages.json", "Num.msbt.json"]), "{e:#?}");
        assert!(has(&e, &["languages.file", "notes.txt"]), "{e:#?}");
        assert!(has(&e, &["languages.undeclared", "fr-x-other"]), "{e:#?}");
        assert!(!has(&e, &["languages/sv"]), "a language with no texts is a warning alone: {e:#?}");
    }

    #[test]
    fn strings_files_are_checked_as_the_game_reads_them() {
        let s = test_mod(
            "check-strings",
            json!({}),
            &[
                ("strings/en.json", "{\"hello\": \"Hello\", \"menu\": {\"close\": \"Close\"}}"),
                ("strings/pt-BR.json", "{\"hello\": 1}"),
                ("strings/english.txt", "hi"),
                ("strings/x_y.json", "{}"),
            ],
        );
        let e = check_of(s.path());
        assert!(!has(&e, &["strings/en.json"]), "a good file: {e:#?}");
        assert!(has(&e, &["strings.json strings/pt-BR.json"]), "a number is no text: {e:#?}");
        assert!(has(&e, &["strings.file strings/english.txt"]), "{e:#?}");
        assert!(has(&e, &["strings.lang strings/x_y.json"]), "{e:#?}");
    }

    #[test]
    fn typed_patches_are_read_as_the_game_reads_them_and_a_flow_ops_order_is_checked() {
        let flow = |ops: &str| format!(r#"{{"target": "Event/EventFlow/A.bfevfl.zs", "flow": [{ops}]}}"#);
        let (first, second) = (
            r#"{"op": "action", "id": "First", "actor": "A", "action": "B", "next": "Second"}"#,
            r#"{"op": "action", "id": "Second", "actor": "A", "action": "B", "next": "Event1"}"#,
        );
        let s = test_mod(
            "check-patches",
            json!({}),
            &[
                (
                    "patches/Life/Octorok.json",
                    r#"{"target": "Life/A.bgyml", "ops": [{"op": "set", "path": "N", "value": 1}]}"#,
                ),
                ("patches/Event/Good.json", &flow(&format!("{second}, {first}"))),
                ("patches/Event/Order.JSON", &flow(&format!("{first}, {second}"))),
                ("patches/Deep/Broken.json", r#"{"target": "Event/EventFlow/A.bfevfl.zs", "flow": [{"op": "bogus"}]}"#),
                ("patches/NoJson.json", "{"),
                ("patches/.hidden/Broken.json", "{"),
                ("patches/notes.txt", "not a patch"),
                ("patches/node_modules/dep/package.json", "{\"name\": \"dep\"}"),
            ],
        );
        // (over the game's limit: refused before it is read whole)
        let big = format!(r#"{{"target": "Life/A.bgyml", "ops": [], "pad": "{}"}}"#, "x".repeat(content::patch::MAX));
        std::fs::write(s.path().join("patches/Big.json"), big).unwrap();
        let e = check_of(s.path());
        let w = findings_of(s.path(), Severity::Warning);
        assert!(!has(&e, &["patches/Life/Octorok.json"]), "a good patch: {e:#?}");
        assert!(!has(&e, &["patches/Event/Good.json"]), "the order that works: {e:#?}");
        // (a warning: the patch alone can't tell whether the flow has an event "Second")
        assert!(
            has(&w, &["patches.flow patches/Event/Order.JSON", "op 1: its \"next\" is \"Second\", the id of op 2"]),
            "{w:#?}"
        );
        assert!(!has(&e, &["patches.flow"]), "{e:#?}");
        assert!(has(&e, &["patches.read patches/Big.json", "1024 KiB or more"]), "{e:#?}");
        // (read as the game reads a folder mod, but a package leaves it out: never an error)
        assert!(has(&w, &["patches.json patches/node_modules/dep/package.json", "a package leaves it out"]), "{w:#?}");
        assert!(!has(&e, &["node_modules"]), "{e:#?}");
        assert!(has(&e, &["patches.json patches/Deep/Broken.json", "op 1"]), "{e:#?}");
        assert!(has(&e, &["patches.json patches/NoJson.json"]), "{e:#?}");
        assert!(!has(&e, &[".hidden"]) && !has(&e, &["notes.txt"]), "as the game lists them: {e:#?}");
    }

    #[test]
    fn images_models_and_sites() {
        let s = test_mod(
            "check-assets",
            json!({}),
            &[
                ("images/bad.png", "not a png"),
                ("models/bad.glb", "glTF\u{2}\0\0\0\"meshes\": a header that says more than there is"),
                ("anims/clip.gltf", "{\"asset\": {\"version\": \"2.0\"}, \"animations\": []}"),
                ("sites.toml", "format = 1\n[[site]]\nname = \"x\"\n"),
            ],
        );
        let e = check_of(s.path());
        assert!(has(&e, &["asset.png images/bad.png"]), "{e:#?}");
        assert!(has(&e, &["asset.gltf models/bad.glb"]), "{e:#?}");
        assert!(!has(&e, &["anims/clip.gltf"]), "an animation's source is not a model: {e:#?}");
        assert!(has(&e, &["sites sites.toml", "site x"]), "{e:#?}");
        let good = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/modding/examples/site-event/sites.toml"),
        )
        .expect("the example's sites");
        let s = test_mod("check-sites", json!({}), &[("sites.toml", &good)]);
        let e = check_of(s.path());
        assert!(has(&e, &["sites.permission", "hooks.unsafe"]), "{e:#?}");
        assert!(!has(&e, &["sites sites.toml"]), "{e:#?}");
        // (rows that only name the game's sites need the lowest tier, which hooks.change holds)
        let named = "format = 1\n[[site]]\nsite = \"items.pouchAdd\"\n";
        let s = test_mod("check-sites-named", json!({}), &[("sites.toml", named)]);
        let e = check_of(s.path());
        assert!(has(&e, &["sites.permission", "hooks.observe"]), "{e:#?}");
        let s = test_mod("check-sites-named-ok", json!({"permissions": ["hooks.change"]}), &[("sites.toml", named)]);
        let e = check_of(s.path());
        assert!(!has(&e, &["sites.permission"]), "{e:#?}");
    }

    #[test]
    fn rules_are_checked_against_their_sites_snapshot_and_permissions() {
        let rules = "format = 1\n[[rule]]\nsite = \"camera.lens\"\nscale = \"angle\"\nby = \"snapshot.fov\"\n";
        let s = test_mod("check-rules", json!({"snapshot": {"fov": "f32"}}), &[("rules.toml", rules)]);
        let e = check_of(s.path());
        assert!(has(&e, &["rules.permission", "hooks.change"]), "{e:#?}");
        let s = test_mod(
            "check-rules-ok",
            json!({"snapshot": {"fov": "f32"}, "permissions": ["hooks.change"]}),
            &[("rules.toml", rules)],
        );
        let e = check_of(s.path());
        assert!(!has(&e, &["rules"]), "{e:#?}");
        let s = test_mod("check-rules-bad", json!({"permissions": ["hooks.change"]}), &[("rules.toml", rules)]);
        let e = check_of(s.path());
        assert!(has(&e, &["rules rules.toml", "snapshot"]), "no snapshot declared: {e:#?}");
    }

    #[test]
    fn a_rule_at_a_site_of_the_mods_own_is_checked_against_its_sites_toml() {
        // (a worker site, a serial one that can return, a function, and a row naming the game's site)
        let sites = "format = 1\n\
            [[site]]\nname = \"letterStep\"\ndoc = \"a step\"\nat = \"entry\"\nsignature = \"1a2b3c4d\"\nshape = \"event\"\n\
            thread = \"worker\"\nargs = [\"x0:ptr:anim\"]\n\
            builds.01234567 = { fn = \"f_80012340\", args = [\"x1:ptr:anim\"] }\n\
            [[site]]\nname = \"chestOpen\"\ndoc = \"a chest\"\nat = \"entry\"\nsignature = \"1a2b3c4d\"\nshape = \"event\"\n\
            thread = \"serial\"\ncan_return = true\nargs = [\"w2:u32:item\"]\n\
            [[function]]\nname = \"poke\"\ndoc = \"a poke\"\nsignature = \"1a2b3c4d\"\nargs = [\"x0:ptr:actor\"]\n\
            [[site]]\nname = \"pouch\"\nsite = \"items.pouchAdded\"\n\
            [[site]]\nname = \"late\"\ndoc = \"one build only\"\nat = \"after\"\nsignature = \"1a2b3c4d\"\n\
            signature_offset = 4\nshape = \"event\"\nthread = \"worker\"\nargs = [\"w1:u32:n\"]\n\
            builds.01234567 = { fn = \"f_80012340\", offset = 4, args = [\"w2:u32:n\"] }\n";
        let check = |name: &str, perms: serde_json::Value, rules: &str| {
            let s = test_mod(name, json!({ "permissions": perms }), &[("sites.toml", sites), ("rules.toml", rules)]);
            check_of(s.path())
        };
        let rule = |site: &str, action: &str| format!("format = 1\n[[rule]]\nsite = \"{site}\"\n{action}\n");
        let e = check("check-own-rules", json!(["hooks.unsafe", "hooks.call"]), &rule("chestOpen", "answer = 1"));
        assert!(!has(&e, &["rules"]), "{e:#?}");
        let e = check("check-own-rules-tier", json!(["hooks.change", "hooks.call"]), &rule("chestOpen", "answer = 1"));
        assert!(has(&e, &["rules.permission", "hooks.unsafe"]), "a site of the mod's own: {e:#?}");
        let e = check("check-own-rules-answer", json!(["hooks.unsafe"]), &rule("letterStep", "answer = 1"));
        assert!(has(&e, &["rules rules.toml", "does not take an answer"]), "a worker site: {e:#?}");
        let e = check("check-own-rules-args", json!(["hooks.unsafe"]), &rule("letterStep", "set = \"pane\"\nby = 0"));
        assert!(has(&e, &["rules rules.toml", "pane: not one of the site's arguments"]), "{e:#?}");
        let field = rule("letterStep", "when = { field = \"anim+0x10:u32\", eq = 1 }\nset = \"anim+0x14:u32\"\nby = 2");
        let e = check("check-own-rules-field", json!(["hooks.unsafe"]), &field);
        assert!(!has(&e, &["rules"]), "a field through the site's pointer: {e:#?}");
        // (a rule naming a register: build 01234567 moves anim to x1, so x0 is no argument there)
        let reg = rule("letterStep", "when = { field = \"x0+0x10:u32\", eq = 1 }\nset = \"x0+0x14:u32\"\nby = 2");
        let e = check("check-own-rules-reg", json!(["hooks.unsafe"]), &reg);
        assert!(has(&e, &["rules rules.toml", "build 01234567", "x0: not one of the site's arguments"]), "{e:#?}");
        // (a site its signature alone cannot find: its one build's arguments, that build named)
        let e = check("check-own-rules-one", json!(["hooks.unsafe"]), &rule("late", "set = \"w1\"\nby = 2"));
        assert!(has(&e, &["rules rules.toml", "build 01234567", "w1: not one of the site's arguments"]), "{e:#?}");
        let e = check("check-own-rules-fn", json!(["hooks.unsafe", "hooks.call"]), &rule("poke", "answer = 1"));
        assert!(has(&e, &["rules rules.toml", "a function of sites.toml"]), "{e:#?}");
        let pouch = rule("pouch", "capture = { name = \"p\", kind = \"last\", values = [\"added\"] }");
        let e = check("check-own-rules-named", json!(["hooks.observe"]), &pouch);
        assert!(!has(&e, &["rules"]), "the game's site, at its tier: {e:#?}");
    }

    #[test]
    fn json_output_lists_the_problems_and_types_says_when_tsgo_is_missing() {
        let s = test_mod("check-json", json!({}), &[("main.js", "import x from \"longshot/nothing\";\n")]);
        let mut b = FakeBuilder::new("check-json");
        b.output = OutputMode::Json;
        let dir = s.path().to_string_lossy().into_owned();
        let (r, text) = b.run(&["check", &dir]);
        assert!(matches!(r, Err(Error::Failed(_))), "{text}");
        let doc: serde_json::Value = serde_json::from_str(text.trim()).expect("one document");
        assert_eq!(doc["ok"], false);
        let problems = doc["result"]["problems"].as_array().expect("a list");
        let p = problems.iter().find(|p| p["code"] == "import.api").expect("the import's problem");
        assert_eq!((p["file"].as_str(), p["line"].as_u64(), p["col"].as_u64()), (Some("main.js"), Some(1), Some(15)));
        assert_eq!(p["severity"], "error");
        assert_eq!(doc["result"]["id"], "mooki/test-mod");
        let ok = test_mod("check-types", json!({}), &[]);
        let dir = ok.path().to_string_lossy().into_owned();
        let (r, text) = b.run(&["check", &dir, "--types"]);
        assert!(ok.path().join("types/longshot.d.ts").is_file());
        if find_tsgo(ok.path()).is_none() {
            assert!(matches!(r, Err(Error::Missing(_))), "{text}");
            let doc: serde_json::Value = serde_json::from_str(text.trim()).expect("one document");
            assert_eq!(doc["result"]["types"], "not installed");
        }
    }

    #[test]
    fn a_stale_mod_d_ts_is_a_problem() {
        let s = Scratch::new("check-decl");
        s.write(
            "mod.toml",
            crate::testing::toml_of(
                r#"{"id": "me/lib", "name": "L", "version": "1.0.0", "api": "0.1", "runtime": "js",
                "entry": "src/main.ts", "game": {"builds": ["*"]}, "exports": ["add"]}"#,
            ),
        );
        s.write("src/main.ts", "export function add(a: number, b: number): number { return a + b; }\n");
        let dir = s.path().to_string_lossy().into_owned();
        let b = FakeBuilder::new("check-decl");
        assert!(b.run(&["types", &dir, "--lib"]).0.is_ok());
        assert!(!check_of(s.path()).iter().any(|p| p.contains("declarations.stale")));
        s.write("src/main.ts", "export function add(a: number, b: number): string { return `${a + b}`; }\n");
        let found = check_of(s.path());
        assert!(found.iter().any(|p| p.contains("declarations.stale") && p.contains("mod types --lib")), "{found:?}");
    }

    #[test]
    fn a_tsc_line_is_read() {
        let (file, pos, code, msg) =
            tsc_line("src/main.ts(3,7): error TS2322: Type 'string' is not assignable to type 'number'.").expect("one");
        assert_eq!((file, pos.line, pos.col, code), ("src/main.ts", 3, 7, "TS2322"));
        assert!(msg.starts_with("Type 'string'"));
        assert!(tsc_line("Found 1 error.").is_none());
    }

    #[test]
    fn a_models_file_stays_inside_the_mod() {
        let root = Path::new("/m");
        assert_eq!(inside(root, Path::new("/m/models"), "a.bin"), Some(PathBuf::from("/m/models/a.bin")));
        assert_eq!(inside(root, Path::new("/m/models"), "../tex/a.png"), Some(PathBuf::from("/m/tex/a.png")));
        assert_eq!(inside(root, Path::new("/m/models"), "../../etc/passwd"), None);
        assert_eq!(inside(root, Path::new("/m"), "/etc/passwd"), None);
    }
}
