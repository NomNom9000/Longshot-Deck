//! Widescreen and ultrawide: the hook sites `wide.*` and `ui.*`, each after one of the game's instructions
//! and the HUD's layouts (host/hos_wide_ui.c).
//!
//! The build e0f3ccfa (the game's 1.1.1) addresses and fields this mod reads and writes, its own (they were
//! `game_core::layout`'s: the core names no mod).

use game_core::mem::Field;
use guest::GameFn;

/// 16:9, the game's ratio.
pub const SIXTEEN_NINE: f32 = 16.0 / 9.0;
/// A ratio within this of 16:9 is 16:9.
pub const RATIO_NEAR: f32 = 0.01;
/// The size register at `wide.outSize`, `wide.outSizeOther` and `wide.sceneSize`, just made by its `movk`
/// (`{2560, 1440}` the picture's, `{1920, 1080}` the scene's).
pub const SIZE_REG: usize = 8;
/// Where sead's perspective projection keeps its ratio (culling reads it there).
pub const PROJECTION_RATIO: Field<u32> = Field::new(0xb0);
/// `wide.cameraRatio`: the camera's ratio just loaded (`ldr s0, [x19, #0x140]`), copied into the projection the
/// renderer reads: nothing stored back.
pub const CAMERA_RATIO: RatioSite = RatioSite { vreg: 0, base: None };
/// `wide.projectionRatio` (sead's perspective projection's matrix update, `ldp s0, s1, [x0, #0xac]`): the ratio in
/// s1, the projection in x0.
pub const PROJECTION_RATIO_SITE: RatioSite = RatioSite { vreg: 1, base: Some(0) };
/// `wide.projectionRatioCopy` (an inlined copy): s3, x21.
pub const PROJECTION_RATIO_COPY: RatioSite = RatioSite { vreg: 3, base: Some(21) };
/// `wide.projectionRatioCopy2`: s3, x0.
pub const PROJECTION_RATIO_COPY2: RatioSite = RatioSite { vreg: 3, base: Some(0) };
/// `wide.projectionRatioCopy3`: s1, x2.
pub const PROJECTION_RATIO_COPY3: RatioSite = RatioSite { vreg: 1, base: Some(2) };

/// A site where a ratio was just loaded into `s<vreg>`, and (`base`) the register holding the projection it is
/// stored back to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RatioSite {
    /// The vector register holding the ratio.
    pub vreg: usize,
    /// The register holding the projection, `None` when nothing is stored back.
    pub base: Option<usize>,
}

/// `wide.clearance`: the camera's near-plane clearance (`ldr s10, [x19, #0x51c]`), at main+0x71a844.
pub const CLEARANCE: ClearanceSite = ClearanceSite { vreg: 10, main_offset: 0x71_a844 };
/// `wide.clearanceFollow`: its follow-up branch's `ldr s14, [x19, #0x51c]`, at main+0x71b624.
pub const CLEARANCE_FOLLOW: ClearanceSite = ClearanceSite { vreg: 14, main_offset: 0x71_b624 };

/// A clearance site: the register its ratio is in, and its place in main (for the diagnostics' log).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClearanceSite {
    /// The vector register.
    pub vreg: usize,
    /// The site's offset in main.
    pub main_offset: u32,
}

/// `wide.hud`: the 2D canvas, x0 (after the canvas setup's `ldp q1, q4, [x2]`).
pub const HUD_CANVAS_REG: usize = 0;
/// The canvas's screen, this far before it: its first word is the screen's vtable.
pub const HUD_CANVAS_SCREEN_BACK: u64 = 0x1b8;
/// The UI projection's across row (q1).
pub const HUD_ROW_X_VREG: usize = 1;
/// ... its up row (q4).
pub const HUD_ROW_Y_VREG: usize = 4;
/// The UI's full-screen orthographic projection across (a 3840 x 2160 grid): only that projection is scaled.
pub const UI_M00: f32 = 2.0 / 3840.0;
/// ... and up (the second lane of the up row).
pub const UI_M11: f32 = 2.0 / 2160.0;

/// `wide.bubble` (after `fmul s1, s2, s1`): the speech bubble's place across times 1920 (s0) ...
pub const BUBBLE_X_VREG: usize = 0;
/// ... and up times 1080 (s1).
pub const BUBBLE_Y_VREG: usize = 1;

