//! The named locations: a function or a datum of the game's by its name, its guest address in this build; or a field's
//! offset in one of the game's structs ([`Location::field`]).
//!
//! The core's `game/sites/sites.toml` (its `[[location]]` tables beside its sites, each with an entry a supported game
//! build) gives the address (a field's offset) of each name below; the lift checks every one a build names (a function
//! the lift found, a datum in main's data, a name of this list: builder/crates/sites, `named`) and writes them into
//! `gen/locations.c`, the host's `hos_locations_resolved`. A build that does not name one has 0 for it, and what needs
//! it is off there: [`Location::func`] and [`Location::field`] are `None`, and a datum's reads are refused (nothing
//! below the guest's first megabyte is read). No address of the game's is written in the game side's code for these.
//! (This is the C's `host/game/locations.c` and `locations.def`; docs/dev/reference/hooks.md#named-locations.)
//!
//! The builder reads the list below by its lines (`<ident> = "<name>",`, the ident the name with each dot an
//! underscore): keep one a line.
//!
//! The table is read once, at the first ask; after that each ask is a load.

use guest::GameFn;

macro_rules! locations {
    ($( $(#[$m:meta])* $id:ident = $name:literal, )*) => {
        /// A named location of the game's (host/game/locations.def's lines, in their order).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[allow(non_camel_case_types)]
        pub enum Location {
            $( $(#[$m])* $id, )*
        }

        impl Location {
            /// Every location, in `locations.def`'s order.
            pub const ALL: &'static [Location] = &[$(Location::$id),*];

            /// Its name as `game/sites/sites.toml`'s `[[location]]` tables write it (`"items.pouchAdd"`).
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Location::$id => $name,)*
                }
            }
        }
    };
}

locations! {
    // ---- the items (crate::items) ----
    /// The pouch's add (`PouchContent::add`), at whose entry the pouch watch records what is added.
    items_pouchAdd = "items.pouchAdd",
    /// The event function that adds or removes an item (what the Debug tab's give called).
    items_addOrRemove = "items.addOrRemove",
    /// The pouch's count of an item (the manager, a frame, 0, 0).
    items_pouchCount = "items.pouchCount",
    /// The most of an item Link can hold now, which the pouch's add cuts its count to (the manager, a frame, 0, 0, as
    /// the count's): his largest bag's for ammunition, 0 with none.
    items_pouchMax = "items.pouchMax",
    /// The pouch itself.
    items_pouch = "items.pouch",
    /// The pouch's state.
    items_pouchState = "items.pouchState",
    /// The actor database (item names to actors).
    items_actorDb = "items.actorDb",
    /// An actor's info in the database.
    items_actorInfo = "items.actorInfo",
    /// The pouch's manager.
    items_pouchManager = "items.pouchManager",
    /// The script that names why an item was given.
    items_reasonScript = "items.reasonScript",
    /// The event function that asks the pickup window to show an item (the window the game shows over Link when he
    /// picks one up: the item's picture and how many he has).
    items_pickUpWindow = "items.pickUpWindow",
    /// The manager's look-up of one of its screens by its key (the manager, the key).
    items_uiScreen = "items.uiScreen",
    /// Screen manager lookup by the screen name hash.
    minimap_find = "minimap.find",
    /// The map screen vtable shared by the minimap and the pause map.
    minimap_class = "minimap.class",
    /// Gets the native array of usable-item or equipment candidate groups.
    items_shortcutGroups = "items.shortcutGroups",
    /// Resolves a candidate group in the native list for the current player.
    items_shortcutEntry = "items.shortcutEntry",
    /// Gets a candidate's resolved actor name.
    items_shortcutName = "items.shortcutName",
    /// The game's list predicate on a resolved candidate.
    items_shortcutAllowed = "items.shortcutAllowed",
    /// Resolves an actor name to a native usable-item ID.
    items_shortcutId = "items.shortcutId",
    /// Reads the current native item selection.
    items_shortcutCurrent = "items.shortcutCurrent",
    /// The native usable-item assignment routine.
    items_shortcutSelect = "items.shortcutSelect",
    /// The wheel's caller of the shared list builder.
    items_shortcutWheelQuery = "items.shortcutWheelQuery",
    /// The HUD's initial Quick Select rebuild.
    items_shortcutWheelOpen = "items.shortcutWheelOpen",
    /// Quick Select's rebuild when its active screen updates.
    items_shortcutWheelRefresh = "items.shortcutWheelRefresh",
    /// The Quick Select sort toggle rebuilds the list in the new order.
    items_shortcutWheelSort = "items.shortcutWheelSort",
    /// Reads the authoritative equipment name in the pouch's player context.
    items_readEquipment = "items.readEquipment",
    /// Reads the live wear state of an assigned accessory.
    items_accessoryWorn = "items.accessoryWorn",
    /// Assigns an equipment actor by name.
    items_equipByName = "items.equipByName",
    /// Clears the slot of the named equipped actor.
    items_clearEquipment = "items.clearEquipment",
    /// Detaches the live actor in a player equipment slot.
    items_clearLiveEquipment = "items.clearLiveEquipment",
    /// Notifies listeners of a native equipment change.
    items_equipmentChanged = "items.equipmentChanged",
    /// Sets whether Link wears the assigned accessory, without clearing the slot.
    items_setAccessoryWorn = "items.setAccessoryWorn",
    /// Reads a magic value in the pouch's player context.
    magic_readValue = "magic.readValue",
    /// Writes a magic value in the pouch's player context.
    magic_writeValue = "magic.writeValue",
    /// Gets the live magic component from Link's actor.
    magic_component = "magic.component",
    /// The component's native type identifier.
    magic_componentVtable = "magic.componentVtable",
    /// Begins the native meter refill animation.
    magic_refill = "magic.refill",

    // ---- the actors (crate::actors) and Link (crate::player) ----
    /// The GameActor method the game calls once per actor each frame (the actors.update site's function).
    actors_update = "actors.update",
    /// The request that plays an animation state on an actor (a record: actor, name, slot, speed, cross-fade).
    anim_request = "anim.request",
    /// A slot's animation removed with a cross-fade.
    anim_remove = "anim.remove",
    /// An animation variable set by name: a whole number.
    anim_setInt = "anim.setInt",
    /// The same, a float.
    anim_setFloat = "anim.setFloat",
    /// The same, a boolean.
    anim_setBool = "anim.setBool",
    /// A simple state graph's class.
    anim_graph = "anim.graph",
    /// A composite state graph's class.
    anim_graphParts = "anim.graphParts",
    /// GameActor's vtable: an actor is a GameActor when its first word is this.
    actors_vtable = "actors.vtable",
    /// A model unit's material visibility setter (its virtual +0x1c8): the unit, the material's index, shown.
    actors_materialSetVisible = "actors.materialSetVisible",
    /// The character controller's position change.
    actors_cctChangePosition = "actors.cctChangePosition",
    /// The actor's own position set (SeqOneShotSetPlayerPos's), direct with flag 0.
    actors_setPositionDirect = "actors.setPositionDirect",
    /// An actor handle's slot released: (slot, 1), the slot cleared when the handle is freed; 1 when it was.
    actors_handleRelease = "actors.handleRelease",
    /// The owned horse manager's (OwnedHorseMgr's) vtable: owned.horseWait acts on that manager only.
    actors_ownedHorseVtable = "actors.ownedHorseVtable",
    /// The character controller's rotation change.
    actors_cctChangeRotation = "actors.cctChangeRotation",
    /// The character controller's velocity set.
    actors_cctSetVelocity = "actors.cctSetVelocity",
    /// A physics body's velocity set.
    actors_bodySetVelocity = "actors.bodySetVelocity",
    /// A physics body's transform set.
    actors_bodySetTransform = "actors.bodySetTransform",
    /// An actor's damage registration.
    actors_registerDamage = "actors.registerDamage",
    /// An actor's sound event played by its key (its sound object, a cell holding the key's text, the mode; x8 a 16-byte
    /// handle back): crate::sounds.
    actors_soundPlay = "actors.soundPlay",
    /// The shootable state.
    actors_shootableState = "actors.shootableState",
    /// The behaviour-tree node's verb name.
    actors_bsaVerbName = "actors.bsaVerbName",

    // ---- attaching (crate::attach) ----
    /// The model bind's vtable.
    attach_modelBindVtable = "attach.modelBindVtable",
    /// The model bind's set.
    attach_modelBindSet = "attach.modelBindSet",
    /// The model bind's clear.
    attach_modelBindClear = "attach.modelBindClear",
    /// The link's set.
    attach_linkSet = "attach.linkSet",
    /// The link's class.
    attach_linkClass = "attach.linkClass",

    // ---- the answered queries (crate::queries) ----
    /// The behaviour-tree query "is dead".
    queries_dead = "queries.dead",
    /// The behaviour-tree query "is thrown".
    queries_thrown = "queries.thrown",
    /// The behaviour-tree query "is put away".
    queries_put = "queries.put",

    // ---- pausing and the layers (crate::pause) ----
    /// The game's pause request.
    pause_request = "pause.request",
    /// The game's pause release.
    pause_release = "pause.release",
    /// The pause manager.
    pause_manager = "pause.manager",
    /// A UI layer's visibility set.
    pause_layerSetVisible = "pause.layerSetVisible",
    /// The UI layers' names.
    pause_layerNames = "pause.layerNames",
    /// The UI layers' list.
    pause_layerList = "pause.layerList",

    // ---- the game's state (crate::state) and flags (crate::flags) ----
    /// The event manager.
    state_eventMgr = "state.eventMgr",
    /// The world.
    state_world = "state.world",
    /// The world clock's time.
    state_worldClockTime = "state.worldClockTime",
    /// GameDataMgr's holder, as ReserveBancChange's readers load it.
    flags_manager = "flags.manager",
    /// The game's own Bool setter (GameDataMgr, value, hash).
    flags_setBool = "flags.setBool",
    /// The game's own Enum setter (GameDataMgr, the hash of the value's name, hash): the Bool one's queue, in the Enum
    /// container.
    flags_setEnum = "flags.setEnum",
    /// The game's own Int adder (GameDataMgr, delta, hash): what the game calls with 1 for each bottle given.
    flags_addInt = "flags.addInt",

    // ---- the rewards and the rules (crate::rewards, crate::rules) ----
    /// Where a placement's drop is read.
    rewards_dropRead = "rewards.dropRead",
    /// An item-get message's builder (out, &name): its label made from the name and looked up.
    rewards_messageLabel = "rewards.messageLabel",
    /// An item-get caption's builder (out, &name, second): as the message's.
    rewards_captionLabel = "rewards.captionLabel",
    /// The life component's apply.
    rules_lifeApply = "rules.lifeApply",
    /// The life component's vtable.
    rules_lifeVtable = "rules.lifeVtable",
    /// The life component's init.
    rules_lifeInit = "rules.lifeInit",
    /// Adds or takes off a name in a life component's no-reaction invincibility list (crate::invincible).
    player_lifeInvincible = "player.lifeInvincible",
    /// The variable holding the attention system, whose link names what Link is locked on to (crate::player::target).
    player_attention = "player.attention",
    /// Empties an attention component's list of candidates under its mutex (crate::player::lock_on_link_update).
    player_attentionClear = "player.attentionClear",
    /// The attention component's vtable: tells Link's attention component (crate::player::lock_on_link_update).
    player_attentionClass = "player.attentionClass",
    /// The attention system's update, where the site player.lockOnPick is: tells a build that has it
    /// (crate::player::prefer_target).
    player_attentionUpdate = "player.attentionUpdate",
    /// The variable holding the object Navi is found from (crate::player::attention).
    player_naviOwner = "player.naviOwner",
    /// Slot 0 of Navi's part's vtable: tells her part (crate::player::attention).
    player_naviClass = "player.naviClass",
    /// Where a shop's price is read.
    rules_priceRead = "rules.priceRead",
    /// A heal pickup.
    rules_healPickup = "rules.healPickup",
    /// Fall damage.
    rules_fallDamage = "rules.fallDamage",
    /// OneShotPushToEmptyBottle.
    rules_bottlePush = "rules.bottlePush",
    /// A bottle's content.
    rules_bottleContent = "rules.bottleContent",

    // ---- spawning (crate::spawn) ----
    /// The actor manager.
    spawn_actorMgr = "spawn.actorMgr",
    /// The actor system.
    spawn_actorSys = "spawn.actorSys",
    /// The vtable a spawn matches its actor by.
    spawn_matchVtable = "spawn.matchVtable",
    /// An empty text.
    spawn_emptyText = "spawn.emptyText",
    /// The actor create.
    spawn_create = "spawn.create",
    /// A request taken.
    spawn_take = "spawn.take",
    /// A request dropped.
    spawn_drop = "spawn.drop",
    /// The queue's find.
    spawn_queueFind = "spawn.queueFind",
    /// A request freed.
    spawn_requestFree = "spawn.requestFree",
    /// A delete requested.
    spawn_requestDelete = "spawn.requestDelete",
    /// An actor deleted.
    spawn_actorDelete = "spawn.actorDelete",
    /// An actor's matrix set.
    spawn_setMatrix = "spawn.setMatrix",
    /// An actor faded out and deleted.
    spawn_fadeDelete = "spawn.fadeDelete",
    /// A placement's respawn flag set.
    spawn_respawnSet = "spawn.respawnSet",

    // ---- the mods' navmesh queries (crate::nav) ----
    /// The closest point on the navmesh to a position.
    nav_closest = "nav.closest",
    /// The variable holding the navmesh manager.
    nav_manager = "nav.manager",

    // ---- the mods' rays (crate::rays) ----
    /// The ray query's execute.
    rays_execute = "rays.execute",
    /// The ray query's filter init.
    rays_filterInit = "rays.filterInit",
    /// The ray query's vtable.
    rays_queryVtable = "rays.queryVtable",
    /// The ray filter's vtable slot.
    rays_filterVtableSlot = "rays.filterVtableSlot",
    /// The every-hit ray query's constructor.
    rays_allInit = "rays.allInit",
    /// A hit list's vtable.
    rays_hitsVtable = "rays.hitsVtable",
    /// A hit list's clear.
    rays_hitsClear = "rays.hitsClear",
    /// The shape query's constructor.
    shapes_queryInit = "shapes.queryInit",
    /// The shape query's run.
    shapes_execute = "shapes.execute",
    /// A sphere built in a shape query.
    shapes_sphereBuild = "shapes.sphereBuild",
    /// A capsule built in a shape query.
    shapes_capsuleBuild = "shapes.capsuleBuild",
    /// A box built in a shape query.
    shapes_boxBuild = "shapes.boxBuild",
    /// The sphere query class's slot.
    shapes_sphereClassSlot = "shapes.sphereClassSlot",
    /// The capsule query class's slot.
    shapes_capsuleClassSlot = "shapes.capsuleClassSlot",
    /// The box query class's slot.
    shapes_boxClassSlot = "shapes.boxClassSlot",
    /// The sphere query's destructor.
    shapes_sphereFree = "shapes.sphereFree",
    /// The capsule query's destructor.
    shapes_capsuleFree = "shapes.capsuleFree",
    /// The box query's destructor.
    shapes_boxFree = "shapes.boxFree",

    // ---- the player camera's mouse look (crate::camera::mouse) ----
    /// The guest word holding the object the player camera's inputs are in (what it eases to is made from): an input
    /// recording keeps them and a replay holds them to it.
    camera_viewInputs = "camera.viewInputs",

    // ---- the game's thread wrapper and its core cache (host/hos_thread.c reads them, by their names) ----
    /// The entry of the game's thread wrapper: its argument's +0xb0 is the thread's core mask, +0xb8 the thread.
    thread_wrapperEntry = "thread.wrapperEntry",
    /// The TLS slot of the game's core cache, where the trampoline writes the core + 1.
    thread_coreTlsKey = "thread.coreTlsKey",
    /// The slot of the object whose +0x48 is the core cache's TLS slot.
    thread_coreTlsOwner = "thread.coreTlsOwner",

    // ---- the engine's sites' callbacks (crate::engine, and the widescreen mod's access) ----
    /// The time slot.
    time_slot = "time.slot",
    /// The cloth's clock.
    cloth_clock = "cloth.clock",
    /// Widescreen: the shortcut background kept.
    wide_keepShortcutBg = "wide.keepShortcutBg",
    /// Widescreen: the common layout kept.
    wide_keepCommon = "wide.keepCommon",
    /// Widescreen: the event fade kept.
    wide_keepEventFade = "wide.keepEventFade",
    /// Widescreen: the loading fade kept.
    wide_keepLoadingFade = "wide.keepLoadingFade",
    /// Widescreen: the system overlay kept.
    wide_keepSystemOverlay = "wide.keepSystemOverlay",

    // ---- Custom gyro (host/gyro_aim.c resolves these by name) ----
    /// The actor manager's slot for finding the controlled Link.
    camera_gyroActorManager = "camera.gyroActorManager",
    /// The Link actor's class, checked before reading his aiming state.
    camera_gyroLinkClass = "camera.gyroLinkClass",
    /// The engine's frame step: how far this camera update advances.
    camera_gyroGlobalStep = "camera.gyroGlobalStep",

    // ---- the present and the output preview (host/nvn_native.c reads it, by its name) ----
    /// The slot of the game's framework object (its graphics at +0xd8), whose flag the preview's window swap sets.
    present_framework = "present.framework",

    // ---- the simulated turf (the grass system mod, game/mods/grass) ----
    /// The slot of the scene manager, whose native scene's turf holder has the area's turf resource.
    turf_sceneManager = "turf.sceneManager",
    /// The turf resource's class: a resource is the turf when its first word is this.
    turf_resourceVtable = "turf.resourceVtable",

    // ---- the fluid effects system mod (game/mods/fluid-effects) ----
    /// The slot of the root holding the game's effects.
    fluidEffects_root = "fluidEffects.root",
    /// The fluid manager's class, checked before changing its enabled flag.
    fluidEffects_managerVtable = "fluidEffects.managerVtable",

    // ---- the save slots mod's access (game/mods/save-slots: its README says what each is for) ----
    /// The save manager's slot (as Save_ChooseSlot reads it).
    saves_manager = "saves.manager",
    /// The slot holding the caption manager's holder.
    saves_captionRef = "saves.captionRef",
    /// The owner of the TLS slot the manual save's query notes a changed output in.
    saves_noticeOwner = "saves.noticeOwner",
    /// The save and load list screen's vtable.
    saves_listScreenVtable = "saves.listScreenVtable",
    /// The title's button wait node's vtable.
    title_waitNodeVtable = "title.waitNodeVtable",
    /// The list's button wait node's vtable.
    saves_waitNodeVtable = "saves.waitNodeVtable",
    /// The app menu overlay's vtable.
    saves_overlayVtable = "saves.overlayVtable",
    /// The current place's string.
    saves_placeNow = "saves.placeNow",
    /// The clock's seconds.
    saves_clockNow = "saves.clockNow",
    /// Seconds into calendar fields.
    saves_calendar = "saves.calendar",
    /// A caption record's date later than the clock's.
    saves_dateLater = "saves.dateLater",
    /// A caption record read again from its slot.
    saves_recordRefresh = "saves.recordRefresh",
    /// The caption manager's latest slot.
    saves_setLatest = "saves.setLatest",
    /// The caption manager's arrays sorted.
    saves_sortCaptions = "saves.sortCaptions",
    /// A layout's captures taken again.
    saves_rearmCaptures = "saves.rearmCaptures",
    /// The overlay's guides for its kind.
    saves_overlayGuides = "saves.overlayGuides",
    /// The overlay's first n guides shown.
    saves_overlayShow = "saves.overlayShow",
    /// One overlay guide's key and label.
    saves_overlayGuide = "saves.overlayGuide",
    /// A text pane's string set.
    saves_layoutSetText = "saves.layoutSetText",
    /// A layout message's text, by its file and key.
    saves_layoutMessage = "saves.layoutMessage",
    /// The pause overlay's message file.
    saves_pauseMessages = "saves.pauseMessages",
    /// The slot holding the UI's screen manager.
    saves_screenMgrRef = "saves.screenMgrRef",
    /// The slot holding the UI module.
    saves_uiModuleRef = "saves.uiModuleRef",
    /// A screen loaded by its name's hash.
    saves_screenLoad = "saves.screenLoad",
    /// The slot holding what unloads screens.
    saves_screenUnloader = "saves.screenUnloader",
    /// A screen unloaded by its name's hash.
    saves_screenUnload = "saves.screenUnload",
    /// Whether a screen is closed.
    saves_screenClosed = "saves.screenClosed",
    /// Whether a screen is open.
    saves_screenOpened = "saves.screenOpened",
    /// A layout part's text box class (the title entry's four boxes of a button's part).
    ui_textBoxVtable = "ui.textBoxVtable",
    // (a layout list's button and its part's text boxes: fields, each a `{ field = <offset> }` row)
    /// A list's button: its pane's name.
    ui_buttonName = "ui.buttonName",
    /// A list's button: its own layout part.
    ui_buttonPart = "ui.buttonPart",
    /// In a button's part: its first text box.
    ui_partTextBoxes = "ui.partTextBoxes",
    /// A text box's size (the part's boxes' step).
    ui_textBoxSize = "ui.textBoxSize",
    /// In a text box: its text (a pointer to UTF-8).
    ui_textBoxText = "ui.textBoxText",
    /// In a text box: its text's bytes.
    ui_textBoxBytes = "ui.textBoxBytes",
    /// The save confirm set up.
    saves_confirmSetup = "saves.confirmSetup",
    /// A screen button wait entered.
    saves_waitEnter = "saves.waitEnter",
    /// The app menu overlay's title from its kind.
    saves_overlayTitle = "saves.overlayTitle",
    /// The pause menu's overlay's vtable.
    saves_pauseOverlayVtable = "saves.pauseOverlayVtable",
    /// The pause menu's vtable.
    saves_pauseMenuVtable = "saves.pauseMenuVtable",
    /// The pause overlay's first n guides shown.
    saves_pauseGuides = "saves.pauseGuides",
    /// One pause overlay guide's key and label.
    saves_pauseGuide = "saves.pauseGuide",
    /// The pointer to what holds the save manager.
    saves_managerHolder = "saves.managerHolder",
    /// The save manager.
    saves_managerOf = "saves.managerOf",
    /// Resolve the safety manager used by System Save.
    saves_safetyManager = "saves.safetyManager",
    /// Whether the game currently disables saving.
    saves_restricted = "saves.restricted",
    /// An autosave asked of the save manager.
    saves_request = "saves.request",
    /// The native readiness check before the manual save writes.
    saves_pausedReady = "saves.pausedReady",
    // ---- the map screens (crate::map) ----
    /// Plays one of Navi's voice lines (her voice object, a cell holding the line's name, the mode; x8 a 16-byte
    /// handle back).
    navi_voicePlay = "navi.voicePlay",
    /// A layout part's root pane (the map markers' pictures).
    map_paneRoot = "map.paneRoot",
    /// A pane under a pane, by name.
    map_paneFind = "map.paneFind",
    /// A picture pane's textures' holder.
    map_paneTextures = "map.paneTextures",
    /// A texture bound to a picture pane's textures.
    map_paneBind = "map.paneBind",
    /// A pane's scale set.
    map_paneScale = "map.paneScale",
    /// A pane shown or hidden.
    map_paneVisible = "map.paneVisible",
    /// The pause map's floor change asked (the floor's picture loaded, then the icons, the tabs and the picture moved).
    map_floorRequest = "map.floorRequest",
    /// A floor tab of the pause map shown chosen or not.
    map_floorTab = "map.floorTab",
    // ---- the HUD's heart gauge (crate::heart_gauge) ----
    /// The directory's lookup.
    hud_find = "hud.find",
    /// The heart gauge's sync with Link's life and heart containers.
    hud_heartGaugeSync = "hud.heartGaugeSync",
    /// The enter's second call.
    hud_heartGaugeShow = "hud.heartGaugeShow",
}

/// How many named locations there are.
pub const COUNT: usize = Location::ALL.len();

impl Location {
    /// Its guest address in this build, 0 when this build names none.
    #[must_use]
    pub fn addr(self) -> u64 {
        #[cfg(any(test, feature = "fake"))]
        {
            fake::get(self)
        }
        #[cfg(not(any(test, feature = "fake")))]
        {
            resolved()[self as usize]
        }
    }

    /// The location as a function of the game's: `None` when this build names none, or has no function there.
    #[must_use]
    pub fn func(self) -> Option<GameFn> {
        let a = self.addr();
        let f = GameFn(a);
        (a != 0 && f.exists()).then_some(f)
    }

    /// The location as a field of one of the game's structs (its row's `{ field = <offset> }` entry): `None` when
    /// this build names none, and what reads it is off there. A function's or a datum's address, asked by mistake, is
    /// none either: an offset is at most [`game_sites::FIELD_MAX`], as the builder checks it.
    #[must_use]
    pub fn field<T>(self) -> Option<crate::mem::Field<T>> {
        offset(self.addr()).map(crate::mem::Field::new)
    }

    /// The location by its name, `None` for a name `locations.def` has not.
    #[must_use]
    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|l| l.name() == name)
    }
}

