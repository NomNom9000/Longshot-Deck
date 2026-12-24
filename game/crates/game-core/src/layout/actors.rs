//! The layout of the game's actors (GameActor), their components, and what the actors service reads and writes there.
//!
//! Every actor Link meets is a GameActor (the class the game registers by that name; Link is one too). These are the
//! fields the game's own event queries read (build e0f3ccfa: docs/dev/reference/actors.md and its section "the
//! actors' other fields"). An actor's first word is its class's vtable (the named location `actors.vtable` for a
//! GameActor). A field of several floats is a `Field<[f32; N]>`: [`crate::actors`] reads it as bytes, unaligned.

use crate::mem::Field;

// ---- the actor itself ----

/// An actor's first word: its class's vtable (GameActor's: the named location `actors.vtable`).
pub const VTABLE: Field<u64> = Field::new(0);
/// Its id (u32), as the actor links keep it. (also layout::attach)
pub const ID: Field<u32> = Field::new(0x18);
/// Its state (u32): 3 made, 4 in the map, 7 to 11 while it is torn down. (also layout::attach, layout::spawn)
pub const STATE: Field<u32> = Field::new(0x2c);
/// The first state of an actor being torn down (7 to 11, both included).
pub const STATE_TEARDOWN_FIRST: u32 = 7;
/// The last state of an actor being torn down.
pub const STATE_TEARDOWN_LAST: u32 = 11;
/// Its handle object: +0x40 the actor, +0x48 its id. (also layout::attach)
pub const HANDLE: Field<u64> = Field::new(0x1b0);
/// Its actor file's name: a pointer to the text ("Obj_Pot_A_01": what a spawn asks for and checks its actor by).
pub const FILE: Field<u64> = Field::new(0x260);
/// Its components; the life component at +0x2b8 of them.
pub const COMPONENTS: Field<u64> = Field::new(0x270);
/// Its position: three floats, metres (Link's is read the same way).
pub const POS: Field<[f32; 3]> = Field::new(0x31c);
/// Its rotation: nine floats, a 3x3 by rows. Its local axes are the columns, forward (+z) the third
/// (QueryActorGetForwardDir reads +0x330, +0x33c, +0x348).
pub const ROT: Field<[f32; 9]> = Field::new(0x328);
/// Its scale: three floats (ExecuteActorChangeScale's).
pub const SCALE: Field<[f32; 3]> = Field::new(0x34c);
/// A number the game gives each actor as it is made, never reused (u32). (also layout::rules)
pub const SERIAL: Field<u32> = Field::new(0x458);

// ---- a handle object and an actor link (the engine's stale-handle test) ----

/// A handle object's actor.
pub const HANDLE_ACTOR: Field<u64> = Field::new(0x40);
/// A handle object's id: the actor's while the handle is its.
pub const HANDLE_ID: Field<u32> = Field::new(0x48);
/// An actor link (`{ class, handle, id }`): its handle object. (also layout::rules)
pub const LINK_HANDLE: Field<u64> = Field::new(0x08);
/// An actor link's id; `u32::MAX` while it is empty. (also layout::rules)
pub const LINK_ID: Field<u32> = Field::new(0x10);
/// An actor link's bytes, from its start to past its id.
pub const LINK_SIZE: u64 = 0x18;

/// A checked link, as the game keeps one where it must tell a reused actor: first the serial of the actor it was set
/// to ([`SERIAL`]) ...
pub const CHECKED_LINK_SERIAL: Field<u32> = Field::new(0x00);
/// ... then an actor link at +8. It names that actor only while the actor the link names has the same serial (the
/// game's own test, f_8039ad80).
pub const CHECKED_LINK_LINK: u64 = 0x08;
/// A checked link's bytes (checked mapped before its link is read, so no offset into it wraps).
pub const CHECKED_LINK_SIZE: u64 = 0x20;

// ---- the components ----

