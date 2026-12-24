//! `longshot/gfx` (gfx.c, gfx_world.c): a mod's screen effects, its output effects and the world layer.
//!
//! **Effects.** Every effect, a mod's GLSL effect at a point of the gameplay upscale or an output effect of passes at
//! present (Longshot's own CRT filter and colour-vision correction are output effects of their system mods'), is kept
//! here and published whole to the renderer through [`PostSink`] (`longshot-game::post`) when anything changed, at the
//! frame's end: by point, then order and load order, then the order made. A shader is a `.glsl` of the mod's folder (or
//! one a built-in mod carries), compiled when the mod asks for the effect by the host's shader compiler (the game's
//! caches each module by source and compiler; a system mod's comes compiled in the build, `.glsl.spv` beside it)
//! (docs/modding/gfx.md), checked by the renderer's template ([`PostSink::check`]) and held to the source it was
//! compiled from; its params are set by name into its block.
//!
//! **The world layer.** A mod's shapes (lines, boxes, circles, billboards), checked and capped (16,384 shapes and 16,384
//! primitives a mod; its billboards' images, each decoded once, [`WORLD_IMAGE_BYTES`]), published whole through [`WorldSink`] at the frame's end when any changed; a shape that follows
//! an actor is drawn at the actor's position each frame.
//!
//! **Models.** A mod's glTF model ([`super::models`]: read off the game's thread, a `Model` handle) drawn as a world
//! shape (`gfx.world.model`) at its place, rotation and scale, tinted, following an actor's place and facing while it
//! follows one; a mod's model shapes draw at most [`WORLD_MODEL_TRIANGLES`] triangles together.
//!
//! Each effect, pass and shape is a live effect in the journal: a stopped mod's are taken off.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use game_sites::MainThread;

use crate::bindings::{
    BillboardOptions, EffectApi, EffectInfo, EffectPoint, EffectState, GfxApi, GfxWorldApi, HandleType, ModelOptions,
    RendererState, Rotation, ScreenshotOptions, Vec3, WorldOcclude, WorldShapeApi, WorldStyle,
};
use crate::call::{CallCx, ModId, Promise};
use crate::error::{ApiError, ApiResult};
use crate::journal::LiveKey;
use crate::value::{Handle, Json};

use super::Services;
use super::gfx_output;
use super::host::{
    Fill, InputFrom, OutputWhen, PostKind, PostPass, PostPoint, PostStep, ShaderInfo, StepFormat, StepInput, StepSize,
    WorldDraw, WorldDrawShape, WorldImage, WorldMesh,
};
use super::slots::Slots;

/// A shader's GLSL, at most.
pub const GLSL_MAX: usize = 1 << 20;
/// A shader's SPIR-V, at most, in words.
pub const SPIRV_MAX_WORDS: usize = 1 << 20;
/// Effects a mod has at once.
pub const FX_PER_MOD: usize = 8;
/// Every mod's together.
pub const FX_MAX: usize = 64;
/// A shape's point, at most this far from the world's origin on each axis.
pub const WORLD_FAR_ORIGIN: f64 = 100_000.0;
/// Shapes a mod has at once: as many as the primitives it may have (a map's worth of markers is a few thousand
/// billboards and lines; 2,000 until 2026-12). A cap of its own: a text billboard with no text and no background is a
/// shape of no primitive.
pub const WORLD_SHAPES_PER_MOD: usize = 16_384;
/// Primitives a mod's shapes come to at most (a line 1, a box 12, a circle its segments, a text a byte).
pub const WORLD_ITEMS_PER_MOD: usize = 16_384;
/// A circle's segments.
pub const WORLD_CIRCLE_SEGMENTS: usize = 48;
/// A billboard's text, at most.
pub const WORLD_TEXT: usize = 128;
/// What a mod's billboard images hold together once decoded, at most (RGBA8; each image once however many billboards
/// show it): 64 images of 1,024 pixels a side, the 64 a list draws.
pub const WORLD_IMAGE_BYTES: usize = 256 << 20;
/// Names an image the mod's billboards show is kept under, at most (the first given); another name past them is read
/// each time and found by its bytes, not kept.
const WORLD_IMAGE_NAMES: usize = 8;
/// Triangles a mod's model shapes draw together, at most (the spec's 200,000).
pub const WORLD_MODEL_TRIANGLES: usize = 200_000;
/// A model's scale, at least and at most.
pub const WORLD_MODEL_SCALE: (f64, f64) = (0.001, 1000.0);
/// A rotation's angles, at most this many degrees either way (as `actors.setRotation`'s).
const ANGLE_LIMIT: f64 = 3600.0;
const IDENTITY: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
const LINE_COLOR: u32 = 0xFFCC_00FF;
const BILLBOARD_COLOR: u32 = 0xFFFF_FFFF;

struct Effect {
    point: EffectPoint,
    enabled: bool,
    made: u64,
    revision: u32,
    live: LiveKey,
    /// Its passes: one for `gfx.effect`'s, 1 to 8 for an output effect's.
    steps: Vec<Step>,
    /// An output effect's place among them, whether it takes nits in HDR, and when it is drawn.
    order: i32,
    hdr: bool,
    when: OutputWhen,
    /// An output effect's before/after line (`setSplit`).
    split: Option<f32>,
    /// Its nits in full floats (`nitsFormat`).
    nits32: bool,
    /// An effect after a program's draws (`gfx.programs.afterDraw`): the program's key; else 0.
    program: u64,
}

/// One pass of an effect: its shader, its params, and (an output effect's) its image and inputs.
struct Step {
    /// Its shader's path in the mod's folder.
    path: String,
    spirv: Arc<[u32]>,
    info: ShaderInfo,
    block: Vec<u8>,
    source: String,
    size: StepSize,
    format: StepFormat,
    inputs: Vec<StepInput>,
    fills: Vec<(Fill, usize)>,
}

/// Where a mod's shader files are read from: its folder (a script mod's), or the files a built-in mod carries in its
/// code, by path (its `effects/*.glsl`).
#[derive(Clone, Copy)]
pub enum ShaderFiles<'f> {
    /// The mod's folder.
    Folder,
    /// These files, by path.
    Given(&'f [(&'f str, &'f [u8])]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Line,
    Box,
    Circle,
    Billboard,
    Model,
}

#[derive(Clone)]
struct Shape {
    kind: Kind,
    a: [f64; 3],
    b: [f64; 3],
    radius: f64,
    color: u32,
    background: Option<u32>,
    width: f64,
    size: f64,
    pixels: bool,
    occlude: WorldOcclude,
    far: f64,
    /// `None`: a fifth of `far`.
    fade: Option<f64>,
    visible: bool,
    text: Option<String>,
    image: Option<WorldImage>,
    follow: Option<Handle>,
    /// A model's mesh, its rotation (the game's 3x3 by rows) and scale.
    mesh: Option<Arc<WorldMesh>>,
    rot: [f32; 9],
    scale: f64,
    live: LiveKey,
}

impl Shape {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            a: [0.0; 3],
            b: [0.0; 3],
            radius: 0.0,
            color: if matches!(kind, Kind::Billboard | Kind::Model) { BILLBOARD_COLOR } else { LINE_COLOR },
            background: None,
            width: 2.0,
            size: 0.5,
            pixels: false,
            occlude: WorldOcclude::Hide,
            far: 60.0,
            fade: None,
            visible: true,
            text: None,
            image: None,
            follow: None,
            mesh: None,
            rot: IDENTITY,
            scale: 1.0,
            live: LiveKey::default(),
        }
    }

    /// A model's triangles (0 for another shape).
    fn triangles(&self) -> usize {
        self.mesh.as_ref().map_or(0, |m| m.model.triangles())
    }

    /// What it counts toward its mod's caps: one shape, its primitives, its triangles.
    fn totals(&self) -> WorldTotals {
        WorldTotals { shapes: 1, items: self.cost(), triangles: self.triangles() }
    }

    fn cost(&self) -> usize {
        match self.kind {
            Kind::Line | Kind::Model => 1,
            Kind::Box => 12,
            Kind::Circle => WORLD_CIRCLE_SEGMENTS,
            Kind::Billboard => self.text.as_ref().map_or(1, |t| t.len() + usize::from(self.background.is_some())),
        }
    }
}

/// A mod's world shapes counted together (`world_totals`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct WorldTotals {
    shapes: usize,
    items: usize,
    triangles: usize,
}

impl WorldTotals {
    fn add(&mut self, t: Self) {
        self.shapes += t.shapes;
        self.items += t.items;
        self.triangles += t.triangles;
    }

    fn take(&mut self, t: Self) {
        self.shapes = self.shapes.saturating_sub(t.shapes);
        self.items = self.items.saturating_sub(t.items);
        self.triangles = self.triangles.saturating_sub(t.triangles);
    }
}

/// The gfx service's state.
pub(crate) struct GfxService {
    effects: Slots<Effect>,
    made: u64,
    dirty: bool,
    shapes: Slots<Shape>,
    /// Each mod's shapes together, kept as they are added, changed and dropped: an add checks the caps with no walk
    /// over the mod's others.
    world_totals: BTreeMap<ModId, WorldTotals>,
    world_dirty: bool,
    world_published: bool,
    pub(crate) roots: BTreeMap<ModId, std::path::PathBuf>,
    /// The mod whose ReShade before/after line is set (`gfx.setReShadeSplit`).
    reshade_split: Option<ModId>,
    /// The folder the mods' screenshots go to, a folder a mod (`<user>/screenshots`); `None`: none can be taken.
    pub(crate) shots_dir: Option<std::path::PathBuf>,
    /// The screenshots waiting to be written: the mod, the renderer's ticket, the file and the Promise.
    shots: Vec<(ModId, i64, std::path::PathBuf, Promise, i64)>,
    /// The shaders' compiles of the running call, not told yet ([`Services::compiles_uncounted`]): CPU and wall ns.
    compiles: (i64, i64),
    /// The billboards' image ids by their mod and the names their files were given ([`WORLD_IMAGE_NAMES`] an image),
    /// so a name seen is not read again: every billboard of one file shares its id, so the renderer keeps one texture
    /// of it and counts it once against the 64 images a list may name (an id a billboard drew 64 billboards at most,
    /// the rest left out). Only while the image is in [`Self::world_images`]. Its mod's start and stop forget them
    /// ([`Services::set_mod_root`], [`Services::world_images_gone`]): a file changed before a reload is read again.
    world_image_names: BTreeMap<(ModId, String), u64>,
    /// The same ids by the SHA-256 of the file's bytes: a name not seen is read, and the bytes of an image shown are
    /// that image, whatever name or spelling opened them (a disk's rule of case is its own). Only while the image is in
    /// [`Self::world_images`]; the mod's stop forgets them.
    world_image_files: BTreeMap<(ModId, [u8; 32]), u64>,
    /// The images the mods' billboards show, by mod and id, and how many show each: what a mod's images hold
    /// ([`WORLD_IMAGE_BYTES`]). The last billboard gone, its image goes ([`Services::world_image_shown`]); the lists the
    /// renderer may still read hold their own, uncharged.
    world_images: BTreeMap<(ModId, u64), ShownImage>,
    /// What a mod's images may hold together ([`WORLD_IMAGE_BYTES`]; less in tests).
    world_image_bytes: usize,
}

/// An image the mod's billboards show ([`GfxService::world_images`]): the image, how many billboards show it, and its
/// names in [`GfxService::world_image_names`] and its file's hash in [`GfxService::world_image_files`] (forgotten with
/// it, none else looked at).
struct ShownImage {
    img: WorldImage,
    billboards: usize,
    names: Vec<String>,
    file: Option<[u8; 32]>,
}

/// What a billboard's image is to be found by once one shows it ([`Services::world_image_named`]): the name given, and
/// the file's hash when the image is new.
struct ImageKeys {
    name: Option<String>,
    file: Option<[u8; 32]>,
}

impl GfxService {
    /// The service, its mods' screenshots going to `shots_dir`.
    pub(crate) fn with_shots_dir(shots_dir: Option<std::path::PathBuf>) -> Self {
        Self { shots_dir, ..Self::default() }
    }
}

/// Frames a screenshot may wait for the renderer (no frame shown: minimised, a lost device) before it settles null.
pub const SHOT_WAIT_FRAMES: i64 = 600;

/// Screenshots a mod has waiting at once.
pub const SHOTS_PER_MOD: usize = 4;