/// The offsets `rows` give in this build (each a `{ field = <offset> }` entry), in their order; `Err` the names of
/// those it gives none (or an address, no offset: [`Location::field`]), for the feature's one message.
pub fn fields<const N: usize>(rows: [Location; N]) -> Result<[u64; N], Vec<&'static str>> {
    let got = rows.map(|l| offset(l.addr()));
    if got.iter().all(Option::is_some) {
        return Ok(got.map(|o| o.unwrap_or_default()));
    }
    Err(rows.iter().zip(got).filter(|(_, o)| o.is_none()).map(|(l, _)| l.name()).collect())
}

/// A field row's entry as an offset: none for 0 (no entry) or above [`game_sites::FIELD_MAX`] (an address).
fn offset(o: u64) -> Option<u64> {
    (1..=game_sites::FIELD_MAX).contains(&o).then_some(o)
}

/// The host's table, read once: one address each, by [`Location`]'s order.
#[cfg(not(any(test, feature = "fake")))]
fn resolved() -> &'static [u64; COUNT] {
    static TABLE: std::sync::OnceLock<[u64; COUNT]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut out = [0u64; COUNT];
        // (the host's pairs of name and address, as the lift wrote them; a name not ours is another build's)
        for (name, addr) in host_sys::locations::resolved() {
            if let Some(l) = Location::by_name(&name) {
                out[l as usize] = addr;
            }
        }
        out
    })
}

