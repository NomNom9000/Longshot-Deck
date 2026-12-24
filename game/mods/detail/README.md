# View distance and vegetation

The View Distance & Vegetation page groups model detail, foliage, ground decorations, decorative grass, simulated
grass and sun shadow coverage. Each mod owns its settings. The game resolves the overall tier and keeps manual
choices across changes of graphics quality. The two reset buttons apply to this page alone.

## Rendering

The native mod uses hooks.unsafe for eleven distance sites on worker threads, and 31 for steady model detail (below). The model coefficient and the tree
and undergrowth registers follow siantm's [#3082](https://git.magicbean.dev/MagicBeanDev/Longshot/pulls/3082).
The separate ground fade and squared distance on the foliage stack follow Jiro113's
[#1784](https://git.magicbean.dev/MagicBeanDev/Longshot/pulls/1784). Each view supplies the unscaled values.
Shadow distance moves the sun cascade far plane in system/shadows. The character-shadow changes in
[#227](https://git.magicbean.dev/MagicBeanDev/Longshot/pulls/227) are outside this control.

The model coefficient controls detail transitions. It cannot guarantee that a distant object stays loaded.
Object detail distance scales the coefficient at the eight places a model reads it, not where the scene stores it,
so a change reaches every model at once. A model with a progressive transition, the trees, keeps the game's own
coefficient: scaled, a far pine drew as a bare trunk
([#3929](https://git.magicbean.dev/MagicBeanDev/Longshot/issues/3929)), as the older port of these hooks found in
[#227](https://git.magicbean.dev/MagicBeanDev/Longshot/pulls/227).
The field uses map models, so terrain shares the model control. The low-tree shadow shares the foliage clamp.
Ground detail keeps the existing fade shape. An independent pixel cutoff, decorative density, fade interval and
object disappearance distance still need isolated in-game evidence.

## Steady model detail

The game picks a model's level from its size on screen: radius times the view snapshot's cotangent of its half-angle,
over the model's depth along the view. Off-axis that depth is shorter than the distance, so a model that did not move
changes level as the camera pitches or turns; and a wider lens (Field of view, a picture narrower than 16:9) lowers
every model's level. **Steady model detail** (`steady_detail`, off by default) gives the level the distance from the
camera and the game's own lens instead (`src/steady.rs`). The steady size and depth are worked out at the shared level
routine's entry (`lod.modelSize`, its 190 callers) and after its five inlined copies (`lod.modelSizeInline1-5`: three in
`f_8009bb80`, the camera view's model pass, one each in `f_812342c0` and `f_83647b20`), and reach only the level picks:
a site after each pick's load of the size or the depth (`lod.pick*`, four a place) puts the steady value in the register
loaded. Nothing stored changes, so the culls that read the item after the size (the near plane's, the occlusion test,
the sub-views' size test) and the draw keep the game's values: the occlusion test's grid holds depths along the view,
and a distance read there as one would hide models the game draws. Each copy's site is found by its size's three instructions with the
number of copies of that shape its function holds, so a game whose function holds one more or one fewer stops the
build instead of leaving a copy that picks its levels by the view. A model whose middle is on or behind the view's
plane, which the game gives its full detail, gets the same size by its distance as in front (its picks keep the game's
depth): a large model around the camera no longer jumps between full detail and a coarse
level as the view turns its middle across that plane. Only the snapshots built from camera zero's projection are
changed: `lod.snapshotBuilt` is given the projection each snapshot is built from, and the core keeps camera zero's at
`camera.lens` (`game_core::camera::lens::own_lens`), so no angle or matrix is compared. Shadows, reflections and
portraits keep the game's levels. Each change is checked first: the depth worked out again from the place read must be
the game's own, or the model is left alone. While it is on, the log says every 30 s how many models it made steady, how
many level picks took their values, how many of other views it left, and each reason a camera zero's model or pick was
left as the game has it
(`system/detail: steady model detail: ...`); off, its handlers are not on the sites at all and the core keeps nothing.

What it changes against the game's own levels: at the game's own lens, a model off the view's axis is measured by its
distance, which is longer than its depth, so it takes a lower level near the picture's edges (in a 16:9 picture's
corner about a quarter smaller); with a wider lens every model takes a higher level than it does now, the one the game's
own lens gives. That is why it is off by default. The trees with a progressive transition (#3929) are not exempt: their
size is the game's own lens's at their distance, never more than the game gives a tree in front of the camera, where
the coefficient scaling #3929 exempts them from multiplied it. Of the eight places a model reads the LOD coefficient,
six are in the routine and the three functions with an inlined copy (three in `f_8009bb80`, one after each copy); the
two in `f_831f48b0` and `f_831f4d80` (`lod.modelCoefRead5`, `6`) work their size out another way, which this does not
change.

## Effect resolution and depth of field

Three additional sites from siantm's #3082 lower bloom resolution, toggle depth of field and cap volumetric fog
resolution. All three leave their default (`Original` / `On`) untouched. Lower bloom resolution keeps the glow and
blur passes. Turning **Depth of field** off clears the enable register read at `dof.enable` (`f_8027f550`, the single
draw entry for both classic gameplay DoF and cutscene lens DoF) without modifying guest memory, and keeps the site
dormant while On. The fog cap only lowers the three per-view scales above the limit. When **Disable volumetric fog**
(`system/fog:fog_volumetric_off`) is On, `volumeFog.resScale` is capped at `50%` (`0.5`) automatically without altering
the saved **Fog resolution limit**; turning it back Off restores the saved limit on the next frame. None of the three
changes with a distance preset.

The source PR did not demonstrate separate gameplay changes for ambient occlusion, lens depth of field quality or
planar reflections. Particle limits need combat visibility checks. Updating reflection probes less often can
leave stale reflections. Those controls are outside this page.

## Testing

Run the sysmod-detail, sysmod-grass, sysmod-shadows, api and longshot-game tests through the build queue.
Compare Original and Ultra along the same Hyrule Field path, then check dense trees in Kokiri Forest and the
short grass in Zora's Domain. Check that switching the grass renderer through Off retains all three sliders.