/// A screenshot's name checked: 1 to 64 of `A-Z a-z 0-9 _ -`.
fn shot_name_ok(n: &str) -> bool {
    (1..=64).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A mod's folder under the screenshots folder: its id's parts as folders inside each other (`some/photo` is
/// `some/photo/`), so no two mods share one. An id is checked at its load: ASCII letters, digits, `-`, `_`, `.`, with
/// one `/`; a part that is empty, `.` or `..` is never one. A part that is one of Windows' device names gets `_` first,
/// which no id's part begins with, as a mod's store's file does ([`crate::storage::file_name`]).
fn shot_folder(id: &ModId) -> std::path::PathBuf {
    id.as_str()
        .split('/')
        .filter(|p| !p.is_empty() && *p != "." && *p != "..")
        .map(|p| if crate::storage::device_name(p) { format!("_{p}") } else { p.replace(':', "~") })
        .collect()
}

impl Default for GfxService {
    fn default() -> Self {
        Self {
            effects: Slots::new(HandleType::Effect, FX_MAX),
            made: 0,
            dirty: false,
            shapes: Slots::new(HandleType::WorldShape, 1 << 20),
            world_totals: BTreeMap::new(),
            world_dirty: false,
            world_published: false,
            roots: BTreeMap::new(),
            reshade_split: None,
            shots_dir: None,
            shots: Vec::new(),
            compiles: (0, 0),
            world_image_names: BTreeMap::new(),
            world_image_files: BTreeMap::new(),
            world_images: BTreeMap::new(),
            world_image_bytes: WORLD_IMAGE_BYTES,
        }
    }
}

/// `"#rrggbb"` or `"#rrggbbaa"` as RGBA.
#[must_use]
pub fn color_of(s: &str) -> Option<u32> {
    let hex = s.strip_prefix('#')?;
    if !(hex.len() == 6 || hex.len() == 8) || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some(if hex.len() == 6 { v << 8 | 0xFF } else { v })
}

fn rgba(c: u32) -> [f32; 4] {
    [
        (c >> 24) as f32 / 255.0,
        (c >> 16 & 0xFF) as f32 / 255.0,
        (c >> 8 & 0xFF) as f32 / 255.0,
        (c & 0xFF) as f32 / 255.0,
    ]
}

/// A relative path inside a mod's folder (`/`-separated, no `.`, `..`, `\`, `:` or control character).
fn path_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 1024
        && s.split('/').all(|p| !p.is_empty() && p.len() <= 255 && p != "." && p != "..")
        && !s.chars().any(|c| c < ' ' || c == '\u{7f}' || c == '\\' || c == ':')
}

fn point_ok(what: &str, v: &Vec3) -> ApiResult<[f64; 3]> {
    let p = [v.x, v.y, v.z];
    if p.iter().all(|c| c.is_finite() && c.abs() <= WORLD_FAR_ORIGIN) {
        Ok(p)
    } else {
        Err(ApiError::argument(format!(
            "{what} is a point {{x, y, z}} in metres, each a number within {WORLD_FAR_ORIGIN} of the world's origin"
        )))
    }
}

fn rotation_ok(what: &str, r: &Rotation) -> ApiResult<[f32; 9]> {
    if [r.yaw, r.pitch, r.roll].iter().all(|v| v.is_finite() && v.abs() <= ANGLE_LIMIT) {
        Ok(game_core::actors::rotation_from_angles(r.yaw, r.pitch, r.roll))
    } else {
        Err(ApiError::argument(format!(
            "{what} is {{yaw, pitch, roll}} in degrees, each a number within {ANGLE_LIMIT}"
        )))
    }
}

fn scale_ok(what: &str, v: f64) -> ApiResult<f64> {
    let (lo, hi) = WORLD_MODEL_SCALE;
    if (lo..=hi).contains(&v) {
        Ok(v)
    } else {
        Err(ApiError::argument(format!("{what} is from {lo} to {hi}, given {v}")))
    }
}

/// `a` times `b`, 3x3s by rows.
fn mat3(a: &[f32; 9], b: &[f32; 9]) -> [f32; 9] {
    let mut o = [0f32; 9];
    for (k, v) in o.iter_mut().enumerate() {
        let (r, c) = (k / 3, k % 3);
        *v = a[r * 3] * b[c] + a[r * 3 + 1] * b[3 + c] + a[r * 3 + 2] * b[6 + c];
    }
    o
}

/// A model's transform for the renderer (3 rows of 4): rotated by `rot`, scaled by `scale`, at `at`.
fn transform(rot: &[f32; 9], scale: f64, at: [f64; 3]) -> [f32; 12] {
    let s = scale as f32;
    let mut t = [0f32; 12];
    for (r, p) in at.iter().enumerate() {
        for c in 0..3 {
            t[r * 4 + c] = rot[r * 3 + c] * s;
        }
        t[r * 4 + 3] = *p as f32;
    }
    t
}

fn color_ok(what: &str, s: &str) -> ApiResult<u32> {
    color_of(s).ok_or_else(|| {
        ApiError::argument(format!(
            "{what} is a colour \"#rrggbb\" or \"#rrggbbaa\", given {:?}",
            s.chars().take(40).collect::<String>()
        ))
    })
}

fn distances(far: Option<f64>, fade: Option<f64>, s: &mut Shape) -> ApiResult<()> {
    if let Some(f) = far {
        if !(1.0..=2000.0).contains(&f) {
            return Err(ApiError::argument(format!("maxDistance is from 1 to 2000 metres, given {f}")));
        }
        s.far = f;
    }
    match fade {
        Some(f) if !(0.0..=s.far).contains(&f) => {
            Err(ApiError::argument(format!("fade is from 0 to maxDistance ({} metres), given {f}", s.far)))
        }
        Some(f) => {
            s.fade = Some(f);
            Ok(())
        }
        None => {
            // (a fade the new distance no longer holds: a fifth of it)
            if far.is_some() && s.fade.is_some_and(|f| f > s.far) {
                s.fade = None;
            }
            Ok(())
        }
    }
}

fn style_into(st: &WorldStyle, s: &mut Shape) -> ApiResult<()> {
    let mut t = s.clone();
    if let Some(c) = &st.color {
        t.color = color_ok("style.color", c)?;
    }
    if let Some(w) = st.width {
        if matches!(t.kind, Kind::Billboard | Kind::Model) {
            return Err(ApiError::argument(
                "style.width is a line's: a billboard's size is its options' size or pixels, a model's its scale",
            ));
        }
        if !(0.5..=16.0).contains(&w) {
            return Err(ApiError::argument(format!("style.width is from 0.5 to 16 pixels, given {w}")));
        }
        t.width = w;
    }
    if let Some(o) = st.occlude {
        t.occlude = o;
    }
    distances(st.max_distance, st.fade, &mut t)?;
    *s = t;
    Ok(())
}

/// The params of a JSON object written by name into a block, as the shader lays them out.
fn apply_params(info: &ShaderInfo, v: &serde_json::Value, block: &mut [u8]) -> ApiResult<()> {
    let Some(o) = v.as_object() else {
        return Err(ApiError::argument("params is an object of numbers and lists of numbers, by name"));
    };
    for (k, val) in o {
        if k == "depthModel" {
            return Err(ApiError::argument("param \"depthModel\" is filled by the renderer each frame: it is not set"));
        }
        let Some(p) = info.params.iter().find(|p| &p.name == k) else {
            let names: Vec<&str> = info.params.iter().map(|p| p.name.as_str()).collect();
            return Err(ApiError::argument(format!(
                "the shader has no param {:?} (it has {})",
                k.chars().take(64).collect::<String>(),
                if names.is_empty() { "none".into() } else { names.join(", ") }
            )));
        };
        // (a float takes a number, never a list; a vector a list of exactly its size, never a number)
        let vals: Option<Vec<f32>> = match val {
            serde_json::Value::Number(n) if p.components == 1 => n.as_f64().map(|f| vec![f as f32]),
            serde_json::Value::Array(a) if p.components > 1 && a.len() == p.components => {
                a.iter().map(|x| x.as_f64().map(|f| f as f32)).collect()
            }
            _ => None,
        };
        let Some(vals) = vals.filter(|v| v.iter().all(|f| f.is_finite())) else {
            return Err(ApiError::argument(if p.components == 1 {
                format!("param {:?} is a number", p.name)
            } else {
                format!("param {:?} is a list of {} numbers", p.name, p.components)
            }));
        };
        for (i, f) in vals.iter().enumerate() {
            let at = p.offset + 4 * i;
            if let Some(dst) = block.get_mut(at..at + 4) {
                dst.copy_from_slice(&f.to_le_bytes());
            }
        }
    }
    Ok(())
}

/// Whether a `gfx.effect`'s `options.inputs` asks for the scene's depth: left out or `[]`, no; `["depth"]` yes, at
/// `beforeUpscale` alone (the depth is the render size's, as the picture there; after the upscale it is not offered).
fn depth_asked(v: Option<&serde_json::Value>, point: EffectPoint) -> ApiResult<bool> {
    let Some(v) = v else { return Ok(false) };
    let Some(list) = v.as_array().filter(|l| l.len() <= 1) else {
        return Err(ApiError::argument(
            "options.inputs is a list of what the shader samples besides the picture: [] or [\"depth\"]",
        ));
    };
    match list.first() {
        None => Ok(false),
        Some(serde_json::Value::String(s)) if s == "depth" => {
            if point == EffectPoint::BeforeUpscale {
                Ok(true)
            } else {
                Err(ApiError::argument(
                    "options.inputs: [\"depth\"] is at: \"beforeUpscale\" only (the depth is the render size's, before the upscale)",
                ))
            }
        }
        Some(_) => Err(ApiError::argument(
            "options.inputs is a list of what the shader samples besides the picture: [] or [\"depth\"]",
        )),
    }
}

/// A screen effect's inputs and the params the renderer fills, from its shader: the picture at binding 0, and with
/// `depth` the scene's depth at binding 1 (which only then the shader may sample) and `depthModel` filled when its
/// block has it.
/// A pass's inputs and the params the renderer fills (with their byte offsets).
type InputsFills = (Vec<StepInput>, Vec<(Fill, usize)>);

fn screen_inputs(rel: &str, info: &ShaderInfo, depth: bool) -> ApiResult<InputsFills> {
    let allowed = if depth { 0b11 } else { 0b1 };
    if info.inputs & !allowed != 0 {
        return Err(ApiError::argument(if depth {
            format!(
                "{rel:.200}: a screen effect with the depth samples the picture at binding 0 and the depth at binding 1, nothing else"
            )
        } else {
            format!(
                "{rel:.200}: a screen effect samples the picture alone, `layout(set = 0, binding = 0) uniform sampler2D scene` (the scene's depth at binding 1 is asked with inputs: [\"depth\"] at beforeUpscale; more inputs are an output effect's pass's: gfx.outputEffect)"
            )
        }));
    }
    let mut inputs = vec![StepInput { from: InputFrom::Picture, nearest: false, black_edge: false }];
    let mut fills = Vec::new();
    for p in &info.params {
        match Fill::named(&p.name) {
            Some((Fill::DepthModel, n)) if depth => {
                if p.components != n {
                    return Err(ApiError::argument(format!(
                        "{rel:.200}: param \"depthModel\" is the renderer's, a vec4"
                    )));
                }
                fills.push((Fill::DepthModel, p.offset));
            }
            Some((Fill::DepthModel, _)) => {
                return Err(ApiError::argument(format!(
                    "{rel:.200}: param \"depthModel\" is filled for an effect with inputs: [\"depth\"] only"
                )));
            }
            _ => {}
        }
    }
    if depth {
        inputs.push(StepInput { from: InputFrom::Depth, nearest: true, black_edge: false });
    }
    Ok((inputs, fills))
}

fn point_of(p: EffectPoint) -> PostPoint {
    match p {
        EffectPoint::BeforeUpscale => PostPoint::BeforeUpscale,
        EffectPoint::AfterUpscale => PostPoint::AfterUpscale,
        EffectPoint::BeforeHud => PostPoint::Output,
        EffectPoint::Output => PostPoint::Present,
        EffectPoint::AfterDraw => PostPoint::AfterDraw,
    }
}

fn size_json(s: StepSize) -> serde_json::Value {
    use serde_json::json;
    match s {
        StepSize::Output => serde_json::Value::Null,
        StepSize::Scale(k) => json!({ "scale": f64::from(k) }),
        StepSize::Lines { lines, max_scale } if max_scale > 0.0 => {
            json!({ "lines": lines, "maxScale": f64::from(max_scale) })
        }
        StepSize::Lines { lines, .. } => json!({ "lines": lines }),
    }
}

/// A block's params by name, each its floats (the float's shortest decimal: 0.8 as the mod gave it, not the f32's
/// 0.800000011...).
fn params_json(info: &ShaderInfo, block: &[u8]) -> serde_json::Value {
    let mut params = serde_json::Map::new();
    for p in &info.params {
        let floats: Vec<f64> = (0..p.components)
            .map(|k| {
                let at = p.offset + 4 * k;
                block
                    .get(at..at + 4)
                    .map_or(0.0, |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]).to_string().parse().unwrap_or(0.0))
            })
            .collect();
        params.insert(p.name.clone(), serde_json::json!(floats));
    }
    serde_json::Value::Object(params)
}

impl Services {
    /// A mod's world shapes as it set them, in their order (a shape that follows an actor with its points as offsets
    /// from it): for a fake game's `game.gfx.world.shapes` (`Longshot.exe mod test`). Each `{ id, kind, a, b, radius,
    /// color, width, occlude, maxDistance, fade, image, text, background, size, pixels, visible, follow }`; `id` is
    /// the handle's number, which the drawn shape's id carries in its high 32 bits.
    pub fn world_shapes_of(&self, id: &ModId) -> serde_json::Value {
        use serde_json::json;
        let v3 = |p: [f64; 3]| json!({ "x": p[0], "y": p[1], "z": p[2] });
        let g = self.gfx.borrow();
        let list = g.shapes.iter().filter(|(_, o, _)| *o == id).map(|(h, _, s)| {
            let two = matches!(s.kind, Kind::Line | Kind::Box);
            json!({
                "id": h.id,
                "kind": match s.kind {
                    Kind::Line => "line",
                    Kind::Box => "box",
                    Kind::Circle => "circle",
                    Kind::Billboard => "billboard",
                    Kind::Model => "model",
                },
                "a": v3(s.a),
                "b": if two { v3(s.b) } else { serde_json::Value::Null },
                "radius": (s.kind == Kind::Circle).then_some(s.radius),
                "color": s.color,
                "width": s.width,
                "occlude": match s.occlude {
                    WorldOcclude::Hide => "hide",
                    WorldOcclude::Fade => "fade",
                    WorldOcclude::None => "none",
                },
                "maxDistance": s.far,
                "fade": s.fade,
                "image": s.image.as_ref().map(|i| i.id),
                "text": s.text,
                "background": s.background,
                "size": s.size,
                "pixels": (s.kind == Kind::Billboard && s.pixels).then_some(s.size),
                "visible": s.visible,
                "follow": s.follow.map(|f| json!({ "id": f.id, "generation": f.generation })),
            })
        });
        serde_json::Value::Array(list.collect())
    }

    /// A mod's live effects as it made them, in their order: for a fake game's `game.gfx.effects` (`Longshot.exe mod
    /// test`). Each `{ id, shader, at, params, enabled }`: `id` the pass's (the handle's number, then its generation
    /// in the low 32 bits, as the renderer is given it), `params` each param's floats by name, read from the block. An
    /// output effect's (`at: "output"`) has its first pass's `shader` and `params`, and `passes` (each `{ shader,
    /// size, format, inputs, params, fills }`), `hdr` and `order`.
    pub fn effects_of(&self, id: &ModId) -> serde_json::Value {
        use serde_json::json;
        let g = self.gfx.borrow();
        let list = g.effects.iter().filter(|(_, o, _)| *o == id).map(|(h, _, e)| {
            let first = &e.steps[0];
            let mut v = json!({
                "id": u64::from(h.id) << 32 | u64::from(h.generation),
                "shader": first.path,
                "at": e.point.name(),
                "params": params_json(&first.info, &first.block),
                "enabled": e.enabled,
            });
            if first.inputs.iter().any(|i| i.from == InputFrom::Depth) {
                v["inputs"] = json!(["depth"]);
            }
            if e.point == EffectPoint::Output {
                let passes: Vec<serde_json::Value> = e
                    .steps
                    .iter()
                    .map(|st| {
                        let inputs: Vec<serde_json::Value> = st
                            .inputs
                            .iter()
                            .map(|i| {
                                json!({
                                    "from": match i.from {
                                        InputFrom::Previous => json!("previous"),
                                        InputFrom::Picture => json!("picture"),
                                        InputFrom::Step(k) => json!(k),
                                        InputFrom::Depth => json!("depth"),
                                    },
                                    "filter": if i.nearest { "nearest" } else { "linear" },
                                    "edge": if i.black_edge { "black" } else { "clamp" },
                                })
                            })
                            .collect();
                        let fills: Vec<&str> = st
                            .fills
                            .iter()
                            .filter_map(|(f, _)| Fill::ALL.iter().find(|(x, _, _)| x == f).map(|(_, n, _)| *n))
                            .collect();
                        json!({
                            "shader": st.path,
                            "size": size_json(st.size),
                            "format": match st.format {
                                StepFormat::Rgba16f => "rgba16f",
                                StepFormat::Rgba8 => "rgba8",
                                StepFormat::Rgba32f => "rgba32f",
                            },
                            "inputs": inputs,
                            "params": params_json(&st.info, &st.block),
                            "fills": fills,
                        })
                    })
                    .collect();
                v["passes"] = json!(passes);
                v["hdr"] = json!(e.hdr);
                v["nitsFormat"] = json!(if e.nits32 { "rgba32f" } else { "rgba16f" });
                v["order"] = json!(e.order);
                v["when"] = json!(e.when.name());
                v["split"] = json!(e.split.map(f64::from));
            }
            v
        });
        serde_json::Value::Array(list.collect())
    }