/// Named locations a test sets, or the builder's stand-in for a game of a build ([`fake::set_for_build`]): each thread
/// has its own, empty (every location 0) until set.
#[cfg(any(test, feature = "fake"))]
pub mod fake {
    use std::cell::RefCell;

    use super::{COUNT, Location};

    thread_local! {
        static TABLE: RefCell<[u64; COUNT]> = const { RefCell::new([0; COUNT]) };
    }

    pub(super) fn get(at: Location) -> u64 {
        TABLE.with(|t| t.borrow()[at as usize])
    }

    /// Sets a location's address for this test thread.
    pub fn set(at: Location, addr: u64) {
        TABLE.with(|t| t.borrow_mut()[at as usize] = addr);
    }

    /// Every location back to 0 for this test thread.
    pub fn reset() {
        TABLE.with(|t| *t.borrow_mut() = [0; COUNT]);
    }

    /// Where [`set_for_build`] puts its locations: above the guest's first megabyte, which no read takes.
    const STAND_IN: u64 = 0x4000_0000;

    /// Each location the site tables give the build `build_id` ([`game_sites::named_in`]) set for this thread at an
    /// address of its own, with a function of the game's there (never called) for one they name a function: the
    /// locations a game of that build has, as the lift checks them; its fields at the table's own offsets
    /// ([`set_fields`]).
    pub fn set_for_build(build_id: &str) {
        for (addr, &at) in (STAND_IN..).step_by(8).zip(Location::ALL) {
            match game_sites::named_in(build_id, at.name()) {
                None => continue,
                // (a field's location is its offset, not an address: a stand-in there would be a wrong offset)
                Some(game_sites::NamedKind::Field(o)) => set(at, o.into()),
                Some(kind) => {
                    if kind == game_sites::NamedKind::Function {
                        host_sys::fake::add_function(addr, |_| host_sys::call::CallResult::default());
                    }
                    set(at, addr);
                }
            }
        }
    }