/// Of the components: the ModelBind component. (also layout::attach)
pub const MODELBIND: Field<u64> = Field::new(0x18);
/// Of the components: the physics; its +0x20, and that one's +0x190 the main rigid body
/// (QueryPhysicsGetActorVelocity, OneShotPhysicsRigidBodySetVelocityMps).
pub const PHYSICS: Field<u64> = Field::new(0x50);
/// Of the physics: its rigid bodies.
pub const PHYSICS_BODIES: Field<u64> = Field::new(0x20);
/// Of the rigid bodies: the main one.
pub const BODIES_MAIN: Field<u64> = Field::new(0x190);
/// Of a rigid body: its transform, a 3x4 by rows (the rotation's rows, each followed by the position's part: x at
/// +0x8c, y at +0x9c, z at +0xac, as layout::fixes' BODY_POS). One its setter is handed is here by the actor's next
/// update (the physics step between), an update before the actor's own copy (POS, ROT) has it.
pub const BODY_TRANSFORM: Field<[f32; 12]> = Field::new(0x80);
/// Of a rigid body: its linear velocity, three floats, metres a second (its angular velocity follows, at +0xec).
pub const BODY_LINEAR_VELOCITY: Field<[f32; 3]> = Field::new(0xe0);
/// From the actor's components to its character controller (host/hos_main.c's controller chain): the physics, then
/// +0x20, +0x10 and +0x08, each a pointer.
pub const CONTROLLER_CHAIN: [u64; 4] = [0x50, 0x20, 0x10, 0x08];
/// Of a character controller: its own rigid body (what its +0x120 getter returns).
pub const CONTROLLER_BODY: Field<u64> = Field::new(0x20);
/// Of a character controller: its state record (QueryPhysicsCctIsOnGround's reads) ...
pub const CCT_STATE: Field<u64> = Field::new(0x48);
/// ... whose u32 at +0x58 is an index (below 3) into the pointers at +0x40 ...
pub const CCT_STATE_INDEX: Field<u32> = Field::new(0x58);
/// ... (the pointers, 8 bytes each) ...
pub const CCT_STATE_RECORDS: u64 = 0x40;
/// ... (how many: an index at or past this reads the first) ...
pub const CCT_STATE_RECORD_COUNT: u32 = 3;
/// ... whose record's u32 at +0x10 is 0 on the ground.
pub const CCT_RECORD_AIRBORNE: Field<u32> = Field::new(0x10);
/// Of the components: the life component. (also layout::rules)
pub const LIFE_COMPONENT: Field<u64> = Field::new(0x2b8);
/// Of the components: the model controller; its byte +0xe5 is shown (OneShotSetModelVisible).
pub const MODEL: Field<u64> = Field::new(0x260);
/// Of the model controller: shown (a byte, 0 or 1).
pub const MODEL_SHOWN: Field<u8> = Field::new(0xe5);
/// Of the model controller: its u32 of changes ...
pub const MODEL_DIRTY: Field<u32> = Field::new(0x120);
/// ... 0x800 the shown byte's, as the action sets it.
pub const MODEL_DIRTY_SHOWN: u32 = 0x800;
/// Of the components: what Link can lift (pots, rocks, bombs).
pub const LIFTABLE: Field<u64> = Field::new(0x2c0);
/// Of the liftable: a byte, bit 0 the state below is valid (the queries read 10 when not).
pub const LIFTABLE_ACTIVE: Field<u8> = Field::new(0x28);
/// Of the liftable: the game's state number (u32; [`crate::actors::Lift`] maps it).
pub const LIFTABLE_STATE: Field<u32> = Field::new(0x2c);
/// Of the liftable: the velocity it was last thrown with, three floats (QueryLiftableGetLastCalcedThrownVelocity).
pub const LIFTABLE_THROWN: Field<[f32; 3]> = Field::new(0x17c);
/// Of the liftable: its lifter, a checked link (QueryLiftableGetLifterLink's).
pub const LIFTABLE_LIFTER: u64 = 0xc0;
/// Of Link's components: his lifter, what carries (QueryLifterIsStateBindWithLiftable's).
pub const LIFTER: Field<u64> = Field::new(0x2c8);
/// Of the lifter: its state (u32), with something in its hands in [`LIFTER_HOLDS`] (f_82e70280).
pub const LIFTER_STATE: Field<u32> = Field::new(0x2b0);
/// Of the lifter: what it lifts, a checked link (QueryLifterIsEnableRequestPuttingAway's, f_82e716c0).
pub const LIFTER_LIFTABLE: u64 = 0x1a8;
/// Of the liftable: a byte, bit 0 it goes back in the bag when put away (the same query's).
pub const LIFTABLE_PUTS_AWAY: Field<u8> = Field::new(0x279);
/// Lifting, carrying.
pub const LIFTER_HOLDS: [u32; 2] = [2, 3];
/// Of the components: the BSA component (its action, as the game's queries read it).
pub const BSA: Field<u64> = Field::new(0x188);
/// Of the BSA component: its slot 0, a pointer to the action's record.
pub const BSA_SLOT: Field<u64> = Field::new(0x1c0);
/// Of the action's record: its verb (u32), a number the game names itself.
pub const BSA_VERB: Field<u32> = Field::new(0x28);
/// A verb that stands for another: the one at [`BSA_VERB_INNER_AT`] is read instead.
pub const BSA_VERB_INNER: u32 = 0x11a;
/// Of the action's record: the inner verb.
pub const BSA_VERB_INNER_AT: Field<u32> = Field::new(0x4c);
/// Of the components: the Shootable component (QueryShootableGetState reads it).
pub const SHOOTABLE: Field<u64> = Field::new(0x3d0);
/// Of the components: the target component.
pub const TARGET: Field<u64> = Field::new(0x418);
/// Of the target component: its 16 slots of 0x130 bytes, each a checked link first; slot 0 is the one read.
pub const TARGET_SLOTS: u64 = 0x28;
/// Of a target slot: a byte, 2 while the slot holds a target (the game's queries' test).
pub const TARGET_SLOT_STATE: Field<u8> = Field::new(0x28 + 0x12a);
/// The target slot's byte while it holds one.
pub const TARGET_SLOT_SET: u8 = 2;