    /// A mod's folder, its files read from it (the loader sets it as the mod starts).
    pub fn set_mod_root(&self, id: &ModId, root: Option<std::path::PathBuf>) {
        let mut g = self.gfx.borrow_mut();
        match root {
            Some(r) => g.roots.insert(id.clone(), r),
            None => g.roots.remove(id),
        };
        g.world_image_names.retain(|(m, _), _| m != id);
        for (_, shown) in g.world_images.iter_mut().filter(|((m, _), _)| m == id) {
            shown.names.clear();
        }
    }

    /// A mod stopped: its images forgotten (its billboards gone with it, their pixels are freed).
    pub(crate) fn world_images_gone(&self, id: &ModId) {
        let mut g = self.gfx.borrow_mut();
        g.world_image_names.retain(|(m, _), _| m != id);
        g.world_image_files.retain(|(m, _), _| m != id);
        g.world_images.retain(|(m, _), _| m != id);
    }

    /// A mod's folder.
    pub(crate) fn mod_root(&self, id: &ModId) -> Option<std::path::PathBuf> {
        self.gfx.borrow().roots.get(id).cloned()
    }

    /// A file of a mod's folder, at most `limit` bytes.
    pub(crate) fn mod_file(&self, id: &ModId, rel: &str, limit: usize) -> Result<Vec<u8>, String> {
        let root = self.mod_root(id).ok_or("the mod has no folder")?;
        self.disk.read_inside(&root, rel, limit).map_err(|e| e.to_string())
    }

    fn effect_drop(&self, id: &ModId, h: Handle) -> Option<LiveKey> {
        let mut g = self.gfx.borrow_mut();
        let e = g.effects.remove(id, h)?;
        g.dirty = true;
        Some(e.live)
    }

    /// A billboard's image, a PNG of the mod's folder: the one the mod's billboards show for this name, else for the
    /// file's bytes (another name or spelling that opened the same file, or a file of the same bytes: the same pixels),
    /// else decoded now under a new id (never another image's in a run: the renderer keeps its texture by it), within
    /// what the images the mod's billboards show may hold ([`WORLD_IMAGE_BYTES`], else `LimitError`). Not charged until
    /// a billboard shows it ([`Self::world_image_shown`]), and the keys it is to be found by once one does
    /// ([`Self::world_image_named`]): none are kept for a billboard refused.
    fn world_image(&self, id: &ModId, path: &str) -> ApiResult<(WorldImage, ImageKeys)> {
        let shown = |g: &GfxService, iid: Option<&u64>| g.world_images.get(&(id.clone(), *iid?)).map(|w| w.img.clone());
        let named = shown(&self.gfx.borrow(), self.gfx.borrow().world_image_names.get(&(id.clone(), path.to_owned())));
        if let Some(img) = named {
            return Ok((img, ImageKeys { name: None, file: None }));
        }
        let bytes =
            self.mod_file(id, path, 16 << 20).map_err(|why| ApiError::argument(format!("options.image: {why}")))?;
        let file = content::binpatch::sha256(&bytes);
        let same = shown(&self.gfx.borrow(), self.gfx.borrow().world_image_files.get(&(id.clone(), file)));
        if let Some(img) = same {
            return Ok((img, ImageKeys { name: Some(path.to_owned()), file: None }));
        }
        let img = content::assets::png::decode_rgba(&bytes, 2048)
            .map_err(|e| ApiError::argument(format!("options.image: {e}")))?;
        drop(bytes);
        let g = self.gfx.borrow();
        let held: usize = g.world_images.iter().filter(|((m, _), _)| m == id).map(|(_, w)| w.img.rgba.len()).sum();
        if held + img.rgba.len() > g.world_image_bytes {
            return Err(ApiError::limit(format!(
                "options.image: {path:.200}: {} bytes once decoded, and the images the mod's billboards show hold \
                 {held} of the {} they may: release the billboards of one first",
                img.rgba.len(),
                g.world_image_bytes
            )));
        }
        static NEXT_IMAGE: AtomicU64 = AtomicU64::new(1);
        let img = WorldImage {
            id: NEXT_IMAGE.fetch_add(1, Ordering::Relaxed),
            rgba: img.rgba.into(),
            width: img.width,
            height: img.height,
        };
        Ok((img, ImageKeys { name: Some(path.to_owned()), file: Some(file) }))
    }

    /// The image `iid` a billboard of the mod now shows, found by `keys` from now on (kept with it, and forgotten with
    /// it: [`Self::world_image_shown`]).
    fn world_image_named(&self, id: &ModId, iid: u64, keys: ImageKeys) {
        let mut g = self.gfx.borrow_mut();
        let g = &mut *g;
        let Some(shown) = g.world_images.get_mut(&(id.clone(), iid)) else { return };
        if let Some(file) = keys.file
            && shown.file.is_none()
        {
            g.world_image_files.insert((id.clone(), file), iid);
            shown.file = Some(file);
        }
        if let Some(name) = keys.name
            && shown.names.len() < WORLD_IMAGE_NAMES
            && !shown.names.contains(&name)
        {
            g.world_image_names.insert((id.clone(), name.clone()), iid);
            shown.names.push(name);
        }
    }

    /// A billboard showing `img` added (`by` 1) or gone (`by` -1): the images the mod's billboards show, each charged
    /// once against [`WORLD_IMAGE_BYTES`] while one shows it. The last one gone, the image and its names are forgotten
    /// (its pixels freed once the lists the renderer may still read let them go: they are not charged).
    fn world_image_shown(g: &mut GfxService, id: &ModId, img: &WorldImage, by: isize) {
        let key = (id.clone(), img.id);
        if by > 0 {
            let new = || ShownImage { img: img.clone(), billboards: 0, names: Vec::new(), file: None };
            g.world_images.entry(key).or_insert_with(new).billboards += 1;
        } else if let Some(w) = g.world_images.get_mut(&key) {
            w.billboards -= 1;
            if w.billboards == 0
                && let Some(gone) = g.world_images.remove(&key)
            {
                for name in gone.names {
                    let k = (id.clone(), name);
                    if g.world_image_names.get(&k) == Some(&img.id) {
                        g.world_image_names.remove(&k);
                    }
                }
                if let Some(file) = gone.file {
                    let k = (id.clone(), file);
                    if g.world_image_files.get(&k) == Some(&img.id) {
                        g.world_image_files.remove(&k);
                    }
                }
            }
        }
    }

    fn shape_drop(&self, id: &ModId, h: Handle) -> Option<LiveKey> {
        let mut g = self.gfx.borrow_mut();
        let s = g.shapes.remove(id, h)?;
        if let Some(t) = g.world_totals.get_mut(id) {
            t.take(s.totals());
            if t.shapes == 0 {
                g.world_totals.remove(id);
            }
        }
        g.world_dirty = true;
        if let Some(img) = &s.image {
            Self::world_image_shown(&mut g, id, img, -1);
        }
        Some(s.live)
    }

    fn shape_add(&self, cx: &CallCx<'_>, s: Shape) -> ApiResult<Handle> {
        let main = cx.main()?;
        let id = cx.mod_id.clone();
        let live = self.live_key();
        let h = {
            let mut g = self.gfx.borrow_mut();
            let mine = g.world_totals.get(&id).copied().unwrap_or_default();
            if mine.shapes >= WORLD_SHAPES_PER_MOD {
                return Err(ApiError::limit(format!(
                    "the mod has {} world shapes already: release one first",
                    mine.shapes
                )));
            }
            let triangles = mine.triangles + s.triangles();
            if triangles > WORLD_MODEL_TRIANGLES {
                return Err(ApiError::limit(format!(
                    "the mod's models would draw {triangles} triangles, over the {WORLD_MODEL_TRIANGLES} a mod may have"
                )));
            }
            let items = mine.items + s.cost();
            if items > WORLD_ITEMS_PER_MOD {
                return Err(ApiError::limit(format!(
                    "the mod's world shapes would come to {items} primitives, over the {WORLD_ITEMS_PER_MOD} a mod may have (a line is 1, a box 12, a circle {WORLD_CIRCLE_SEGMENTS}, a text 1 a byte)"
                )));
            }
            let img = s.image.clone();
            let counts = s.totals();
            let h =
                g.shapes.insert(&id, Shape { live, ..s }).ok_or_else(|| ApiError::limit("the world layer is full"))?;
            g.world_totals.entry(id.clone()).or_default().add(counts);
            g.world_dirty = true;
            if let Some(img) = &img {
                Self::world_image_shown(&mut g, &id, img, 1);
            }
            h
        };
        let owner = id.clone();
        self.live_hold(main, &id, live, "a world shape".into(), move |s, _| {
            s.shape_drop(&owner, h);
        });
        Ok(h)
    }

    fn shape_change(&self, cx: &CallCx<'_>, h: Handle, f: impl FnOnce(&mut Shape) -> ApiResult<()>) -> ApiResult<()> {
        let mut g = self.gfx.borrow_mut();
        let s = g.shapes.get_mut(cx.mod_id, h).ok_or_else(|| ApiError::stale("world shape"))?;
        let mut t = s.clone();
        f(&mut t)?;
        let (was, now) = (s.totals(), t.totals());
        *s = t;
        if was != now
            && let Some(m) = g.world_totals.get_mut(cx.mod_id)
        {
            m.take(was);
            m.add(now);
        }
        g.world_dirty = true;
        Ok(())
    }

    /// At the frame's end: the passes published when any changed, and the world layer when any shape changed, one
    /// follows an actor, or the marker layer changed.
    pub(crate) fn gfx_step(&mut self, main: &MainThread) {
        self.shots_step();
        let hosts = self.hosts();
        // (the marker layer's shapes, drawn with the mods' own: shared.rs)
        let markers_moved = self.markers_step();
        let markers = self.marker_shapes_now();
        self.models_step();
        let order = Rc::clone(self.load_order.get_mut());
        let place = |id: &ModId| order.iter().position(|o| o == id).unwrap_or(order.len());
        let g = self.gfx.get_mut();
        if g.dirty {
            g.dirty = false;
            let mut list: Vec<(PostPoint, i32, u64, PostPass)> = Vec::new();
            for (h, owner, e) in g.effects.iter() {
                let output = e.point == EffectPoint::Output;
                // (an output effect's place: its order, then the load order; 2^16 mods at most in a load order)
                let at = i32::try_from(place(owner)).unwrap_or(i32::MAX).min(0xFFFF);
                let key = if output { e.order.saturating_mul(0x1_0000).saturating_add(at) } else { at };
                let first = &e.steps[0];
                let steps = if output {
                    e.steps
                        .iter()
                        .map(|st| PostStep {
                            code: st.source.clone(),
                            spirv: Arc::clone(&st.spirv),
                            block: st.block.clone(),
                            size: st.size,
                            format: st.format,
                            inputs: st.inputs.clone(),
                            fills: st.fills.clone(),
                        })
                        .collect()
                } else if first.inputs.iter().any(|i| i.from == InputFrom::Depth) {
                    // (a screen effect with the scene's depth: its one pass's inputs and fills, for the renderer)
                    vec![PostStep {
                        code: first.source.clone(),
                        spirv: Arc::clone(&first.spirv),
                        block: first.block.clone(),
                        size: first.size,
                        format: first.format,
                        inputs: first.inputs.clone(),
                        fills: first.fills.clone(),
                    }]
                } else {
                    Vec::new()
                };
                list.push((
                    point_of(e.point),
                    key,
                    e.made,
                    PostPass {
                        id: u64::from(h.id) << 32 | u64::from(h.generation),
                        kind: if output { PostKind::Output } else { PostKind::Shader },
                        point: point_of(e.point),
                        order: key,
                        code: (!output).then(|| first.source.clone()),
                        spirv: (!output).then(|| Arc::clone(&first.spirv)),
                        block: if output { Vec::new() } else { first.block.clone() },
                        enabled: e.enabled,
                        revision: e.revision,
                        owner: owner.to_string(),
                        steps,
                        hdr: e.hdr,
                        when: e.when,
                        split: e.split,
                        nits32: e.nits32,
                        program: e.program,
                    },
                ));
            }
            list.sort_by_key(|(pt, pl, made, _)| (*pt as u8, *pl, *made));
            let passes: Vec<PostPass> = list.into_iter().map(|(_, _, _, p)| p).collect();
            if let Some(post) = &hosts.post {
                post.publish(&passes);
            }
        }
        let following = g.shapes.iter().any(|(_, _, s)| s.follow.is_some());
        if !(g.world_dirty || following || markers_moved) {
            return;
        }
        g.world_dirty = false;
        // (the shapes read where they are: no copy of each a frame, thousands of them while one moves)
        let mut out = Vec::new();
        for (h, _, s) in g.shapes.iter() {
            if !s.visible {
                continue;
            }
            // (a shape that follows an actor: at the actor's position this frame, a model turned with it too; not drawn
            // while it is not listed)
            let (base, turn) = match s.follow {
                None => ([0.0; 3], None),
                Some(a) => match game_core::actors::find(
                    main,
                    game_core::actors::Handle { id: a.id, generation: a.generation },
                ) {
                    Some(game_core::actors::Actor { pos: Some(p), rot, .. }) => (p.map(f64::from), rot),
                    _ => continue,
                },
            };
            let at = |v: [f64; 3]| [(v[0] + base[0]) as f32, (v[1] + base[1]) as f32, (v[2] + base[2]) as f32];
            let shape = match s.kind {
                Kind::Line => WorldDrawShape::Line(at(s.a), at(s.b)),
                Kind::Box => WorldDrawShape::Box(at(s.a), at(s.b)),
                Kind::Circle => WorldDrawShape::Circle { center: at(s.a), radius: s.radius as f32 },
                Kind::Billboard => WorldDrawShape::Billboard {
                    at: at(s.a),
                    text: s.text.clone(),
                    image: s.image.clone(),
                    background: s.background.map_or([0.0; 4], rgba),
                    size: s.size as f32,
                    pixels: s.pixels,
                },
                Kind::Model => {
                    let Some(mesh) = &s.mesh else { continue };
                    let (rot, off) = match turn {
                        // (its place and facing from the actor's own: the offset turned with it)
                        Some(r) => {
                            let a = s.a.map(|v| v as f32);
                            let off = [0, 1, 2]
                                .map(|k| f64::from(r[k * 3] * a[0] + r[k * 3 + 1] * a[1] + r[k * 3 + 2] * a[2]));
                            (mat3(&r, &s.rot), off)
                        }
                        None => (s.rot, s.a),
                    };
                    let at = [base[0] + off[0], base[1] + off[1], base[2] + off[2]];
                    WorldDrawShape::Model { mesh: Arc::clone(mesh), transform: transform(&rot, s.scale, at) }
                }
            };
            out.push(WorldDraw {
                id: u64::from(h.id) << 32 | u64::from(h.generation),
                shape,
                color: rgba(s.color),
                width: s.width as f32,
                occlude: match s.occlude {
                    WorldOcclude::Hide => 0,
                    WorldOcclude::Fade => 1,
                    WorldOcclude::None => 2,
                },
                max_distance: s.far as f32,
                fade: s.fade.unwrap_or(s.far / 5.0) as f32,
            });
        }
        out.extend(markers.iter().cloned());
        if out.is_empty() && !g.world_published {
            return;
        }
        g.world_published = !out.is_empty();
        if let Some(w) = &hosts.world {
            w.publish(&out);
        }
    }
}

