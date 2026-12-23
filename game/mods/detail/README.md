# View distance and vegetation

The View Distance & Vegetation page groups model detail, foliage, ground decorations, decorative grass, simulated
grass and sun shadow coverage. Each mod owns its settings. The game resolves the overall tier and keeps manual
choices across changes of graphics quality. The two reset buttons apply to this page alone.

## Rendering

The native mod uses hooks.unsafe for eleven distance sites on worker threads. The model coefficient and the tree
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