    /// Every field the site tables give the build `build_id` (its whole id: a `builds` key is 8 to 40 of its first
    /// digits) set for this test thread at the table's own offset, as the lift gives them to the game; nothing else.
    pub fn set_fields(build_id: &str) {
        for &at in Location::ALL {
            if let Some(game_sites::NamedKind::Field(o)) = game_sites::named_in(build_id, at.name()) {
                set(at, o.into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_the_defs_and_unique() {
        assert_eq!(Location::flags_manager.name(), "flags.manager");
        assert_eq!(Location::by_name("spawn.respawnSet"), Some(Location::spawn_respawnSet));
        let mut names: Vec<_> = Location::ALL.iter().map(|l| l.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), COUNT);
        // (the builder checks a build's names against this list by the ident: the name with each dot an underscore)
        for l in Location::ALL {
            assert_eq!(format!("{l:?}"), l.name().replace('.', "_"));
        }
    }

    #[test]
    fn an_unnamed_location_is_zero_and_no_function() {
        fake::reset();
        host_sys::fake::reset();
        assert_eq!(Location::pause_request.addr(), 0);
        assert_eq!(Location::pause_request.func(), None);
        fake::set(Location::pause_request, 0x8100_0000);
        assert_eq!(Location::pause_request.addr(), 0x8100_0000);
        assert_eq!(Location::pause_request.func(), None, "named, but the build has no function there");
        host_sys::fake::add_function(0x8100_0000, |_| host_sys::call::CallResult::default());
        assert_eq!(Location::pause_request.func(), Some(GameFn(0x8100_0000)));
    }

    /// A field's offset by its row's name: none without an entry (the feature off, its names said), the table's own
    /// with one.
    #[test]
    fn a_field_is_its_rows_offset_or_none() {
        fake::reset();
        assert!(Location::ui_textBoxText.field::<u64>().is_none());
        assert_eq!(
            fields([Location::ui_textBoxText, Location::ui_textBoxBytes]),
            Err(vec!["ui.textBoxText", "ui.textBoxBytes"])
        );
        fake::set(Location::ui_textBoxText, 0xf0);
        assert_eq!(Location::ui_textBoxText.field::<u64>().map(crate::mem::Field::offset), Some(0xf0));
        assert_eq!(fields([Location::ui_textBoxText, Location::ui_textBoxBytes]), Err(vec!["ui.textBoxBytes"]));
        fake::reset();
        fake::set_fields(crate::layout::queries::BUILD);
        let [text, bytes] = fields([Location::ui_textBoxText, Location::ui_textBoxBytes]).expect("the table's rows");
        assert!(text > 0 && bytes > text, "the table's entries for the build");
        assert_eq!(Location::ui_textBoxVtable.addr(), 0, "only fields: an address is set by its test");
    }

    /// A datum's or a function's address read as a field by mistake is no offset: none, and named as lacking.
    #[test]
    fn an_address_is_no_fields_offset() {
        fake::reset();
        fake::set(Location::ui_textBoxVtable, 0x8489_ab90);
        assert!(Location::ui_textBoxVtable.field::<u64>().is_none());
        fake::set(Location::ui_textBoxText, game_sites::FIELD_MAX + 1);
        fake::set(Location::ui_textBoxBytes, game_sites::FIELD_MAX);
        assert_eq!(
            fields([Location::ui_textBoxVtable, Location::ui_textBoxText, Location::ui_textBoxBytes]),
            Err(vec!["ui.textBoxVtable", "ui.textBoxText"])
        );
        assert_eq!(fields([Location::ui_textBoxBytes]), Ok([game_sites::FIELD_MAX]));
    }

    /// The builder's stand-in for a build: its data and functions at stand-in addresses, its fields at the table's own
    /// offsets (a field is no address: a stand-in there would be a wrong offset).
    #[test]
    fn a_build_stands_in_with_its_fields_at_the_tables_offsets() {
        fake::reset();
        host_sys::fake::reset();
        fake::set_for_build("e0f3ccfaf50065ae4ea01eb5aeb13b1a45da3348");
        assert_eq!(Location::ui_textBoxText.field::<u64>().map(crate::mem::Field::offset), Some(0xf0));
        assert!(Location::ui_textBoxVtable.addr() >= 0x4000_0000, "a datum at a stand-in address");
    }
}