impl GfxApi for Services {
    fn model(&self, cx: &mut CallCx<'_>, path: &str, promise: Promise) -> ApiResult<()> {
        self.model_load(cx, path, promise)
    }

    fn effect(&self, cx: &mut CallCx<'_>, options: &Json) -> ApiResult<Handle> {
        let main = cx.main()?;
        let o = options.to_value()?;
        let Some(obj) = o.as_object() else {
            return Err(ApiError::argument("options is an object { shader, at?, params?, inputs? }"));
        };
        if let Some(k) = obj.keys().find(|k| !["shader", "at", "params", "inputs"].contains(&k.as_str())) {
            return Err(ApiError::argument(format!(
                "options has no field {:?} (shader, at, params, inputs)",
                k.chars().take(64).collect::<String>()
            )));
        }
        let Some(rel) = obj.get("shader").and_then(serde_json::Value::as_str) else {
            return Err(ApiError::argument("options.shader is the path of a .glsl file in the mod's folder"));
        };
        let point = match obj.get("at") {
            None => EffectPoint::AfterUpscale,
            Some(a) => a
                .as_str()
                .and_then(EffectPoint::by_name)
                .filter(|p| !matches!(p, EffectPoint::Output | EffectPoint::AfterDraw))
                .ok_or_else(|| ApiError::argument("options.at is one of beforeUpscale, afterUpscale, beforeHud (an output effect is gfx.outputEffect's)"))?,
        };
        let depth = depth_asked(obj.get("inputs"), point)?;
        let id = cx.mod_id.clone();
        self.compiles_uncounted(cx, || {
            self.screen_effect_make_with(main, &id, rel, obj.get("params"), point, ShaderFiles::Folder, depth)
        })
    }

    fn output_effect(&self, cx: &mut CallCx<'_>, options: &Json) -> ApiResult<Handle> {
        let main = cx.main()?;
        let o = options.to_value()?;
        let id = cx.mod_id.clone();
        self.compiles_uncounted(cx, || self.output_effect_make(main, &id, &o, ShaderFiles::Folder))
    }

    fn screenshot(&self, cx: &mut CallCx<'_>, options: &ScreenshotOptions, promise: Promise) -> ApiResult<()> {
        let _ = cx.main()?;
        let name = match options.name.as_deref() {
            Some(n) if shot_name_ok(n) => n.to_owned(),
            Some(_) => return Err(ApiError::argument("a screenshot's name is 1 to 64 of A-Z a-z 0-9 _ -")),
            None => shot_time_name(),
        };
        let id = cx.mod_id.clone();
        let mut g = self.gfx.borrow_mut();
        if g.shots.iter().filter(|(m, ..)| *m == id).count() >= SHOTS_PER_MOD {
            return Err(ApiError::limit(format!("a mod has at most {SHOTS_PER_MOD} screenshots waiting")));
        }
        let Some(dir) = g.shots_dir.as_ref().map(|d| d.join(shot_folder(&id))) else {
            crate::bindings::resolve::gfx_screenshot(promise, Json::null());
            return Ok(());
        };
        let file = dir.join(format!("{name}.png"));
        let ticket =
            self.disk.make_dirs(&dir).then(|| host_sys::render::screenshot(&self.disk.host_path(&file))).flatten();
        match ticket {
            Some(t) => g.shots.push((id, t, file, promise, self.frame_no())),
            None => crate::bindings::resolve::gfx_screenshot(promise, Json::null()),
        }
        Ok(())
    }

    fn coat(&self, cx: &mut CallCx<'_>, options: &Json) -> ApiResult<Handle> {
        let main = cx.main()?;
        self.coat_make(main, cx.mod_id, &options.to_value()?)
    }

    fn renderer(&self, _cx: &mut CallCx<'_>) -> ApiResult<RendererState> {
        Ok(self.renderer_state())
    }

    fn set_re_shade_split(&self, cx: &mut CallCx<'_>, split: &Json) -> ApiResult<()> {
        let split = match split.to_value()? {
            serde_json::Value::Null => None,
            v => Some(v.as_f64().ok_or_else(|| ApiError::argument("split is a share of the width, 0 to 1, or null"))?),
        };
        self.reshade_split_set(cx.mod_id, split)
    }
}

impl Services {
    /// `make`, its shaders' compiles counted in no budget: the call's host is told of them
    /// ([`crate::call::CallHost::uncounted`]), so the calling script's deadline moves on by them, as by a TypeScript
    /// compile. A first compile takes tens of ms (the budget is a few); one cached, or a system mod's prebuilt
    /// SPIR-V, none. The effect is made, and ready, within the call all the same.
    pub(crate) fn compiles_uncounted<T>(
        &self,
        cx: &mut CallCx<'_>,
        make: impl FnOnce() -> ApiResult<T>,
    ) -> ApiResult<T> {
        self.gfx.borrow_mut().compiles = (0, 0);
        let r = make();
        let (cpu, wall) = std::mem::take(&mut self.gfx.borrow_mut().compiles);
        if wall > 0 || cpu > 0 {
            cx.host.uncounted(cpu, wall);
        }
        r
    }

    /// A screen effect of one pass over the picture (`gfx.effect`) or after a program's draws
    /// (`gfx.programs.afterDraw`, `point` [`EffectPoint::AfterDraw`]): its shader loaded and checked, its params set.
    pub(crate) fn screen_effect_make(
        &self,
        main: &MainThread,
        id: &ModId,
        rel: &str,
        params: Option<&serde_json::Value>,
        point: EffectPoint,
        files: ShaderFiles<'_>,
    ) -> ApiResult<Handle> {
        self.screen_effect_make_with(main, id, rel, params, point, files, false)
    }

    /// [`Self::screen_effect_make`], with the scene's depth at binding 1 when `depth` (`inputs: ["depth"]`, at
    /// `beforeUpscale` only: [`depth_asked`]).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn screen_effect_make_with(
        &self,
        main: &MainThread,
        id: &ModId,
        rel: &str,
        params: Option<&serde_json::Value>,
        point: EffectPoint,
        files: ShaderFiles<'_>,
        depth: bool,
    ) -> ApiResult<Handle> {
        let id = id.clone();
        self.effect_room(&id)?;
        let (spirv, info, source) = self.shader_load(&id, rel, files)?;
        let (inputs, fills) = screen_inputs(rel, &info, depth)?;
        let mut block = vec![0; info.block_bytes];
        if let Some(p) = params {
            apply_params(&info, p, &mut block)?;
        }
        let nparams = info.params.len();
        let words = spirv.len() * 4;
        let step = Step {
            path: rel.to_owned(),
            spirv,
            info,
            block,
            source,
            size: StepSize::Output,
            format: StepFormat::Rgba16f,
            inputs,
            fills,
        };
        let h = self.effect_insert(main, &id, point, vec![step], (0, false, OutputWhen::Always, false))?;
        host_sys::log::info(&format!(
            "mod runtime: {id}: effect {}: {rel} at {}{} ({nparams} params, {words} bytes of SPIR-V)",
            h.id,
            point.name(),
            if depth { " with the scene's depth" } else { "" },
        ));
        Ok(h)
    }

    /// An effect's program, for one after a program's draws (set once, as it is made).
    pub(crate) fn effect_program_set(&self, id: &ModId, h: Handle, program: u64) {
        let mut g = self.gfx.borrow_mut();
        if let Some(e) = g.effects.get_mut(id, h) {
            e.program = program;
            g.dirty = true;
        }
    }
}

/// A screenshot's name from the clock: `YYYYMMDD-HHMMSS-mmm`, UTC.
fn shot_time_name() -> String {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let (secs, ms) = ((ms / 1000) as i64, ms % 1000);
    let (days, s) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // (civil from days: Howard Hinnant's)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}-{ms:03}", s / 3600, s / 60 % 60, s % 60)
}

impl Services {
    /// The screenshots the renderer finished settled: their path, or null when not written, when no frame was shown for
    /// [`SHOT_WAIT_FRAMES`], or when the mod stopped (the renderer may still write the file then).
    fn shots_step(&mut self) {
        let now = self.frame_no();
        let g = self.gfx.get_mut();
        if g.shots.is_empty() {
            return;
        }
        let running = self.running.get_mut();
        for (id, ticket, file, promise, asked) in std::mem::take(&mut g.shots) {
            let state = host_sys::render::screenshot_state(ticket);
            // (a mod's tests ask as "tests:<id>": it is their mod that runs)
            let runs = running.contains_key(id.as_str().strip_prefix("tests:").unwrap_or(id.as_str()));
            if state == host_sys::render::Shot::Waiting && runs && now - asked < SHOT_WAIT_FRAMES {
                g.shots.push((id, ticket, file, promise, asked));
                continue;
            }
            let v = if state == host_sys::render::Shot::Written {
                Json::from_value(&serde_json::Value::String(file.to_string_lossy().into_owned()))
                    .unwrap_or_else(|_| Json::null())
            } else {
                Json::null()
            };
            crate::bindings::resolve::gfx_screenshot(promise, v);
        }
    }

    /// The renderer's state now (`gfx.renderer()`): the tier, HDR presenting, the game's own HDR presented, the Insert
    /// menu open. With no renderer, none of them.
    #[must_use]
    pub fn renderer_state(&self) -> RendererState {
        let f = self.hosts().post.as_ref().map(|p| p.renderer()).unwrap_or_default();
        RendererState { tier: f.tier.map(i64::from), hdr: f.hdr, native_hdr: f.native_hdr, menu_open: f.menu_open }
    }
}

impl Services {
    /// `LimitError` when the mod has its 8 effects, or the mods their 64.
    fn effect_room(&self, id: &ModId) -> ApiResult<()> {
        let g = self.gfx.borrow();
        let mine = g.effects.count_of(id);
        if mine >= FX_PER_MOD {
            return Err(ApiError::limit(format!("the mod has {mine} effects already: release one first")));
        }
        if g.effects.len() >= FX_MAX {
            return Err(ApiError::limit(format!("the mods have {} effects already", g.effects.len())));
        }
        Ok(())
    }

    /// A shader of the mod's, its `.glsl`, compiled now (the host's [`ShaderCompiler`](super::host::ShaderCompiler),
    /// cached by the game) or, for a system mod, the `.glsl.spv` the build compiled beside it: its SPIR-V checked
    /// against the effects' template, what the check found, and its source (the module keeps the source it was
    /// compiled from, which is to be the `.glsl` as it is now).
    fn shader_load(
        &self,
        id: &ModId,
        rel: &str,
        files: ShaderFiles<'_>,
    ) -> ApiResult<(Arc<[u32]>, ShaderInfo, String)> {
        let Some(post) = self.hosts().post.clone() else {
            return Err(ApiError::not_available("gfx effects (no renderer takes effects)"));
        };
        let (words, source) = self.shader_compiled(id, rel, files)?;
        let info = post.check(&words).map_err(|why| ApiError::argument(format!("{rel:.200}: {why}")))?;
        // (compiled from the .glsl as it is now: the compiler keeps the source in the module)
        let lf = |s: &str| s.replace("\r\n", "\n");
        let Some(kept) = &info.source else {
            return Err(ApiError::argument(format!("{rel:.200}: its SPIR-V keeps no source (docs/modding/gfx.md)")));
        };
        if lf(kept) != lf(&source) {
            return Err(ApiError::argument(format!(
                "{rel:.200}: its compiled effect was made from another version of it: build the game again"
            )));
        }
        Ok((words, info, source))
    }

    /// A shader's SPIR-V (compiled now, or a system mod's prebuilt `.glsl.spv`) and its source.
    fn shader_compiled(&self, id: &ModId, rel: &str, files: ShaderFiles<'_>) -> ApiResult<(Arc<[u32]>, String)> {
        if !path_ok(rel) {
            return Err(ApiError::argument(format!(
                "{rel:.200}: not a path inside the mod's folder ('/'-separated, no '..')"
            )));
        }
        if !rel.ends_with(".glsl") || rel.len() < 5 {
            return Err(ApiError::argument(format!(
                "{rel:.200}: a shader is a .glsl file (the game compiles it: docs/modding/gfx.md)"
            )));
        }
        let read = |path: &str, limit: usize| -> Result<Vec<u8>, String> {
            match files {
                ShaderFiles::Folder => self.mod_file(id, path, limit),
                ShaderFiles::Given(list) => match list.iter().find(|(p, _)| *p == path) {
                    Some((_, b)) if b.len() <= limit => Ok(b.to_vec()),
                    Some(_) => Err(format!("larger than {limit} bytes")),
                    None => Err("not found".into()),
                },
            }
        };
        let glsl = read(rel, GLSL_MAX).map_err(|why| ApiError::argument(format!("{rel:.200}: {why}")))?;
        let source = String::from_utf8_lossy(&glsl).into_owned();
        // (a system mod's effects come compiled in the build, its trust hash over them; any other mod's are compiled
        // here, from its .glsl as it is now)
        let spv_rel = format!("{rel}.spv");
        let prebuilt = if self.is_system(id) { read(&spv_rel, SPIRV_MAX_WORDS * 4).ok() } else { None };
        let words: Arc<[u32]> = match prebuilt {
            Some(spv) => {
                if spv.len() % 4 != 0 {
                    return Err(ApiError::argument(format!("{rel:.200}: its .spv is not SPIR-V")));
                }
                spv.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
            }
            None => {
                let Some(compiler) = self.hosts().shaders.clone() else {
                    return Err(ApiError::not_available("a mod's screen effects (no shader compiler here)"));
                };
                let name = rel.rsplit('/').next().unwrap_or(rel);
                let (c0, w0) = (host_sys::time::thread_user_ns(), host_sys::time::now_ns());
                let compiled = compiler.compile(&source, name);
                // (a failed compile is not cached: excused, a loop of them would hold the game with no fault)
                if compiled.is_ok() {
                    let mut g = self.gfx.borrow_mut();
                    g.compiles.0 += host_sys::time::thread_user_ns() - c0;
                    g.compiles.1 += host_sys::time::now_ns() - w0;
                }
                let words = compiled.map_err(|why| {
                    let lines: Vec<String> = why.lines().take(8).map(|l| format!("{rel:.200}:{l:.300}")).collect();
                    ApiError::argument(format!("{rel:.200}: did not compile: {}", lines.join(" | ")))
                })?;
                if words.len() > SPIRV_MAX_WORDS {
                    return Err(ApiError::argument(format!("{rel:.200}: compiled, larger than an effect may be")));
                }
                words.into()
            }
        };
        Ok((words, source))
    }