// ---- the life component (also layout::rules) ----

/// Of the life component: its class's vtable is the named location `rules.lifeVtable` (the word at +0).
pub const LIFE_VTABLE: Field<u64> = Field::new(0);
/// Of the life component: a pointer to the life's parameter; the life is the int at +8.
pub const LIFE_CURRENT: Field<u64> = Field::new(0x1c10);
/// Of the life component: the same for the maximum.
pub const LIFE_MAX: Field<u64> = Field::new(0x1c18);
/// Of a life parameter: its value (quarter hearts).
pub const LIFE_PARAM_VALUE: Field<i32> = Field::new(8);
/// Of the life component: the actor's resource record; its name, inline, at +0x58 ("Player").
pub const LIFE_RESOURCE: Field<u64> = Field::new(0x10);
/// Of the resource record: its name, inline (at most [`RESOURCE_NAME_SIZE`] bytes).
pub const RESOURCE_NAME: u64 = 0x58;
/// The resource name's bytes read in one copy.
pub const RESOURCE_NAME_SIZE: usize = 64;
/// Of the life component: the internal damage calculator. A hit registered there is applied by the life apply later in
/// the actor's update, with the game's own death processing ...
pub const INTERNAL_DAMAGE: u64 = 0x1338;
/// ... whose +8 is its actor ...
pub const INTERNAL_DAMAGE_OWNER: Field<u64> = Field::new(0x1338 + 8);
/// ... whose +0x18 is the hit registered and not applied yet (u32, quarter hearts: the registrar stores it, and the life
/// apply puts it back to 0 with the rest of what the registrar touched; a pause between the two holds it). Read only:
/// the life apply takes its hit from elsewhere (0 written there, a held hit was still made) ...
pub const INTERNAL_DAMAGE_HIT: Field<u32> = Field::new(0x1338 + 0x18);
/// ... and whose bytes the registrar touches.
pub const INTERNAL_DAMAGE_SIZE: u64 = 0x570;