/// `wide.movie` (after the movie layer's draw `ldp x9, x8, [x19, #0x18]`): the frame register its viewport is
/// kept below (x29).
pub const MOVIE_FRAME_REG: usize = 29;
/// The viewport, this far below the frame.
pub const MOVIE_VIEWPORT_BELOW: u64 = 40;
/// The viewport's min x (a float's bits; x29 - 32).
pub const MOVIE_MIN_X: Field<u32> = Field::new(8);
/// The viewport's max x (x29 - 24).
pub const MOVIE_MAX_X: Field<u32> = Field::new(16);
/// The viewport's min y (x29 - 28).
pub const MOVIE_MIN_Y: Field<u32> = Field::new(12);
/// The viewport's max y (x29 - 20).
pub const MOVIE_MAX_Y: Field<u32> = Field::new(20);
/// A picture narrower than 16:9 by this much (its ratio below 16:9 times it) letterboxes a movie.
pub const MOVIE_NARROW: f32 = 0.99;

/// `wide.savePicture`: `SetViewport(x, y, w, h)` in w1-w4, after the viewport helper's (f_802a46e0) `ldr x8, [x8]`,
/// before its `blr x8`.
pub const SAVE_X_REG: usize = 1;
/// ... y.
pub const SAVE_Y_REG: usize = 2;
/// ... width.
pub const SAVE_W_REG: usize = 3;
/// ... height.
pub const SAVE_H_REG: usize = 4;
/// The save picture's texture (its JPEG), across.
pub const SAVE_W: u32 = 543;
/// ... and up.
pub const SAVE_H: u32 = 306;

/// `ui.calcDirty` (x0 the pane, w8 its dirty bits just loaded) and `ui.paneDirty` (w8): the bits register.
pub const DIRTY_REG: usize = 8;
/// The pane at `ui.calcDirty`.
pub const CALC_PANE_REG: usize = 0;
/// The dirty bit that has f_8154caa0 remake a pane's transform (f_8154cab0).
pub const DIRTY_TRANSFORM: u32 = 0x40;
/// The native calculation's text layout and draw invalidation bits.
pub const DIRTY_TEXT: u32 = 0x120000;
/// A text pane's supported dirty bits, compared before requesting a text rebuild.
pub const PANE_ALLOWED_DIRTY: Field<u32> = Field::new(4);
/// A text pane's attachment. Its +8 points to the box, whose +8 points back at the pane.
pub const PANE_TEXT_LINK: Field<u64> = Field::new(8);
/// The TextBox pointer in the pane's attachment.
pub const TEXT_LINK_BOX: Field<u64> = Field::new(8);
/// The TextBox's backlink to its owning Pane.
pub const TEXT_BOX_PANE: Field<u64> = Field::new(8);
/// Pane flag type for the native text box.
pub const PANE_TEXT: u32 = 2;
/// The dirty bit that has the game remake a pane's rectangle.
pub const DIRTY_RECT: u32 = 4;
/// `ui.paneParent` (after `ldr w8, [x0, #0x30]`): the parent pane (x0).
pub const PARENT_REG: usize = 0;
/// `ui.paneNoParent` (after `ldp q0, q1, [sp, #0x40]`): the capture pane the pane is in (x0; no pane when it is in none).
pub const CAPTURE_REG: usize = 0;
/// `ui.panePlaced` (after `stur d3, [x19, #0x4c]`): the pane whose translation was just stored (x19).
pub const PLACED_REG: usize = 19;
/// `ui.paneSize` (after `ldp s0, s1, [x0, #0x58]`, f_8154ac30): the pane (x0), its drawn width in s0 and height in
/// s1.
pub const SIZE_PANE_REG: usize = 0;
/// The drawn width.
pub const SIZE_W_VREG: usize = 0;
/// The drawn height.
pub const SIZE_H_VREG: usize = 1;
/// `ui.layoutBuilt` (after `add x0, x19, #0x10`: f_81545d60 returned): the layout whose panes were just built.
pub const BUILT_LAYOUT_REG: usize = 19;
/// `ui.listSetup` (after `mov x19, x0` in f_8151eb00): the list's engine, about to count its item slots by its pane's
/// width.
pub const LIST_ENGINE_REG: usize = 19;
/// A list's engine's owner.
pub const LIST_OWNER: Field<u64> = Field::new(0x10);
/// A list's engine's own pane's index in its layout.
pub const LIST_PANE: Field<u32> = Field::new(0x28);
/// The owner's layout.
pub const OWNER_LAYOUT: Field<u64> = Field::new(0x60);
/// `ui.pictureConstants` (after `ldp x8, x9, [sp, #8]`): the drawer (x19) ...
pub const BG_DRAWER_REG: usize = 19;
/// ... the pane (x20) ...
pub const BG_PANE_REG: usize = 20;
/// ... and what it draws with (x23): its +0x18 and +0x20 are the pack's other two arguments.
pub const BG_INFO_REG: usize = 23;
/// The packed constants, as the drawer will keep them (x8, x9 after the pack).
pub const BG_PACKED_X8: usize = 8;
/// ... the second word.
pub const BG_PACKED_X9: usize = 9;
/// `ui.pictureDraw` (the start of f_81550720): the drawer (x0) ...
pub const DRAW_DRAWER_REG: usize = 0;
/// ... and what it draws with (x1).
pub const DRAW_WITH_REG: usize = 1;

