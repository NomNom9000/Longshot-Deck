//! A face's icon for each pad input as pictures: the glyph (the game's own for the Switch face, else Kenney's),
//! drawn large and fitted in a square, its silhouette and its holes (the letter in a button).

use super::faces::{self, PADDLE, PADDLE_ICON, PADS, SWITCH_ICON};
use crate::font::outline::Outline;
use crate::raster::{Filter, Image};
use build_core::{Error, Result};

/// The glyphs of a face's icons.
pub struct Icons {
    outlines: Vec<Option<Outline>>,
    upem: f64,
}

/// An icon's three masks, each `size` x `size`.
pub struct Masks {
    /// The icon, smooth.
    pub icon: Image,
    /// Its silhouette: inside its outer edge, the holes filled.
    pub shape: Image,
    /// Its holes (the letter in a button), off the icon's soft rim.
    pub holes: Image,
}

impl Icons {
    /// The icons of `face`: the game's font's for `switch` (`game`: the unwrapped font), else the face's Kenney font
    /// (`kenney`), then the paddles', the same on both, from `paddles` ([`faces::PADDLE_FONT`]). For `keyboard`, `game`
    /// is the generated prompt font, indexed by virtual key.
    pub fn new(face: &str, game: &[u8], kenney: Option<&[u8]>, paddles: Option<&[u8]>) -> Result<Icons> {
        fn parse<'b>(b: &'b [u8], what: &str) -> Result<ttf_parser::Face<'b>> {
            let f = ttf_parser::Face::parse(b, 0)
                .map_err(|e| Error::format(what, format!("not a font this reads ({e})")))?;
            // (an em of a few units makes a glyph thousands of pixels at the icons' scale)
            if f.units_per_em() < 64 {
                return Err(Error::format(what, format!("{} units an em: not a font this reads", f.units_per_em())));
            }
            Ok(f)
        }
        // (the paddles' in the units of the face's own font)
        let paddles = |upem: f64| -> Result<Vec<Option<Outline>>> {
            let bytes = paddles.ok_or_else(|| Error::format(faces::PADDLE_FONT, "Kenney's font is missing"))?;
            let f = parse(bytes, faces::PADDLE_FONT)?;
            let scale = upem / f64::from(f.units_per_em());
            Ok(PADDLE_ICON
                .iter()
                .map(|name| f.glyph_index_by_name(name).map(|g| Outline::of(&f, g).transformed(scale, 0.0, 0.0)))
                .collect())
        };
        if face == "switch" {
            let f = parse(game, "the game's icon font")?;
            let upem = f64::from(f.units_per_em());
            let outlines = SWITCH_ICON
                .iter()
                .map(|&c| char::from_u32(c).and_then(|c| f.glyph_index(c)).map(|g| Outline::of(&f, g)))
                .chain(paddles(upem)?)
                .collect();
            return Ok(Icons { outlines, upem });
        }
        if face == "keyboard" {
            let f = parse(game, "the generated prompt font")?;
            let outlines = std::iter::once(None)
                .chain((1..256).map(|key| {
                    char::from_u32(super::keys::KEY_BASE + key)
                        .and_then(|c| f.glyph_index(c))
                        .map(|g| Outline::of(&f, g))
                }))
                .collect();
            return Ok(Icons { outlines, upem: f64::from(f.units_per_em()) });
        }
        let spec = faces::face(face).ok_or_else(|| Error::format("prompts", format!("no face {face}")))?;
        let bytes = kenney.ok_or_else(|| Error::format(spec.font, "Kenney's font is missing"))?;
        let f = parse(bytes, spec.font)?;
        // (a glyph counts when the font maps a code point to it, as the Python's reverse cmap did)
        let mut mapped = std::collections::HashSet::new();
        if let Some(cmap) = f.tables().cmap {
            for s in cmap.subtables {
                if s.is_unicode() {
                    s.codepoints(|c| {
                        if let Some(g) = s.glyph_index(c) {
                            mapped.insert(g.0);
                        }
                    });
                }
            }
        }
        let upem = f64::from(f.units_per_em());
        let outlines = PADS[..PADDLE]
            .iter()
            .map(|pad| {
                let name = spec.icon(pad)?;
                let g = f.glyph_index_by_name(&name).filter(|g| mapped.contains(&g.0))?;
                Some(kenney_prompt_outline(&f, g, &name, face == "ps5"))
            })
            .chain(paddles(upem)?)
            .collect();
        Ok(Icons { outlines, upem })
    }

    /// Whether the face has an icon for pad input `pad` (a number of [`PADS`]).
    pub fn has(&self, pad: usize) -> bool {
        self.outlines[pad].is_some()
    }

    /// The icon of `pad` as masks of `size` x `size`, centred: the glyph drawn at `size` x 4 pixels an em, cut to its
    /// pixels, fitted (Lanczos) and its silhouette and holes found.
    pub fn masks(&self, pad: usize, size: usize) -> Masks {
        let empty =
            || Masks { icon: Image::grey(size, size), shape: Image::grey(size, size), holes: Image::grey(size, size) };
        let Some(o) = &self.outlines[pad] else { return empty() };
        let Some((x0, y0, x1, y1)) = o.bounds() else { return empty() };
        let scale = (size * 4) as f64 / self.upem;
        // (whole pixels from the pen's origin, as a font renderer places the glyph)
        let (px0, py0) = ((x0 * scale).floor(), (-y1 * scale).floor());
        let (w, h) = (((x1 * scale).ceil() - px0) as usize + 1, ((-y0 * scale).ceil() - py0) as usize + 1);
        // (a glyph of more than two ems is no icon: drawn, it would be a picture of any size)
        if w > 8 * size || h > 8 * size {
            return empty();
        }
        let drawn = o.rasterize(scale, px0 / scale, -py0 / scale, w, h);
        let Some((bx0, by0, bx1, by1)) = drawn.bbox() else { return empty() };
        let g = drawn.crop(bx0 as i64, by0 as i64, bx1 as i64, by1 as i64);
        let s = size as f64 / g.width.max(g.height) as f64;
        let fit = |v: usize| ((v as f64 * s).round_ties_even() as usize).max(1);
        let g = g.resize(fit(g.width), fit(g.height), Filter::Lanczos);
        let mut icon = Image::grey(size, size);
        icon.place(&g, ((size - g.width.min(size)) / 2) as i64, ((size - g.height.min(size)) / 2) as i64);
        // (what the corner reaches from a margin round the icon is its outside)
        let mut outside = Image::new(size + 4, size + 4, 1, &[255]);
        outside.place(&icon.threshold(127).invert(), 2, 2);
        outside.flood(0, 0, 128);
        let shape = outside.crop(2, 2, size as i64 + 2, size as i64 + 2).map(|v| if v == 128 { 0 } else { 255 });
        let inner = shape.rank(5, false); // (the soft rim of the icon is not a hole)
        let holes = inner.multiply(&icon.invert());
        Masks { icon, shape, holes }
    }
}