    /// An effect listed (drawn from the next frame on) and kept in the journal: its handle.
    fn effect_insert(
        &self,
        main: &MainThread,
        id: &ModId,
        point: EffectPoint,
        steps: Vec<Step>,
        (order, hdr, when, nits32): (i32, bool, OutputWhen, bool),
    ) -> ApiResult<Handle> {
        let what = format!("a screen effect ({})", steps.first().map_or("", |s| s.path.as_str()));
        let live = self.live_key();
        let h = {
            let mut g = self.gfx.borrow_mut();
            g.made += 1;
            let made = g.made;
            let e = Effect {
                point,
                enabled: true,
                made,
                revision: 0,
                live,
                steps,
                order,
                hdr,
                when,
                split: None,
                nits32,
                program: 0,
            };
            let h = g.effects.insert(id, e).ok_or_else(|| ApiError::limit("the mods' effects are full"))?;
            g.dirty = true;
            h
        };
        let owner = id.clone();
        self.live_hold(main, id, live, what, move |s, _| {
            s.effect_drop(&owner, h);
        });
        Ok(h)
    }

    /// `gfx.outputEffect`, for a script mod (its folder's shaders) and a built-in one (the shaders it carries): its
    /// options checked, each pass's shader loaded and checked, its first params set.
    pub fn output_effect_make(
        &self,
        main: &MainThread,
        id: &ModId,
        options: &serde_json::Value,
        files: ShaderFiles<'_>,
    ) -> ApiResult<Handle> {
        let spec = gfx_output::spec_of(options)?;
        self.effect_room(id)?;
        let mut steps = Vec::with_capacity(spec.passes.len());
        for (i, p) in spec.passes.iter().enumerate() {
            let at = format!("options.passes[{i}] ({:.200})", p.shader);
            let (spirv, info, source) = self.shader_load(id, &p.shader, files)?;
            let fills = gfx_output::fills_of(&at, &info, p.inputs.len())?;
            let mut block = vec![0; info.block_bytes];
            if let Some(v) = &p.params {
                let took = gfx_output::apply_known(&info, v, &mut block)?;
                if let Some(k) = gfx_output::unknown(v, &took) {
                    let names: Vec<&str> =
                        info.params.iter().map(|p| p.name.as_str()).filter(|n| Fill::named(n).is_none()).collect();
                    return Err(ApiError::argument(format!(
                        "{at}: the shader has no param {k:?} (it has {})",
                        if names.is_empty() { "none".into() } else { names.join(", ") }
                    )));
                }
            }
            steps.push(Step {
                path: p.shader.clone(),
                spirv,
                info,
                block,
                source,
                size: p.size,
                format: p.format,
                inputs: p.inputs.clone(),
                fills,
            });
        }
        let n = steps.len();
        let first = steps[0].path.clone();
        let h =
            self.effect_insert(main, id, EffectPoint::Output, steps, (spec.order, spec.hdr, spec.when, spec.nits32))?;
        host_sys::log::info(&format!(
            "mod runtime: {id}: output effect {}: {n} passes from {first:.200} (order {}, {}, drawn {})",
            h.id,
            spec.order,
            if spec.hdr { "nits in HDR" } else { "the SDR picture" },
            spec.when.name()
        ));
        Ok(h)
    }

    /// An effect's params set by name, in every pass that has the name (`Effect.set`).
    pub fn effect_params_set(&self, id: &ModId, this: Handle, v: &serde_json::Value) -> ApiResult<()> {
        let mut g = self.gfx.borrow_mut();
        let e = g.effects.get_mut(id, this).ok_or_else(|| ApiError::stale("effect"))?;
        let mut next: Vec<Vec<u8>> = e.steps.iter().map(|s| s.block.clone()).collect();
        if e.point == EffectPoint::Output {
            let mut took = Vec::new();
            for (st, b) in e.steps.iter().zip(next.iter_mut()) {
                took.extend(gfx_output::apply_known(&st.info, v, b)?);
            }
            if let Some(k) = gfx_output::unknown(v, &took) {
                return Err(ApiError::argument(format!("no pass of the effect has a param {k:?}")));
            }
        } else {
            apply_params(&e.steps[0].info, v, &mut next[0])?;
        }
        let changed = e.steps.iter().zip(&next).any(|(s, b)| &s.block != b);
        if changed {
            for (s, b) in e.steps.iter_mut().zip(next) {
                s.block = b;
            }
            e.revision = e.revision.wrapping_add(1);
            g.dirty = true;
        }
        Ok(())
    }
}

impl EffectApi for Services {
    fn set(&self, cx: &mut CallCx<'_>, this: Handle, params: &Json) -> ApiResult<()> {
        let v = params.to_value()?;
        self.effect_params_set(cx.mod_id, this, &v)
    }

    fn set_split(&self, cx: &mut CallCx<'_>, this: Handle, split: &Json) -> ApiResult<()> {
        let split = match split.to_value()? {
            serde_json::Value::Null => None,
            v => Some(v.as_f64().ok_or_else(|| ApiError::argument("split is a share of the width, 0 to 1, or null"))?),
        };
        self.effect_split_set(cx.mod_id, this, split)
    }

    fn set_enabled(&self, cx: &mut CallCx<'_>, this: Handle, enabled: bool) -> ApiResult<()> {
        let mut g = self.gfx.borrow_mut();
        let e = g.effects.get_mut(cx.mod_id, this).ok_or_else(|| ApiError::stale("effect"))?;
        if e.enabled != enabled {
            e.enabled = enabled;
            e.revision = e.revision.wrapping_add(1);
            g.dirty = true;
        }
        Ok(())
    }

    fn info(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<EffectInfo> {
        self.effect_info_of(cx.mod_id, this)
    }

    fn release(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<()> {
        self.effect_release(cx.mod_id, this);
        Ok(())
    }
}

impl Services {
    /// An output effect's before/after line set (`Effect.setSplit`): a share of the width, or `None` for none.
    pub fn effect_split_set(&self, id: &ModId, this: Handle, split: Option<f64>) -> ApiResult<()> {
        let mut g = self.gfx.borrow_mut();
        let e = g.effects.get_mut(id, this).ok_or_else(|| ApiError::stale("effect"))?;
        if e.point != EffectPoint::Output {
            return Err(ApiError::argument(
                "setSplit is an output effect's (gfx.outputEffect): this one is gfx.effect's",
            ));
        }
        let split = match split {
            None => None,
            Some(v) if (0.0..=1.0).contains(&v) => Some(v as f32),
            Some(v) => {
                return Err(ApiError::argument(format!("split is a share of the width, 0 to 1 (or null), given {v}")));
            }
        };
        if e.split != split {
            e.split = split;
            e.revision = e.revision.wrapping_add(1);
            g.dirty = true;
        }
        Ok(())
    }

    /// The ReShade preset's before/after line (`gfx.setReShadeSplit`): the last mod to set it holds it, and its stop
    /// clears it (`reshade_split_drop`).
    pub fn reshade_split_set(&self, id: &ModId, split: Option<f64>) -> ApiResult<()> {
        let split = match split {
            None => None,
            Some(v) if (0.0..=1.0).contains(&v) => Some(v as f32),
            Some(v) => {
                return Err(ApiError::argument(format!("split is a share of the width, 0 to 1 (or null), given {v}")));
            }
        };
        self.gfx.borrow_mut().reshade_split = split.map(|_| id.clone());
        if let Some(p) = self.hosts().post.clone() {
            p.reshade_split(split);
        }
        Ok(())
    }

    /// A stopping mod's ReShade line goes with it.
    pub fn reshade_split_drop(&self, id: &ModId) {
        let held = self.gfx.borrow().reshade_split.as_ref() == Some(id);
        if held {
            self.gfx.borrow_mut().reshade_split = None;
            if let Some(p) = self.hosts().post.clone() {
                p.reshade_split(None);
            }
        }
    }

    /// What the renderer last did with a mod's effect (`Effect.info`).
    pub fn effect_info_of(&self, id: &ModId, this: Handle) -> ApiResult<EffectInfo> {
        let g = self.gfx.borrow();
        let e = g.effects.get(id, this).ok_or_else(|| ApiError::stale("effect"))?;
        let report = self
            .hosts()
            .post
            .as_ref()
            .and_then(|p| p.report(u64::from(this.id) << 32 | u64::from(this.generation)))
            .unwrap_or_default();
        let state = if report.unsupported {
            EffectState::Unsupported
        } else if report.stopped.is_some() {
            EffectState::Stopped
        } else if report.running && e.enabled {
            EffectState::Running
        } else {
            EffectState::Waiting
        };
        Ok(EffectInfo {
            at: e.point,
            enabled: e.enabled,
            state,
            reason: report.stopped.or(report.why.filter(|_| report.unsupported)),
            gpu_ms: report.gpu_ms.filter(|g| *g > 0.0),
        })
    }

    /// A mod's effect taken off (`Effect.release`; a second release does nothing).
    pub fn effect_release(&self, id: &ModId, this: Handle) {
        self.live_end(self.effect_drop(id, this));
    }
}

impl GfxWorldApi for Services {
    fn model(&self, cx: &mut CallCx<'_>, model: Handle, at: &Vec3, options: &ModelOptions) -> ApiResult<Handle> {
        let mut s = Shape::new(Kind::Model);
        s.mesh = Some(self.model_mesh(cx.mod_id, model)?);
        s.a = point_ok("at", at)?;
        let o = options;
        let r = Rotation { yaw: o.yaw.unwrap_or(0.0), pitch: o.pitch.unwrap_or(0.0), roll: o.roll.unwrap_or(0.0) };
        s.rot = rotation_ok("options' yaw, pitch and roll", &r)?;
        if let Some(k) = o.scale {
            s.scale = scale_ok("options.scale", k)?;
        }
        if let Some(c) = &o.color {
            s.color = color_ok("options.color", c)?;
        }
        if let Some(oc) = o.occlude {
            s.occlude = oc;
        }
        distances(o.max_distance, o.fade, &mut s)?;
        self.shape_add(cx, s)
    }

    fn line(&self, cx: &mut CallCx<'_>, from: &Vec3, to: &Vec3, style: &WorldStyle) -> ApiResult<Handle> {
        let mut s = Shape::new(Kind::Line);
        s.a = point_ok("from", from)?;
        s.b = point_ok("to", to)?;
        style_into(style, &mut s)?;
        self.shape_add(cx, s)
    }

    fn r#box(&self, cx: &mut CallCx<'_>, min: &Vec3, max: &Vec3, style: &WorldStyle) -> ApiResult<Handle> {
        let mut s = Shape::new(Kind::Box);
        s.a = point_ok("min", min)?;
        s.b = point_ok("max", max)?;
        if (0..3).any(|k| s.a[k] > s.b[k]) {
            return Err(ApiError::argument(format!(
                "a box's min is not more than its max on any axis (min {{{}, {}, {}}}, max {{{}, {}, {}}})",
                min.x, min.y, min.z, max.x, max.y, max.z
            )));
        }
        style_into(style, &mut s)?;
        self.shape_add(cx, s)
    }

    fn circle(&self, cx: &mut CallCx<'_>, center: &Vec3, radius: f64, style: &WorldStyle) -> ApiResult<Handle> {
        let mut s = Shape::new(Kind::Circle);
        s.a = point_ok("center", center)?;
        if !(radius > 0.0 && radius <= 1000.0) {
            return Err(ApiError::argument(format!("radius is more than 0 and at most 1000 metres, given {radius}")));
        }
        s.radius = radius;
        style_into(style, &mut s)?;
        self.shape_add(cx, s)
    }

    fn billboard(&self, cx: &mut CallCx<'_>, at: &Vec3, options: &BillboardOptions) -> ApiResult<Handle> {
        let mut s = Shape::new(Kind::Billboard);
        s.a = point_ok("at", at)?;
        let o = options;
        if o.image.is_some() && o.text.is_some() {
            return Err(ApiError::argument("a billboard shows an image or a text, not both: make two billboards"));
        }
        if o.size.is_some() && o.pixels.is_some() {
            return Err(ApiError::argument(
                "a billboard's height is in metres (size) or on the screen (pixels), not both",
            ));
        }
        if let Some(z) = o.size {
            if !(0.02..=50.0).contains(&z) {
                return Err(ApiError::argument(format!("options.size is from 0.02 to 50 metres, given {z}")));
            }
            s.size = z;
        }
        if let Some(p) = o.pixels {
            if !(4.0..=540.0).contains(&p) {
                return Err(ApiError::argument(format!("options.pixels is from 4 to 540, given {p}")));
            }
            s.size = p;
            s.pixels = true;
        }
        if let Some(c) = &o.color {
            s.color = color_ok("options.color", c)?;
        }
        if let Some(b) = &o.background {
            if o.text.is_none() {
                return Err(ApiError::argument("options.background is a text's: this billboard has no text"));
            }
            s.background = Some(color_ok("options.background", b)?);
        }
        if let Some(oc) = o.occlude {
            s.occlude = oc;
        }
        distances(o.max_distance, o.fade, &mut s)?;
        if let Some(t) = &o.text {
            if t.len() > WORLD_TEXT || t.contains('\0') {
                return Err(ApiError::argument(format!(
                    "a billboard's text is at most {WORLD_TEXT} bytes of UTF-8 with no NUL, given {}",
                    t.len()
                )));
            }
            s.text = Some(t.clone());
        }
        if let Some(path) = &o.image {
            if !path_ok(path) {
                return Err(ApiError::argument(format!(
                    "options.image: {path:.200}: not a path inside the mod's folder"
                )));
            }
            let (img, keys) = self.world_image(cx.mod_id, path)?;
            let iid = img.id;
            s.image = Some(img);
            let h = self.shape_add(cx, s)?;
            self.world_image_named(cx.mod_id, iid, keys);
            return Ok(h);
        }
        self.shape_add(cx, s)
    }
}

impl WorldShapeApi for Services {
    fn move_to(&self, cx: &mut CallCx<'_>, this: Handle, at: &Vec3) -> ApiResult<()> {
        let p = point_ok("at", at)?;
        self.shape_change(cx, this, |s| {
            // (a line or a box moves whole: its second point by as much)
            if matches!(s.kind, Kind::Line | Kind::Box) {
                for ((b, to), from) in s.b.iter_mut().zip(p).zip(s.a) {
                    *b += to - from;
                }
            }
            s.a = p;
            Ok(())
        })
    }