pub use game_core::layout::menus::{
    LAYOUT_COUNT, LAYOUT_PANES, LAYOUT_RES, PANE_LAYOUT, PANE_SIZE, PANE_X, PANE_Y, RES_NAME, RES_PANE_NAMES,
};
/// A pane's dirty bits (its first word).
pub const PANE_DIRTY: Field<u32> = Field::new(0);
/// A pane's final 3x4 transform (+0x28 ... +0x54): 12 floats, four columns of three: the across axis, the up axis, the
/// depth axis, then the translation (floats 9 to 11, [`PANE_X`] and [`PANE_Y`] its first two).
pub const PANE_TRANSFORM: u64 = 0x28;
/// The transform's across scale (float 0: the across axis's first).
pub const PANE_XX: Field<f32> = Field::new(0x28);
/// The transform's up scale (float 4: the up axis's second).
pub const PANE_YY: Field<f32> = Field::new(0x38);
/// The pane's own width.
pub const PANE_W: Field<f32> = Field::new(0x58);
/// The pane's own height.
pub const PANE_H: Field<f32> = Field::new(0x5c);
/// The pane's flags: its type at bits 22-25, its origin at bits 11-17 (across `% 3`, up `/ 3 % 3`: f_8154a820).
pub const PANE_FLAGS: Field<u32> = Field::new(0xa8);
/// The flags' type's shift.
pub const PANE_TYPE_SHIFT: u32 = 22;
/// The flags' origin's shift.
pub const PANE_ORIGIN_SHIFT: u32 = 11;
/// The canvas's half width (every layout's canvas is 3840 x 2160).
pub const CANVAS_HALF: f32 = 1920.0;
/// The canvas's half height.
pub const CANVAS_HALF_Y: f32 = 1080.0;

/// The pause menu's background: a picture's record on the stack of f_815505b0, at `sp + 0x54`.
pub const REC_AT: u64 = 0x54;
/// Where the pack returns its constants (`x8`): `sp + 8`, three words.
pub const REC_OUT: u64 = 8;
/// The record's 3x4 matrix, by rows (16 bytes a row, the translation the last of each).
pub const REC_MTX: u64 = 0x40;
/// The record's size across.
pub const REC_SIZE: Field<f32> = Field::new(0xb0);
/// The record's size up and down.
pub const REC_HEIGHT: Field<f32> = Field::new(0xb4);
/// The record's texture count (its low 3 bits).
pub const REC_TEXTURES: Field<u32> = Field::new(0x630);
/// Each texture's corner coordinates (top left, top right, bottom left, bottom right; u, v each: 8 floats), by
/// f_8154f510's table at 0x83e80630.
pub const REC_UV: [u64; 6] = [0xc0, 0x110, 0x150, 0x1a0, 0x1e0, 0x230];
/// What the drawer keeps of a pack (three words).
pub const DRAWER_PACKED: u64 = 0x48;
/// What it draws with: its words at +0x18 and +0x20 are the pack's other arguments.
pub const INFO_PACK_A: Field<u64> = Field::new(0x18);
/// ... the second.
pub const INFO_PACK_B: Field<u64> = Field::new(0x20);
/// f_8154f1c0(record, a, b): packs a picture's record into the frame's constants, returning them through x8.
pub const BG_PACK: GameFn = GameFn(0x8154_f1c0);
/// f_81550720(drawer, with): draws a drawer with the constants it keeps.
pub const BG_DRAW: GameFn = GameFn(0x8155_0720);

