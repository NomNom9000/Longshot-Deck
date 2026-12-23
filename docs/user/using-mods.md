# Mods

Mods change how the game looks, plays and sounds: HD textures, new music, trackers, timers, new rules and more. This
page shows how to install them, which kinds Longshot plays, how to stay safe, and where to start if you want to make
your own.

> **Back up your saves first.** A mod can change what gets saved, and removing it later doesn't undo that. See
> [where Longshot keeps them](updates-and-saves.md#where-longshot-keeps-them).

## Mod packs

A [mod pack](mod-packs.md) brings a set of mods, their versions, load order and settings together. Each
pack has its own saves. Choose **Mod packs** in the launcher to try one, or **Home → Mod pack → None**
to return to your usual mods and saves.

## Install a mod

For ordinary mods, open **Mods** from the tabs at the top. The screenshot predates the **Mod packs**
tab. To add a mod to just one pack, choose **Mod packs → Installed → your pack → Mods**.

<a href="images/guide/launcher-mods.png">

![The launcher's Add mods page, opened from Mods: Add a file, Add a folder and Manage repositories at the top, and a Search mods bar.](images/guide/launcher-mods.png)

</a>

### Add a mod you downloaded

1. Click **Add mods**.
2. Choose **Add a file** for a `.lsmod` or a `.zip`, or **Add a folder** for a mod's folder. You can also drop the file
   or folder onto the page.
3. The mod shows up under **Your mods**, switched on. Mod changes apply the next time the game starts.

The launcher checks what you picked and tells you if it isn't a mod (a game file, for example).

**Open mods folder** opens the `mods` folder of your current profile. Putting a mod there works too, but a mod you
copy in yourself starts **off**: switch it on in the list.

> **Don't install mods into the game's own files.** Longshot doesn't read a `mods` folder in the game folder, and
> mixing files into the game can break it. Always use **Add mods**, or the `mods` folder the launcher opens.

### Get mods from Longshot Mods

**Longshot Mods** is the mods repository built into the launcher (browse it at
[longshot-mods.magicbean.dev](https://longshot-mods.magicbean.dev)). Every release in it was checked before it was
added, and some kinds, such as a mod that replaces game files, were also looked at by a person. That doesn't mean a mod
works or is harmless: what the launcher asks you still applies ([Mods and safety](#mods-and-safety)).

On a listing, **Open in the launcher** uses the mod id to find it in the launcher. Your browser may
ask to open Longshot. You still choose whether to install. If nothing opens, use **Copy id** and
search under **Mods → Add mods**, or [add the downloaded file](#add-a-mod-you-downloaded) when available.

It needs an up-to-date launcher and game build. The launcher's nightlies from 2026-12-10, and its next release, ask
for your sources as below. Mods published since then show only in a game built by a builder that reads Longshot Mods
from its new address ([#3697](https://git.magicbean.dev/MagicBeanDev/Longshot/pulls/3697), in the nightlies once it
is merged); an older one shows a frozen list: update and build again.

1. Click **Add mods**. The first time, the launcher asks which sources to use: Longshot Mods is always on, and
   **GameBanana** is your choice (change it later in **Manage repositories**).
2. Find a mod under **Discover mods** (or **Search mods**) and click **Install**. Most mods need nothing else on your
   PC: the builder downloads the release's package (`.lsmod`), or, for a release made from a git commit on GitHub,
   GitLab, Codeberg or git.magicbean.dev, the host's archive of that commit, and checks it before installing. Only a
   git release with no package needs [Git](https://git-scm.com) on your PC, and only when the builder can't use the
   archive: the mod's host is another, its archive can't be downloaded, or the archive's files aren't the release's
   (files kept with Git LFS, say). The install then says Git is missing.

Mods from a repository stay up to date: when a new version is out, the mod offers **Update to** that version.

Mods from **GameBanana** come as the files their authors uploaded there: a `.zip`, `.rar` or `.7z` (or an `.lsmod`).
Longshot downloads the file, finds the mods in it and adds them as your own mods, remembering which GameBanana mod and
file each came from, so it can tell you when a newer file is up. When a mod offers several files, choose the one you
want. A mod pack can include GameBanana mods: installing the pack downloads them the same way (with GameBanana turned
on) and checks each is exactly the files the pack's author had.

### Add another repository

Some authors share their mods in a **repository** of their own instead. Add one only if you trust who runs it:

1. Click **Add mods**, then **Manage repositories**.
2. Paste the repository's address. A signed repository (a list of mods) shows what it holds and its signing key: check
   the key with the repository's owner, then add it. A single mod's git address has no key: you trust its author and
   that address. Adding a git address (one ending in `.git`, or a repository's page) needs
   [Git](https://git-scm.com) on your PC, to read its tags; a repository's `https://.../longshot-repo.json` doesn't.
3. Its mods appear under **Discover mods** beside Longshot Mods'.

### Switch, order and remove

Select a mod to see its details on the side, with **Enable** / **Disable**, **Settings** (when it has some), **Details**
and **Uninstall**. Drag a mod by its handle to change the load order: when two mods change the same file, the one lower
in the list wins. Mods marked **Loads last** stay at the bottom.

Each profile has its own mods. You can also switch mods and their permissions in the game, in Longshot's menu
(<kbd>F1</kbd>) on the **Mods** tab.

### When a mod doesn't load

If a [Longshot mod](#longshot-mods) you have on didn't load, didn't start, or couldn't add its content (its new items,
characters or places) when the game started, the game says so once, in a short message at the top of the screen as
you start playing: **1 mod did not load. See why in the Mods tab.** Open Longshot's menu (<kbd>F1</kbd>): on the **Mods** tab, that mod's line says **Not loaded**, **Failed** or
**Cannot run**; open it to read why. This can happen to a mod that worked before, after an update of Longshot: tell the
mod's author what it says there.

Of the [mods made for emulators](#mods-made-for-emulators), the message covers only one that was left out of the game
because its code needs the same place as another mod's. It doesn't cover a mod whose `mod.toml` can't be read,
a mod that waits for your approval, or one that stops later while you play. If a mod seems to do nothing and there was
no message, look at the **Mods** tab.

## Kinds of mods

### Longshot mods

Mods made for Longshot with its own [mod API](https://git.magicbean.dev/MagicBeanDev/Longshot/src/branch/main/docs/modding/README.md),
written in TypeScript. They come as a `.lsmod` file, a `.zip` or a folder with a `mod.toml`. They can add HUDs,
trackers, timers, new rules, items, characters, a photo mode and more, and can bring game files, textures and settings
of their own.

### Mods made for emulators

Longshot also plays the usual Switch mod layouts, as a `.zip` or a folder:

- **Game file mods (RomFS)**: a `romfs` folder that replaces or adds the game's files: textures, models, texts,
  sounds and other data.
- **Code patches (ExeFS)**: an `exefs` folder with `.ips` or `.pchtxt` patches, or a console patch set
  (`atmosphere/exefs_patches/...`). Longshot builds these into the game, so the first start after adding one takes a
  little longer.
- **Cheats**: a `cheats` folder in Atmosphere's text format. Turn each cheat on or off on the mod's page in the game's
  **Mods** tab.

### Other add-ons

- **Texture packs**: PNG images that replace the game's textures at any resolution.
- **ReShade presets**: picked in Longshot's menu.

### What doesn't work yet

Code modules that patch the game when they start (exlaunch and similar), and cheats that change the game's code. The
mod's page in the **Mods** tab tells you when part of a mod is left out, and why.

Some mods with a compiled code module (a `subsdk` file in their `exefs` folder) need the same place in the game's memory,
so only one of them can be on at a time. Longshot keeps the one lower in your list, leaves the other out, and tells you
which when it builds the game. To use the other one, turn the first off or move the other below it, then build again.
If the two files have the same name, only the other mod's code is left out: the rest of it stays on and may only half
work.
Sometimes the build can't tell whether two of them work together. Then it keeps both and says so: if the game stops or
misbehaves, turn one of them off and build again.

## Mods and safety

Mods are made by other players, not by the Longshot team. Here is how much each kind can do.

| Kind | Safe? | Why |
|---|---|---|
| Longshot mod using only the mod API | **Yes** | It can only do what the API offers, and only with your permission |
| Game file mods (RomFS), texture packs | **Yes** | They only replace the game's files: no code |
| Code patches (ExeFS), code modules | **Can be unsafe** | They change the game's own code |
| Longshot mod with custom hooks or the unsafe tier | **Can be unsafe** | Full access to the running game |

### Longshot mods are sandboxed

A Longshot mod reaches the game only through the mod API. It can't touch your files, the game's memory or the network
on its own: each thing it may do is a **permission**, described in plain words ("Can see what happens in your game",
"Can give you items", "Can keep its own data on this PC"...), each with a risk. A mod that only does low-risk things
(sees what happens in your game, draws over it, plays its own sounds, keeps its own data) and has no way to send
anything off your PC is turned on without a question, and what it sees is never handed to another mod that can, nor
passed on through a third one; for anything more, Longshot asks you first, listing all of it, and an update that adds
more asks you again about everything. You can see what a mod holds on its **Permissions** page in the game's **Mods**
tab, and switch off the optional ones: one you switch off is never given back without asking you. Before a mod
reaches the internet or
your home network, Longshot asks you in a window of its own, naming what it wants to reach.

That holds for mods that stick to the API's named features. Some mods ask for more, and the launcher tags them
**Unsafe**:

- **Custom hooks**: a mod with its own hook sites (a `sites.toml`) hooks the game's code at places Longshot never named.
- **The unsafe tier**: reading or changing the game's memory directly. Changing it can run any code on your PC, as you.
- **Code patches** (`exefs`) of its own.

These have full access to the running game. Allow them only for mods whose source you trust.

### What the launcher asks you

- When a mod needs permissions, the launcher's play screen says **Mods need your approval**. Click **Review
  permissions** to see what each mod asks for and accept it.
- A mod whose code waits for your approval is tagged **Review…**. Mods that can do more than the API allows are tagged
  **Unsafe**, with a note on what they can do.
- You are asked again whenever a mod or what it asks for changes.

### Be careful

- Install mods only from people and repositories you trust.
- **Never run an `.exe` or add DLLs that a mod asks for.** Longshot mods never need either: everything installs through
  **Add mods**. A "mod" that asks you to run a program or copy DLLs into the game can do anything to your PC.
- Read what a mod asks for before you accept it. A texture mod has no reason to want the network.

## Make your own mods

Longshot mods are written in TypeScript, and all you need to start is the launcher and a game it built. Follow
[the modding docs](https://git.magicbean.dev/MagicBeanDev/Longshot/src/branch/main/docs/modding/README.md): they start
with a tutorial for your first mod and come with dozens of example mods.