/// The internal hit record handed to the registrar (on the caller's stack; no pointer to it escapes the call): its
/// size ...
pub const HIT_RECORD_SIZE: usize = 0x28;
/// ... the hit (u32, quarter hearts) ...
pub const HIT_RECORD_DAMAGE: usize = 0x00;
/// ... its type (u32) ...
pub const HIT_RECORD_TYPE: usize = 0x14;
/// ... 9: the internal hit the life component itself uses ...
pub const HIT_TYPE_INTERNAL: u32 = 9;
/// ... its attribute (u32): 1 ...
pub const HIT_RECORD_ATTRIBUTE: usize = 0x20;
/// ... and its flag (u32): 1, credited to a player (which also means the registrar needs no collision context in x1).
pub const HIT_RECORD_FROM_PLAYER: usize = 0x24;
/// The most a scripted hit may be (quarter hearts).
pub const DAMAGE_MAX: i32 = 65535;

// ---- the character controller's methods, by vtable slot ----

/// The controller's position change (OneShotPhysicsCctChangePosition's, f_806d2530), at its vtable +0xe8.
pub const CCT_CHANGE_POSITION_SLOT: u64 = 0xe8;
/// Its rotation change (OneShotCctChangeRotation's: a 3x3 by rows), at +0x110.
pub const CCT_CHANGE_ROTATION_SLOT: u64 = 0x110;
/// Its velocity set (ExecutePhysicsCctSetLinearVelocityMps's: metres a second), at +0x78.
pub const CCT_SET_VELOCITY_SLOT: u64 = 0x78;

// ---- calls whose arguments are put below the caller's stack ----

/// How far below the caller's stack pointer what a function reads through a pointer is put (then aligned down to 16),
/// as game_call's callers do.
pub const BELOW_STACK: u64 = 0x80;
/// The bytes made ready there for a vector or matrix argument.
pub const BELOW_STACK_SIZE: usize = 64;

// ---- the game's query that names a BSA verb (QueryBSAActionVerbToString's execute) ----

/// The query node's bytes, put below the caller's stack.
pub const VERB_NODE_SIZE: usize = 0x60;
/// The node's +0x20: a pointer to the verb's cell ...
pub const VERB_NODE_VERB_PTR: usize = 0x20;
/// ... its +0x28: a pointer to the answer's cell, which the query sets to the name's text ...
pub const VERB_NODE_ANSWER_PTR: usize = 0x28;
/// ... the verb's cell, in the node (u32) ...
pub const VERB_NODE_VERB_CELL: usize = 0x40;
/// ... the answer's cell, in the node (a pointer).
pub const VERB_NODE_ANSWER_CELL: usize = 0x50;

// ---- a behaviour-tree query node (the lights' QueryShootableGetState; also layout::queries) ----

/// A query node's +8 -> +8 -> +0x1f0 is its actor: the first two steps ...
pub const QUERY_NODE_OWNER: Field<u64> = Field::new(0x08);
/// ... and the last.
pub const QUERY_OWNER_ACTOR: Field<u64> = Field::new(0x1f0);
/// The node's answer pointer: the lights site's slot is the node plus this.
pub const QUERY_ANSWER: u64 = 0x20;
/// The answer that lights a bomb's fuse.
pub const SHOOTABLE_LIT: u32 = 2;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_hold_their_fields() {
        assert!(TARGET_SLOT_STATE.offset() - TARGET_SLOTS < 0x130, "slot 0's byte is inside slot 0");
        const { assert!(CHECKED_LINK_LINK + LINK_SIZE <= CHECKED_LINK_SIZE) }
        assert_eq!(INTERNAL_DAMAGE_OWNER.offset(), INTERNAL_DAMAGE + 8);
        const { assert!(HIT_RECORD_FROM_PLAYER + 4 <= HIT_RECORD_SIZE) }
        const { assert!(VERB_NODE_ANSWER_CELL + 8 <= VERB_NODE_SIZE) }
        assert!(VERB_NODE_SIZE as u64 <= BELOW_STACK, "the node stays below the caller's stack");
    }
}