    fn set_points(&self, cx: &mut CallCx<'_>, this: Handle, a: &Vec3, b: &Vec3) -> ApiResult<()> {
        let (pa, pb) = (point_ok("a", a)?, point_ok("b", b)?);
        self.shape_change(cx, this, |s| {
            if !matches!(s.kind, Kind::Line | Kind::Box) {
                return Err(ApiError::argument("setPoints is a line's or a box's"));
            }
            if s.kind == Kind::Box && (0..3).any(|k| pa[k] > pb[k]) {
                return Err(ApiError::argument("a box's min is not more than its max on any axis"));
            }
            s.a = pa;
            s.b = pb;
            Ok(())
        })
    }

    fn set_style(&self, cx: &mut CallCx<'_>, this: Handle, style: &WorldStyle) -> ApiResult<()> {
        self.shape_change(cx, this, |s| style_into(style, s))
    }

    fn set_rotation(&self, cx: &mut CallCx<'_>, this: Handle, rotation: &Rotation) -> ApiResult<()> {
        let r = rotation_ok("rotation", rotation)?;
        self.shape_change(cx, this, |s| {
            if s.kind != Kind::Model {
                return Err(ApiError::argument("setRotation is a model's"));
            }
            s.rot = r;
            Ok(())
        })
    }

    fn set_scale(&self, cx: &mut CallCx<'_>, this: Handle, scale: f64) -> ApiResult<()> {
        let k = scale_ok("scale", scale)?;
        self.shape_change(cx, this, |s| {
            if s.kind != Kind::Model {
                return Err(ApiError::argument("setScale is a model's"));
            }
            s.scale = k;
            Ok(())
        })
    }

    fn set_text(&self, cx: &mut CallCx<'_>, this: Handle, text: &str) -> ApiResult<()> {
        if text.len() > WORLD_TEXT || text.contains('\0') {
            return Err(ApiError::argument(format!(
                "a billboard's text is at most {WORLD_TEXT} bytes of UTF-8 with no NUL"
            )));
        }
        let id = cx.mod_id.clone();
        {
            let g = self.gfx.borrow();
            let s = g.shapes.get(&id, this).ok_or_else(|| ApiError::stale("world shape"))?;
            if s.kind != Kind::Billboard || s.text.is_none() {
                return Err(ApiError::argument("setText is a text billboard's"));
            }
            let mine = g.world_totals.get(&id).map_or(0, |t| t.items).saturating_sub(s.cost());
            if mine + text.len() + usize::from(s.background.is_some()) > WORLD_ITEMS_PER_MOD {
                return Err(ApiError::limit(format!(
                    "the mod's world shapes would come to more than {WORLD_ITEMS_PER_MOD} primitives"
                )));
            }
        }
        self.shape_change(cx, this, |s| {
            s.text = Some(text.to_owned());
            Ok(())
        })
    }

    fn follow(&self, cx: &mut CallCx<'_>, this: Handle, actor: Handle) -> ApiResult<()> {
        self.shape_change(cx, this, |s| {
            s.follow = Some(actor);
            Ok(())
        })
    }