/// The HUD screens' update (0x802f1380, which the builder wraps in `hos_gameplay_hud_screen`): the screen (x0).
pub const HUD_SCREEN_REG: usize = 0;
/// The screen's canvas projections: two 4x4 float matrices from `screen + 0x1b8 + 8`, the second flipping up.
pub const HUD_PROJECTION: u64 = game_core::layout::menus::SCREEN_PROJECTION;
/// The four floats of the projections whose zero collapses a draw: across and up of each (by the float's index).
pub const HUD_PROJECTION_SCALES: [u64; 4] = [0, 5, 16, 21];
/// The gameplay HUD's screens, by vtable: UIPlayerStatusScreen (hearts, magic, items), PlayerStatus3D_00 (the dive
/// gauge), UIDoCommandScreen (the action prompts), UIActionGuideScreen, UICtrlGuideScreen, UIHorseGaugeScreen.
pub const GAMEPLAY_HUD_VTABLES: [u64; 6] =
    [PLAYER_STATUS_VTABLE, 0x84c0_afe0, 0x84c0_5a50, 0x84c0_2d48, 0x84c0_5318, 0x84c0_7400];

/// UIPlayerStatusScreen, which owns the item and shortcut prompts.
pub const PLAYER_STATUS_VTABLE: u64 = 0x84c0_b710;

/// The screens a mod's `hideGameHud` hides besides the minimap, by vtable (each the screen update's slot-88 table
/// below its type name's table): the text box (MessageDialogScreen) and its speaker's name (UIDemoNicknameScreen), the
/// message screens (UIMessageInGameScreen, UIMessageDemoScreen, UIBalloonMessageScreen, UITalkScreen) and
/// UIOcarinaScreen. The 2D layer that call hides does not draw them. The conversation log (UIMessageLogScreen01, opened
/// by the player as the pause menu) and UISystemWindowScreen are left alone.
pub const MOD_HIDDEN_VTABLES: [u64; 7] =
    [0x84c0_91f8, 0x84c0_56b8, 0x84c0_9678, 0x84c0_8e60, 0x84c0_42e8, 0x84c0_ffb0, 0x84c0_a4f8];
/// UIAttentionLockOnScreen, the lock-on cursor's 2D screen, by vtable as [`MOD_HIDDEN_VTABLES`]: undrawn while a mod
/// hides the lock-on cursor (`setHudVisibility("lockOn", false)`, `game_core::hud::lock_on`), the cursor's arrows by the
/// core's site `hud.lockOnHidden`.
pub const LOCK_ON_VTABLE: u64 = 0x84c0_3f50;

/// The HUD's other screens a mod's `hideGameHud` hides while a conversation has the 2D layer let go for its log (as
/// the layer hides them otherwise, those drawn on it), by vtable as [`MOD_HIDDEN_VTABLES`]: UIAttentionLockOnScreen,
/// UINumDisplayScreen, UINumDisplayMiniGameScreen, UIPlayerStatusMiniGameScreen, UITimerScreen, UIPickUpScreen,
/// UIActionGuideTipsScreen, UIActionGuideTutorialScreen, UIEventSkipScreen, UIPointerScreen, UIEnemyInfoScreen. Menus,
/// fades and the system's screens are left alone.
pub const CONVERSATION_HIDDEN_VTABLES: [u64; 11] = [
    LOCK_ON_VTABLE,
    0x84c0_a140,
    0x84c0_9da8,
    0x84c0_b378,
    0x84c1_0348,
    0x84c0_ac28,
    0x84c0_30e0,
    0x84c0_3478,
    0x84c0_68f8,
    0x84c0_bea0,
    0x84c0_5e30,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_builds_layout_agrees() {
        assert_eq!(HUD_PROJECTION, 0x1c0);
        assert_eq!(REC_UV.len(), 6, "at most 6 textures a record");
        assert_eq!(game_core::layout::camera::PROJECTION_ANGLE.offset() + 0x10, PROJECTION_RATIO.offset());
    }
}