/// Enlarge the four DualSense marks inside their existing Kenney button outline. Keep the largest contour, which is
/// the outside of the button, so the glyph's bounds and advance stay the same in native text and textures.
pub(super) fn kenney_prompt_outline(
    font: &ttf_parser::Face<'_>,
    glyph: ttf_parser::GlyphId,
    name: &str,
    dualsense: bool,
) -> Outline {
    let mut outline = Outline::of(font, glyph);
    if !dualsense
        || !matches!(
            name,
            "playstation_button_cross"
                | "playstation_button_circle"
                | "playstation_button_square"
                | "playstation_button_triangle"
        )
    {
        return outline;
    }
    let Some((left, bottom, right, top)) = outline.bounds() else { return outline };
    let Some((rim, _)) = outline
        .contours
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| Outline::contour_area(a).abs().total_cmp(&Outline::contour_area(b).abs()))
    else {
        return outline;
    };
    const SCALE: f64 = 1.25;
    let mut enlarged =
        outline.transformed(SCALE, (left + right) * (1.0 - SCALE) * 0.5, (bottom + top) * (1.0 - SCALE) * 0.5);
    std::mem::swap(&mut enlarged.contours[rim], &mut outline.contours[rim]);
    enlarged
}

/// How much of `m` is lit, 0 to 1 (the mean of its values over 255).
pub fn coverage(m: &Image) -> f64 {
    m.data.iter().map(|&v| f64::from(v)).sum::<f64>() / 255.0 / m.data.len().max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttf_parser::OutlineBuilder;

    #[test]
    fn each_paddle_has_the_outline_of_its_own_glyph() {
        let bytes = include_bytes!("../../../../../third_party/kenney_input/kenney_input_xbox_series.otf");
        let deck = include_bytes!("../../../../../third_party/kenney_input/kenney_input_steam_deck.otf");
        let font = ttf_parser::Face::parse(deck, 0).unwrap();
        for face in ["switch", "xbox"] {
            let icons = Icons::new(face, bytes, Some(bytes), Some(deck)).unwrap();
            let scale = icons.upem / f64::from(font.units_per_em());
            for (paddle, glyph) in [
                ("rpaddle1", "steamdeck_button_r4"),
                ("lpaddle1", "steamdeck_button_l4"),
                ("rpaddle2", "steamdeck_button_r5"),
                ("lpaddle2", "steamdeck_button_l5"),
            ] {
                let own = Outline::of(&font, font.glyph_index_by_name(glyph).unwrap()).transformed(scale, 0.0, 0.0);
                assert_eq!(icons.outlines[faces::pad(paddle)], Some(own), "{face}: {paddle}");
            }
        }
    }

    #[test]
    fn ps5_marks_grow_inside_the_existing_button_silhouette() {
        let bytes = include_bytes!("../../../../../third_party/kenney_input/kenney_input_playstation_series.otf");
        let deck = include_bytes!("../../../../../third_party/kenney_input/kenney_input_steam_deck.otf");
        let font = ttf_parser::Face::parse(bytes, 0).unwrap();
        let baseline = Icons::new("ps4", &[], Some(bytes), Some(deck)).unwrap();
        let enlarged = Icons::new("ps5", &[], Some(bytes), Some(deck)).unwrap();
        for pad in ["south", "east", "west", "north"] {
            let index = PADS.iter().position(|p| *p == pad).unwrap();
            let name = faces::face("ps5").unwrap().icon(pad).unwrap();
            let glyph = font.glyph_index_by_name(&name).unwrap();
            let original = Outline::of(&font, glyph);
            let actual = enlarged.outlines[index].as_ref().unwrap();
            assert_eq!(baseline.outlines[index].as_ref(), Some(&original), "PS4 {pad}");
            assert_eq!(actual.bounds(), original.bounds(), "outer bounds of {pad}");

            let before = baseline.masks(index, 64);
            let after = enlarged.masks(index, 64);
            assert_eq!(before.shape.data, after.shape.data, "outer silhouette of {pad}");
            let (x0, y0, x1, y1) = before.holes.threshold(127).bbox().unwrap();
            let (a0, b0, a1, b1) = after.holes.threshold(127).bbox().unwrap();
            assert!(a1 - a0 >= x1 - x0 + 5, "width of {pad}: ({x0},{y0})-({x1},{y1}) to ({a0},{b0})-({a1},{b1})");
            assert!(b1 - b0 >= y1 - y0 + 5, "height of {pad}");
        }
        let shoulder = PADS.iter().position(|p| *p == "lshoulder").unwrap();
        assert_eq!(enlarged.outlines[shoulder], baseline.outlines[shoulder]);
    }

    #[test]
    fn a_glyph_far_past_its_em_draws_no_picture_of_its_size() {
        let mut o = Outline::default();
        o.move_to(0.0, 0.0);
        o.line_to(1.0e9, 0.0);
        o.line_to(1.0e9, 1.0e9);
        o.close();
        let icons = Icons { outlines: vec![Some(o)], upem: 1000.0 };
        let started = std::time::Instant::now();
        let m = icons.masks(0, 64);
        assert!(m.icon.width == 64 && started.elapsed() < std::time::Duration::from_secs(5));
    }
}