    fn unfollow(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<()> {
        self.shape_change(cx, this, |s| {
            s.follow = None;
            Ok(())
        })
    }

    fn set_visible(&self, cx: &mut CallCx<'_>, this: Handle, visible: bool) -> ApiResult<()> {
        self.shape_change(cx, this, |s| {
            s.visible = visible;
            Ok(())
        })
    }

    fn release(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<()> {
        self.live_end(self.shape_drop(cx.mod_id, this));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::host::{ShaderCompiler, ShaderParam};
    use super::*;

    #[test]
    fn a_world_shape_ends_given_back_or_with_its_mod() {
        let at = |x| Vec3 { x, y: 0.0, z: 0.0 };
        Services::for_tests(Arc::new(crate::disk::MemDisk::new())).live_handle_ends(
            |s, cx| GfxWorldApi::line(s, cx, &at(0.0), &at(1.0), &WorldStyle::default()).unwrap(),
            |s, cx, h| WorldShapeApi::release(s, cx, h).unwrap(),
            |s, id| s.gfx.borrow().shapes.count_of(id),
        );
    }

    #[test]
    fn a_screenshot_goes_to_the_mods_folder_and_settles_with_its_path() {
        use crate::call::{ModId, Settled, Settlements};
        use crate::disk::MemDisk;
        use crate::manifest::{Reader, parse};
        use crate::perms::Grants;
        let main = MainThread::for_tests();
        let disk = Arc::new(MemDisk::new());
        let mut s = Services::for_tests(Arc::clone(&disk) as Arc<dyn crate::disk::Disk>);
        let dir = std::path::PathBuf::from("/user/screenshots");
        s.gfx.get_mut().shots_dir = Some(dir.clone());
        let id = ModId::new("some/photo");
        let json = br#"{"id":"some/photo","name":"X","version":"1.0.0","permissions":["gfx.capture"]}"#;
        let m = Arc::new(parse(json, Reader::Player).unwrap());
        s.mod_starting(&main, &id, &m, &Grants::from_names(["gfx.capture"]), true);
        let to = Arc::new(Settlements::default());
        let mut h = crate::call::Unasked;
        let mut ask = |s: &Services, n: u64, name: Option<&str>| {
            let mut cx = CallCx::on_main(&main, &id, &mut h);
            let o = ScreenshotOptions { name: name.map(str::to_owned) };
            GfxApi::screenshot(s, &mut cx, &o, to.promise(n))
        };
        assert_eq!(ask(&s, 1, Some("bad name")).unwrap_err().class, crate::error::ErrorClass::Argument);
        host_sys::fake::with_render(|r| r.shot_state = 0);
        for n in 2..6 {
            ask(&s, n, Some("tile_0-1")).unwrap();
        }
        assert_eq!(ask(&s, 6, None).unwrap_err().class, crate::error::ErrorClass::Limit, "4 waiting at most");
        s.shots_step();
        assert!(to.take(&main).is_empty(), "the renderer has not written them yet");
        host_sys::fake::with_render(|r| r.shot_state = 1);
        s.shots_step();
        let got = to.take(&main);
        assert_eq!(got.len(), 4);
        // (the path as JSON: its debug text escapes Windows' `\` twice over, so the value itself is compared)
        let want = dir.join("some").join("photo").join("tile_0-1.png").to_string_lossy().into_owned();
        let want = Json::from_value(&serde_json::Value::String(want)).unwrap();
        assert!(got.iter().all(|(_, s)| *s == Settled::Whole(Ok(crate::value::Value::Json(want.clone())))), "{got:?}");
        assert_eq!(
            crate::disk::Disk::kind(&*disk, &dir.join("some").join("photo")),
            Some(crate::disk::EntryKind::Dir),
            "its folder made"
        );
        assert_ne!(shot_folder(&ModId::new("a_b/c")), shot_folder(&ModId::new("a/b_c")), "no two mods share a folder");
        // (a shot the renderer never answers: null once no frame was shown for its wait)
        host_sys::fake::with_render(|r| r.shot_state = 0);
        ask(&s, 7, Some("late")).unwrap();
        s.frame_no.set(s.frame_no.get() + SHOT_WAIT_FRAMES as u64);
        s.shots_step();
        assert!(matches!(to.take(&main).as_slice(), [(7, Settled::Whole(Ok(_)))]), "settled (null) after its wait");
        // (one its tests ask for, "tests:<id>", waits as the mod's own does, and is answered with its path)
        let tests = ModId::new("tests:some/photo");
        let mut cx = CallCx::on_main(&main, &tests, &mut h);
        let o = ScreenshotOptions { name: Some("from-tests".into()) };
        GfxApi::screenshot(&s, &mut cx, &o, to.promise(8)).unwrap();
        s.shots_step();
        assert!(to.take(&main).is_empty(), "the tests' mod runs: not answered before the renderer wrote it");
        host_sys::fake::with_render(|r| r.shot_state = 1);
        s.shots_step();
        let want = dir.join("tests~some").join("photo").join("from-tests.png").to_string_lossy().into_owned();
        let want = Json::from_value(&serde_json::Value::String(want)).unwrap();
        assert_eq!(to.take(&main), [(8, Settled::Whole(Ok(crate::value::Value::Json(want))))]);
        // (and once the mod stops, null at once, as before)
        host_sys::fake::with_render(|r| r.shot_state = 0);
        let o = ScreenshotOptions { name: Some("late-tests".into()) };
        let mut cx = CallCx::on_main(&main, &tests, &mut h);
        GfxApi::screenshot(&s, &mut cx, &o, to.promise(9)).unwrap();
        s.mod_stopped(&main, &id);
        s.shots_step();
        assert!(matches!(to.take(&main).as_slice(), [(9, Settled::Whole(Ok(_)))]), "settled (null): its mod stopped");
    }

    #[test]
    fn a_mods_screenshot_folder_is_never_a_devices_name() {
        // (Windows opens the device for a folder named `nul`, `con` or `com1.x`: an id's part that is one gets `_`
        // first, as the mods' stores' files do, and no id's part begins with `_`)
        let p = |a: &str, b: &str| std::path::Path::new(a).join(b);
        assert_eq!(shot_folder(&ModId::new("nul/photo")), p("_nul", "photo"));
        // (a mod's tests, named "tests:<id>": Windows takes no ':' in a folder's name)
        assert_eq!(shot_folder(&ModId::new("tests:some/photo")), p("tests~some", "photo"));
        assert_eq!(shot_folder(&ModId::new("some/com1.x")), p("some", "_com1.x"));
        assert_eq!(shot_folder(&ModId::new("console/photo")), p("console", "photo"), "a name that only begins as one");
    }

    #[test]
    fn a_screenshots_time_name_is_a_name() {
        let n = shot_time_name();
        assert!(shot_name_ok(&n) && n.len() == 19, "{n}");
        assert!(!shot_name_ok("") && !shot_name_ok("a/b") && !shot_name_ok(&"x".repeat(65)));
    }

    /// `gfx.effect`'s shader compile (its first: 50-75 ms) is told to the call's host as work no budget counts, the
    /// rest of the call is not, nor a failed compile (not cached: a loop of them would hold the game). (It was charged to the script, whose 5 ms budget it blew.)
    #[test]
    fn a_shader_compile_is_told_as_no_budgets() {
        struct Slow;
        impl ShaderCompiler for Slow {
            fn compile(&self, source: &str, _: &str) -> Result<Vec<u32>, String> {
                host_sys::fake::spend_user(60_000_000);
                if source.contains("bad") { Err("1: error: bad".into()) } else { Ok(vec![0x0723_0203]) }
            }
        }
        #[derive(Default)]
        struct Told(Vec<(i64, i64)>);
        impl crate::call::CallHost for Told {
            fn promise(&mut self) -> crate::call::Promise {
                unreachable!()
            }
            fn call_now(&mut self, _cb: crate::value::CallbackId) -> crate::error::ApiResult<crate::value::Value> {
                unreachable!()
            }
            fn keep(&mut self, _cb: crate::value::CallbackId) {}
            fn release(&mut self, _cb: crate::value::CallbackId) {}
            fn charge(&mut self, _bytes: usize) -> Option<crate::call::HeapCharge> {
                None
            }
            fn fault(&mut self, _at: &str, _what: &str) {}
            fn uncounted(&mut self, cpu_ns: i64, wall_ns: i64) {
                self.0.push((cpu_ns, wall_ns));
            }
        }
        let main = MainThread::for_tests();
        let s = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        s.set_hosts(super::super::host::Hosts {
            shaders: Some(Arc::new(Slow) as Arc<dyn ShaderCompiler>),
            ..super::super::host::Hosts::default()
        });
        let id = ModId::new("a/fx");
        let mut told = Told::default();
        for (glsl, ok) in [(&b"void main() {}"[..], true), (&b"bad"[..], false)] {
            let files = [("fx/a.glsl", glsl)];
            let mut cx = CallCx::on_main(&main, &id, &mut told);
            let r = s.compiles_uncounted(&mut cx, || {
                host_sys::fake::spend_user(1_000_000);
                s.shader_compiled(&id, "fx/a.glsl", ShaderFiles::Given(&files))
            });
            assert_eq!(r.is_ok(), ok);
        }
        assert_eq!(told.0, vec![(60_000_000, 60_000_000)], "the good compile alone: a failed one is the mod's time");
        // (a call that compiles nothing tells nothing)
        let mut cx = CallCx::on_main(&main, &id, &mut told);
        s.compiles_uncounted(&mut cx, || Ok(())).unwrap();
        assert_eq!(told.0.len(), 1);
    }

    #[test]
    fn colours_read_with_and_without_alpha() {
        assert_eq!(color_of("#ffcc00"), Some(0xFFCC_00FF));
        assert_eq!(color_of("#11223344"), Some(0x1122_3344));
        assert_eq!(color_of("ffcc00"), None);
        assert_eq!(color_of("#ffcc0"), None);
    }

    #[test]
    fn params_are_written_by_name_and_refused_by_shape() {
        let info = ShaderInfo {
            params: vec![
                ShaderParam { name: "k".into(), offset: 0, components: 1 },
                ShaderParam { name: "tint".into(), offset: 16, components: 3 },
            ],
            block_bytes: 32,
            inputs: 1,
            source: None,
        };
        let mut b = vec![0; 32];
        apply_params(&info, &serde_json::json!({ "k": 2.0, "tint": [1, 0.5, 0] }), &mut b).unwrap();
        assert_eq!(&b[0..4], &2.0f32.to_le_bytes());
        assert_eq!(&b[20..24], &0.5f32.to_le_bytes());
        assert!(apply_params(&info, &serde_json::json!({ "k": [1] }), &mut b).is_err());
        assert!(apply_params(&info, &serde_json::json!({ "tint": [1, 2] }), &mut b).is_err());
        assert!(apply_params(&info, &serde_json::json!({ "nope": 1 }), &mut b).is_err());
    }

    #[test]
    fn the_depth_is_asked_at_before_upscale_only() {
        use serde_json::json;
        let before = EffectPoint::BeforeUpscale;
        assert!(!depth_asked(None, before).unwrap());
        assert!(!depth_asked(Some(&json!([])), before).unwrap());
        assert!(depth_asked(Some(&json!(["depth"])), before).unwrap());
        assert!(depth_asked(Some(&json!(["depth"])), EffectPoint::AfterUpscale).is_err(), "no depth after the upscale");
        assert!(depth_asked(Some(&json!(["depth"])), EffectPoint::BeforeHud).is_err());
        assert!(depth_asked(Some(&json!(["motion"])), before).is_err());
        assert!(depth_asked(Some(&json!(["depth", "depth"])), before).is_err());
        assert!(depth_asked(Some(&json!("depth")), before).is_err());
    }

    #[test]
    fn binding_1_is_the_depth_only_for_an_effect_that_asked() {
        let info = |inputs, params: Vec<ShaderParam>| ShaderInfo { params, block_bytes: 32, inputs, source: None };
        let model = || vec![ShaderParam { name: "depthModel".into(), offset: 16, components: 4 }];
        // (the picture alone: either way)
        let (i, f) = screen_inputs("a.glsl", &info(1, Vec::new()), false).unwrap();
        assert_eq!((i.len(), f.len()), (1, 0));
        // (binding 1 sampled: refused without the depth, the depth with it)
        assert!(screen_inputs("a.glsl", &info(0b11, Vec::new()), false).is_err());
        let (i, f) = screen_inputs("a.glsl", &info(0b11, model()), true).unwrap();
        assert_eq!(i[1], StepInput { from: InputFrom::Depth, nearest: true, black_edge: false });
        assert_eq!(f, [(Fill::DepthModel, 16)]);
        // (binding 2 never; depthModel the renderer's, a vec4, and only with the depth)
        assert!(screen_inputs("a.glsl", &info(0b101, Vec::new()), true).is_err());
        assert!(screen_inputs("a.glsl", &info(1, model()), false).is_err());
        let vec2 = vec![ShaderParam { name: "depthModel".into(), offset: 0, components: 2 }];
        assert!(screen_inputs("a.glsl", &info(0b11, vec2), true).is_err());
        // (and a mod never sets it)
        let mut b = vec![0; 32];
        assert!(
            apply_params(&info(0b11, model()), &serde_json::json!({ "depthModel": [1, 2, 3, 4] }), &mut b).is_err()
        );
    }

    #[test]
    fn a_models_transform_is_its_rotation_scaled_then_its_place() {
        // (yaw 90: its +z forward faces +x)
        let r = game_core::actors::rotation_from_angles(90.0, 0.0, 0.0);
        let t = transform(&r, 2.0, [1.0, 2.0, 3.0]);
        let fwd = [t[2], t[6], t[10]];
        assert!((fwd[0] - 2.0).abs() < 1e-5 && fwd[1].abs() < 1e-5 && fwd[2].abs() < 1e-5, "{fwd:?}");
        assert_eq!([t[3], t[7], t[11]], [1.0, 2.0, 3.0]);
        assert_eq!(mat3(&IDENTITY, &r), r);
        assert_eq!(mat3(&r, &IDENTITY), r);
        // (two turns of 90 are one of 180: forward -z)
        let rr = mat3(&r, &r);
        assert!((rr[8] + 1.0).abs() < 1e-5, "{rr:?}");
        assert!(scale_ok("s", 0.0).is_err() && scale_ok("s", 1.0).is_ok() && scale_ok("s", f64::NAN).is_err());
        let bad = Rotation { yaw: f64::INFINITY, pitch: 0.0, roll: 0.0 };
        assert!(rotation_ok("r", &bad).is_err());
    }

    #[test]
    fn a_model_shape_counts_its_triangles_and_costs_one_primitive() {
        let model = content::assets::gltf::Model { indices: vec![0; 9], ..Default::default() };
        let mut s = Shape::new(Kind::Model);
        s.mesh = Some(Arc::new(WorldMesh { id: 1, model, charge: None }));
        assert_eq!((s.triangles(), s.cost()), (3, 1));
        assert_eq!(Shape::new(Kind::Line).triangles(), 0);
    }

    #[test]
    fn a_text_billboard_costs_a_primitive_a_byte() {
        let mut s = Shape::new(Kind::Billboard);
        s.text = Some("abc".into());
        s.background = Some(1);
        assert_eq!(s.cost(), 4);
        assert_eq!(Shape::new(Kind::Box).cost(), 12);
    }

    /// The renderer draws at most 64 images a world list (`MKWVK_WORLD_IMAGES`) and leaves the rest out: billboards
    /// of one file are one image of them, however many there are, and another file is another.
    #[test]
    fn billboards_of_one_file_are_one_image_of_the_64_a_list_draws() {
        // (a mod's markers: one PNG for a hundred billboards. Each read the file again under an id of its own, and
        //  past the 64th billboard none showed)
        use crate::call::ModId;
        use crate::manifest::{Reader, parse};
        use crate::perms::Grants;
        let main = MainThread::for_tests();
        let disk = Arc::new(crate::disk::MemDisk::new());
        let png = |c: u8| content::assets::png::encode_rgba(1, 1, &[c, c, c, 255]).unwrap();
        disk.put("mods/a/icons/marker.png", png(200));
        disk.put("mods/a/icons/star.png", png(100));
        let mut s = Services::for_tests(Arc::clone(&disk) as Arc<dyn crate::disk::Disk>);
        let id = ModId::new("some/a");
        let json = br#"{"id":"some/a","name":"X","version":"1.0.0","permissions":["gfx.world"]}"#;
        let m = Arc::new(parse(json, Reader::Player).unwrap());
        s.mod_starting(&main, &id, &m, &Grants::from_names(["gfx.world"]), true);
        s.set_mod_root(&id, Some("mods/a".into()));
        let mut h = crate::call::Unasked;
        let mut cx = CallCx::on_main(&main, &id, &mut h);
        let at = Vec3 { x: 0.0, y: 1.0, z: 2.0 };
        let mut add = |file: &str| {
            let o = BillboardOptions { image: Some(file.into()), ..BillboardOptions::default() };
            GfxWorldApi::billboard(&s, &mut cx, &at, &o).unwrap()
        };
        let marks: Vec<Handle> = (0..100).map(|_| add("icons/marker.png")).collect();
        let star = add("icons/star.png");
        let image = |h: Handle| s.gfx.borrow().shapes.get(&id, h).and_then(|sh| sh.image.as_ref()).map(|i| i.id);
        let ids: std::collections::BTreeSet<_> = marks.iter().map(|&h| image(h).expect("an image")).collect();
        assert_eq!(
            ids.len(),
            1,
            "a hundred billboards of one file: one image, not {} of the 64 a list draws",
            ids.len()
        );
        assert!(!ids.contains(&image(star).expect("an image")), "another file: another image");
    }

    /// A mod started with `gfx.world` and its folder at `mods/<name>`, as the loader starts one.
    fn world_mod(s: &mut Services, main: &MainThread, name: &str) -> ModId {
        use crate::manifest::{Reader, parse};
        use crate::perms::Grants;
        let id = ModId::new(format!("some/{name}"));
        let json = format!(r#"{{"id":"some/{name}","name":"X","version":"1.0.0","permissions":["gfx.world"]}}"#);
        let m = Arc::new(parse(json.as_bytes(), Reader::Player).unwrap());
        s.mod_starting(main, &id, &m, &Grants::from_names(["gfx.world"]), true);
        s.set_mod_root(&id, Some(format!("mods/{name}").into()));
        id
    }

    /// A billboard of the mod's `file`: its handle and its image's id, or the error.
    fn image_billboard(s: &Services, main: &MainThread, id: &ModId, file: &str) -> ApiResult<(Handle, u64)> {
        let mut h = crate::call::Unasked;
        let mut cx = CallCx::on_main(main, id, &mut h);
        let o = BillboardOptions { image: Some(file.into()), ..BillboardOptions::default() };
        let b = GfxWorldApi::billboard(s, &mut cx, &Vec3 { x: 0.0, y: 0.0, z: 0.0 }, &o)?;
        let iid = s.gfx.borrow().shapes.get(id, b).and_then(|sh| sh.image.as_ref()).map(|i| i.id).expect("an image");
        Ok((b, iid))
    }

    fn one_pixel(c: u8) -> Vec<u8> {
        content::assets::png::encode_rgba(1, 1, &[c, c, c, 255]).unwrap()
    }

    #[test]
    fn billboards_of_one_image_share_it_until_their_mod_starts_again() {
        // (a mod's markers: one PNG for hundreds of billboards. Each read the file again under an id of its own,
        //  and the renderer draws 64 images a list at most: past the 64th billboard, none showed)
        let main = MainThread::for_tests();
        let disk = Arc::new(crate::disk::MemDisk::new());
        disk.put("mods/a/icons/marker.png", one_pixel(200));
        disk.put("mods/a/icons/star.png", one_pixel(100));
        disk.put("mods/b/icons/marker.png", one_pixel(50));
        let mut s = Services::for_tests(Arc::clone(&disk) as Arc<dyn crate::disk::Disk>);
        let (a, b) = (world_mod(&mut s, &main, "a"), world_mod(&mut s, &main, "b"));
        let (_, first) = image_billboard(&s, &main, &a, "icons/marker.png").unwrap();
        assert_eq!(
            image_billboard(&s, &main, &a, "icons/marker.png").unwrap().1,
            first,
            "the same file: the same image"
        );
        assert_ne!(image_billboard(&s, &main, &a, "icons/star.png").unwrap().1, first, "another file: another");
        let (_, theirs) = image_billboard(&s, &main, &b, "icons/marker.png").unwrap();
        assert_ne!(theirs, first, "another mod's file of the same name: another");
        // (its file changed, then the mod started again, as a reload does: read again, under a new id)
        disk.put("mods/a/icons/marker.png", one_pixel(10));
        s.set_mod_root(&a, Some("mods/a".into()));
        let (h, again) = image_billboard(&s, &main, &a, "icons/marker.png").unwrap();
        assert_ne!(again, first, "read again");
        let pixel = s.gfx.borrow().shapes.get(&a, h).and_then(|sh| sh.image.as_ref()).map(|i| i.rgba[0]);
        assert_eq!(pixel, Some(10));
        assert_eq!(image_billboard(&s, &main, &b, "icons/marker.png").unwrap().1, theirs, "the other mod's kept");
        assert!(image_billboard(&s, &main, &a, "icons/none.png").is_err(), "a missing file is still an error");
    }

    #[test]
    fn a_billboards_image_is_charged_while_a_billboard_shows_it_and_freed_with_the_last() {
        // (a mod cycling through its PNGs, each billboard released: the pixels went with the shapes before the cache
        //  and must still; what its images hold together is bounded however many billboards it may have; and a list
        //  the renderer still holds, the world layer idle, keeps no charge)
        let main = MainThread::for_tests();
        let disk = Arc::new(crate::disk::MemDisk::new());
        for (name, c) in [("one", 1), ("two", 2), ("three", 3)] {
            disk.put(format!("mods/a/{name}.png"), one_pixel(c));
        }
        let mut s = Services::for_tests(Arc::clone(&disk) as Arc<dyn crate::disk::Disk>);
        let a = world_mod(&mut s, &main, "a");
        s.gfx.borrow_mut().world_image_bytes = 2 * 4; // (two 1x1 images)
        let held = |s: &Services| s.gfx.borrow().world_images.len();
        let (one, first) = image_billboard(&s, &main, &a, "one.png").unwrap();
        let (_, two) = image_billboard(&s, &main, &a, "two.png").unwrap();
        // (the list the renderer took last: it holds the image as the game's sink keeps a published list)
        let published = s.gfx.borrow().shapes.get(&a, one).and_then(|sh| sh.image.clone()).expect("its image");
        let e = image_billboard(&s, &main, &a, "three.png").expect_err("a third image is past what they may hold");
        assert_eq!(e.class, crate::error::ErrorClass::Limit);
        assert_eq!(held(&s), 2, "the refused one is not kept");
        assert!(s.shape_drop(&a, one).is_some());
        assert_eq!(held(&s), 1, "no billboard shows it: no longer charged, nor kept by the service");
        let names: Vec<String> = s.gfx.borrow().world_image_names.keys().map(|(_, n)| n.clone()).collect();
        assert_eq!(names, ["two.png"], "its names gone with it, the other image's kept");
        assert_eq!(s.gfx.borrow().world_image_files.len(), 1, "and its file's hash");
        assert_eq!(Arc::strong_count(&published.rgba), 1, "its pixels held by the renderer's list alone");
        let (_, three) = image_billboard(&s, &main, &a, "three.png").expect("room again, the old list still held");
        drop(published);
        let e = image_billboard(&s, &main, &a, "one.png").expect_err("two and three shown: at the bound again");
        assert_eq!(e.class, crate::error::ErrorClass::Limit);
        assert!(three != first && three != two);
    }

    #[test]
    fn a_name_the_disk_opens_as_another_is_that_image() {
        // (a folder mod on Windows: `icons/pin.png` opens `icons/Pin.png`, one file, one image of the 64; on a disk
        //  that keeps case two files of those names are two, unless their bytes are the same: then their pixels are)
        let main = MainThread::for_tests();
        let disk = Arc::new(NoCase::full());
        disk.0.put("mods/a/icons/Pin.png", one_pixel(1));
        let mut s = Services::for_tests(Arc::clone(&disk) as Arc<dyn crate::disk::Disk>);
        let a = world_mod(&mut s, &main, "a");
        disk.0.put("mods/a/Icônes/Épingle.png", one_pixel(2));
        let (_, pin) = image_billboard(&s, &main, &a, "icons/Pin.png").unwrap();
        assert_eq!(image_billboard(&s, &main, &a, "icons/pin.png").unwrap().1, pin, "the file the disk opened");
        assert_eq!(image_billboard(&s, &main, &a, "ICONS/PIN.PNG").unwrap().1, pin, "each part as listed");
        let (_, accent) = image_billboard(&s, &main, &a, "Icônes/Épingle.png").unwrap();
        assert_eq!(image_billboard(&s, &main, &a, "ICÔNES/épingle.png").unwrap().1, accent, "beyond ASCII too");
        // (a Linux folder that folds case opens straße.png as STRASSE.png: one file, one image)
        disk.0.put("mods/a/straße.png", one_pixel(4));
        let (_, street) = image_billboard(&s, &main, &a, "straße.png").unwrap();
        assert_eq!(image_billboard(&s, &main, &a, "STRASSE.png").unwrap().1, street, "folded case: the same file");
        // (a Windows folder holds straße.png and STRASSE.png apart, its case one letter for one: straße.PNG opens the
        //  first, strasse.png the second)
        let windows = Arc::new(NoCase::letter_for_letter());
        windows.0.put("mods/a/straße.png", one_pixel(6));
        windows.0.put("mods/a/STRASSE.png", one_pixel(7));
        let mut s = Services::for_tests(Arc::clone(&windows) as Arc<dyn crate::disk::Disk>);
        let a = world_mod(&mut s, &main, "a");
        let (_, sharp) = image_billboard(&s, &main, &a, "straße.png").unwrap();
        let (_, double) = image_billboard(&s, &main, &a, "STRASSE.png").unwrap();
        assert_ne!(sharp, double, "two files: two");
        assert_eq!(image_billboard(&s, &main, &a, "straße.PNG").unwrap().1, sharp, "the file straße.PNG opens");
        assert_eq!(image_billboard(&s, &main, &a, "strasse.png").unwrap().1, double, "the file strasse.png opens");
        let keeps = Arc::new(crate::disk::MemDisk::new());
        keeps.put("mods/a/icons/Pin.png", one_pixel(1));
        keeps.put("mods/a/icons/pin.png", one_pixel(1));
        keeps.put("mods/a/straße.png", one_pixel(4));
        keeps.put("mods/a/STRASSE.png", one_pixel(5));
        let mut s = Services::for_tests(Arc::clone(&keeps) as Arc<dyn crate::disk::Disk>);
        let a = world_mod(&mut s, &main, "a");
        let (_, upper) = image_billboard(&s, &main, &a, "icons/Pin.png").unwrap();
        assert_eq!(image_billboard(&s, &main, &a, "icons/pin.png").unwrap().1, upper, "two files, the same bytes: one");
        let (_, lower) = image_billboard(&s, &main, &a, "straße.png").unwrap();
        assert_ne!(image_billboard(&s, &main, &a, "STRASSE.png").unwrap().1, lower, "two files alike in case: two");
        assert_eq!(s.gfx.borrow().world_image_files.len(), 3, "one hash an image");
    }

    /// A disk that ignores case: a name opens the first file its folder lists that is alike by its rule (`.1`).
    struct NoCase(crate::disk::MemDisk, fn(&str) -> String);

    impl NoCase {
        /// Alike in full upper case (`straße` is `STRASSE`): a Linux folder that folds case.
        fn full() -> Self {
            Self(crate::disk::MemDisk::new(), str::to_uppercase)
        }

        /// Alike upper-cased one letter for one, a letter that would become two kept (`straße` is `STRAßE`): Windows.
        fn letter_for_letter() -> Self {
            fn upcase(s: &str) -> String {
                s.chars()
                    .map(|c| {
                        let mut u = c.to_uppercase();
                        match (u.next(), u.next()) {
                            (Some(one), None) => one,
                            _ => c,
                        }
                    })
                    .collect()
            }
            Self(crate::disk::MemDisk::new(), upcase)
        }

        fn listed(&self, p: &std::path::Path) -> std::path::PathBuf {
            use crate::disk::Disk;
            let mut out = std::path::PathBuf::new();
            for part in p.components() {
                let part = part.as_os_str().to_string_lossy().into_owned();
                let name = self
                    .0
                    .list(&out)
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|e| e.name)
                    .find(|n| (self.1)(n) == (self.1)(&part))
                    .unwrap_or(part);
                out.push(name);
            }
            out
        }
    }

    impl crate::disk::Disk for NoCase {
        fn read(&self, path: &std::path::Path, limit: usize) -> Result<Vec<u8>, crate::disk::DiskError> {
            self.0.read(&self.listed(path), limit)
        }
        fn read_inside(
            &self,
            root: &std::path::Path,
            rel: &str,
            limit: usize,
        ) -> Result<Vec<u8>, crate::disk::DiskError> {
            self.0.read(&self.listed(&root.join(rel)), limit)
        }
        fn list(&self, dir: &std::path::Path) -> Option<Vec<crate::disk::Entry>> {
            self.0.list(&self.listed(dir))
        }
        fn kind(&self, path: &std::path::Path) -> Option<crate::disk::EntryKind> {
            self.0.kind(&self.listed(path))
        }
        fn write_atomic(&self, _: &std::path::Path, _: &[u8]) -> bool {
            false
        }
        fn write_in_place(&self, _: &std::path::Path, _: &[u8]) -> bool {
            false
        }
        fn rename(&self, _: &std::path::Path, _: &std::path::Path) -> bool {
            false
        }
        fn link(&self, _: &std::path::Path, _: &std::path::Path) -> bool {
            false
        }
        fn remove_file(&self, _: &std::path::Path) -> bool {
            false
        }
        fn remove_dir(&self, _: &std::path::Path) -> bool {
            false
        }
        fn sync_dir(&self, _: &std::path::Path) {}
        fn make_dirs(&self, _: &std::path::Path) -> bool {
            false
        }
        fn edit_lock(&self, _: &std::path::Path) -> Option<crate::disk::EditLock> {
            None
        }
        fn file_lock(&self, _: &std::path::Path, _: bool) -> crate::disk::Locking {
            crate::disk::Locking::Unavailable
        }
    }

    #[test]
    fn a_live_images_names_are_bounded_however_many_spellings_reach_it() {
        // (one billboard kept, a second added and released under ever new spellings of its file: each was kept)
        let main = MainThread::for_tests();
        let disk = Arc::new(NoCase::full());
        disk.0.put("mods/a/pin.png", one_pixel(3));
        let mut s = Services::for_tests(Arc::clone(&disk) as Arc<dyn crate::disk::Disk>);
        let a = world_mod(&mut s, &main, "a");
        let (_, pin) = image_billboard(&s, &main, &a, "pin.png").unwrap();
        for i in 0..64u32 {
            // (each of the name's six letters upper-cased or not: 64 spellings of one file)
            let mut letter = 0;
            let spelling: String = "pin.png"
                .chars()
                .map(|c| {
                    if c == '.' {
                        return c;
                    }
                    letter += 1;
                    if i >> (letter - 1) & 1 == 1 { c.to_ascii_uppercase() } else { c }
                })
                .collect();
            let (b, iid) = image_billboard(&s, &main, &a, &spelling).unwrap();
            assert_eq!(iid, pin, "{spelling}: the same file");
            assert!(s.shape_drop(&a, b).is_some());
        }
        let g = s.gfx.borrow();
        assert!(g.world_image_names.len() <= WORLD_IMAGE_NAMES, "{} names kept", g.world_image_names.len());
        assert_eq!((g.world_images.len(), g.world_image_files.len()), (1, 1));
    }

    #[test]
    fn a_billboard_refused_after_its_image_is_read_leaves_no_name() {
        // (a mod at its shape cap asking for billboards of new PNGs: each refused add left the image's names behind)
        let main = MainThread::for_tests();
        let disk = Arc::new(crate::disk::MemDisk::new());
        disk.put("mods/a/new.png", one_pixel(5));
        let mut s = Services::for_tests(Arc::clone(&disk) as Arc<dyn crate::disk::Disk>);
        let a = world_mod(&mut s, &main, "a");
        {
            let mut h = crate::call::Unasked;
            let cx = CallCx::on_main(&main, &a, &mut h);
            for _ in 0..WORLD_SHAPES_PER_MOD {
                s.shape_add(&cx, Shape::new(Kind::Line)).unwrap();
            }
        }
        let e = image_billboard(&s, &main, &a, "new.png").expect_err("past the shape cap");
        assert_eq!(e.class, crate::error::ErrorClass::Limit);
        let g = s.gfx.borrow();
        assert!(g.world_image_names.is_empty() && g.world_images.is_empty(), "nothing kept for the refused one");
        assert!(g.world_image_files.is_empty());
    }

    #[test]
    fn a_stopped_mods_images_are_forgotten() {
        let main = MainThread::for_tests();
        let disk = Arc::new(crate::disk::MemDisk::new());
        disk.put("mods/a/marker.png", one_pixel(9));
        let mut s = Services::for_tests(Arc::clone(&disk) as Arc<dyn crate::disk::Disk>);
        let id = world_mod(&mut s, &main, "a");
        let (b, _) = image_billboard(&s, &main, &id, "marker.png").unwrap();
        let pixels = s.gfx.borrow().shapes.get(&id, b).and_then(|sh| sh.image.clone()).expect("its image").rgba;
        s.mod_stopped(&main, &id);
        let g = s.gfx.borrow();
        assert!(g.world_images.is_empty() && g.world_image_names.is_empty(), "a stopped mod's images forgotten");
        assert!(g.world_image_files.is_empty());
        assert_eq!(Arc::strong_count(&pixels), 1, "and their pixels held by nothing of the service's");
    }

    /// A mod's shapes are counted as they are added, changed and dropped (no walk over them at each add), the count
    /// always the walk's, up to the primitives' cap, and none left once the mod stops.
    #[test]
    fn a_mods_shapes_are_counted_as_they_come_change_and_go() {
        use crate::call::ModId;
        use crate::disk::MemDisk;
        use crate::manifest::{Reader, parse};
        use crate::perms::Grants;
        let main = MainThread::for_tests();
        let mut s = Services::for_tests(Arc::new(MemDisk::new()) as Arc<dyn crate::disk::Disk>);
        let id = ModId::new("some/markers");
        let json = br#"{"id":"some/markers","name":"X","version":"1.0.0","permissions":["gfx.capture"]}"#;
        let m = Arc::new(parse(json, Reader::Player).unwrap());
        s.mod_starting(&main, &id, &m, &Grants::from_names(["gfx.capture"]), true);
        let kept = |s: &Services| s.gfx.borrow().world_totals.get(&id).copied().unwrap_or_default();
        let walked = |s: &Services| {
            let g = s.gfx.borrow();
            let mut t = WorldTotals::default();
            for (_, _, sh) in g.shapes.iter().filter(|(_, o, _)| **o == id) {
                t.add(sh.totals());
            }
            t
        };
        let mut h = crate::call::Unasked;
        let mut cx = CallCx::on_main(&main, &id, &mut h);
        let line = s.shape_add(&cx, Shape::new(Kind::Line)).unwrap();
        let mut text = Shape::new(Kind::Billboard);
        text.text = Some("ab".into());
        let label = s.shape_add(&cx, text).unwrap();
        assert_eq!(kept(&s), WorldTotals { shapes: 2, items: 3, triangles: 0 });
        WorldShapeApi::set_text(&s, &mut cx, label, "abcde").unwrap();
        assert_eq!(kept(&s), WorldTotals { shapes: 2, items: 6, triangles: 0 }, "the text's bytes");
        assert!(s.shape_drop(&id, line).is_some());
        assert_eq!(kept(&s), WorldTotals { shapes: 1, items: 5, triangles: 0 });
        // (lines to the primitives' cap: more shapes than the old 2,000, then a LimitError)
        let more = WORLD_ITEMS_PER_MOD - 5;
        for _ in 0..more {
            s.shape_add(&cx, Shape::new(Kind::Line)).unwrap();
        }
        assert_eq!(kept(&s), WorldTotals { shapes: more + 1, items: WORLD_ITEMS_PER_MOD, triangles: 0 });
        assert_eq!(kept(&s), walked(&s));
        let past = s.shape_add(&cx, Shape::new(Kind::Line)).unwrap_err();
        assert_eq!(past.class, crate::error::ErrorClass::Limit);
        // (a text grown past the cap by setText: refused, the text and the count as they were)
        let full = WorldTotals { shapes: more + 1, items: WORLD_ITEMS_PER_MOD, triangles: 0 };
        let grown = WorldShapeApi::set_text(&s, &mut cx, label, "abcdef").unwrap_err();
        assert_eq!(grown.class, crate::error::ErrorClass::Limit);
        assert_eq!(kept(&s), full, "the refused edit leaves the count as it was");
        assert_eq!(kept(&s), walked(&s));
        let text = |s: &Services| s.gfx.borrow().shapes.get(&id, label).and_then(|sh| sh.text.clone());
        assert_eq!(text(&s).as_deref(), Some("abcde"));
        WorldShapeApi::set_text(&s, &mut cx, label, "abcd").unwrap();
        assert_eq!(text(&s).as_deref(), Some("abcd"), "a shorter one fits");
        assert_eq!(kept(&s), walked(&s));
        s.mod_stopped(&main, &id);
        assert_eq!(s.gfx.borrow().world_totals.get(&id), None, "none once the mod stops");
    }

    /// A measurement, not a check (`--ignored --nocapture`): the frame's world list built again (one shape moved a
    /// frame) for a mod's markers, half lines and half one-dot text billboards, at the old cap and near the new.
    #[test]
    #[ignore = "a measurement"]
    fn the_world_list_of_many_shapes_built_a_frame() {
        use crate::call::ModId;
        use crate::disk::MemDisk;
        use crate::manifest::{Reader, parse};
        use crate::perms::Grants;
        let main = MainThread::for_tests();
        let id = ModId::new("some/markers");
        let json = br#"{"id":"some/markers","name":"X","version":"1.0.0","permissions":["gfx.capture"]}"#;
        let m = Arc::new(parse(json, Reader::Player).unwrap());
        for want in [2000usize, 10_000] {
            // (each size from no shapes: the adds timed are all of its shapes)
            let mut s = Services::for_tests(Arc::new(MemDisk::new()) as Arc<dyn crate::disk::Disk>);
            s.mod_starting(&main, &id, &m, &Grants::from_names(["gfx.capture"]), true);
            let mut made = 0;
            let mut h = crate::call::Unasked;
            let cx = CallCx::on_main(&main, &id, &mut h);
            let adding = std::time::Instant::now();
            while made < want {
                let mut sh = Shape::new(if made % 2 == 0 { Kind::Line } else { Kind::Billboard });
                if sh.kind == Kind::Billboard {
                    sh.text = Some("\u{b7}".into());
                }
                sh.a = [made as f64 * 0.01, 1.0, 2.0];
                s.shape_add(&cx, sh).unwrap();
                made += 1;
            }
            let added = adding.elapsed();
            let frames = 200u32;
            let t = std::time::Instant::now();
            for _ in 0..frames {
                s.gfx.get_mut().world_dirty = true;
                s.gfx_step(&main);
            }
            eprintln!("{want} shapes: {:?} a build; the adds {added:?}", t.elapsed() / frames);
        }
    }
}
