// The animation API's calls and refusals against the fake game, from the tests' own code (which holds the mod's
// permissions: actors.read and actors.animate): what plays, what is held, what the rules do, and what is refused.

import { animSlots, animated, animation, clearAnimRate, clearAnimationRules, expression, faceNames, list, play, setAnimRate, setAnimVar, setAnimationRules, stopAnimation } from "longshot/actors";
import type { Actor } from "longshot";
import type { FakeGame, Tests } from "longshot/testing";

const scene = (game: FakeGame) =>
  game.enterMap("HyruleField_Child").setPlayer({ life: 12, position: { x: 0, y: 0, z: 0 } })
    .setActor("link", { type: "Player", life: 12, maxLife: 12, position: { x: 0, y: 0, z: 0 } })
    .setActor("pot", { type: "Pot", file: "Obj_Pot_A_01", position: { x: 2, y: 0, z: 0 } })
    .setFaces("link", ["FaceCalm", "FaceGlad"]).setFaces("pot", ["FaceCalm"]);
const actor = (type: string): Actor => list({ type, limit: 1 })[0].actor;
const slot = (game: FakeGame, key: string, n: number) => game.animation(key).slots[n];

export default {
  "the slots have stable names and the states are the graph's": async (game, assert) => {
    scene(game);
    await game.frames(2);
    const link = actor("Player");
    assert.deepEqual(animSlots, { body: 0, face: 4, voice: 6, mask: 8 });
    assert.deepEqual(faceNames(link), ["FaceCalm", "FaceGlad"]);
    const slots = animation(link)!;
    assert.equal(slots.length, 9);
    assert.deepEqual(slots.filter((s) => s.label).map((s) => [s.slot, s.label]), [[0, "body"], [4, "face"], [6, "voice"], [8, "mask"]]);
    assert.equal(animation(actor("Pot"))!.every((s) => s.label === null), true, "the labels are Link's");
  },

  "play and expression are made at the actor's next update, and unknown names are refused": async (game, assert) => {
    scene(game);
    await game.frames(2);
    const link = actor("Player");
    assert.equal(play(link, animSlots.body, "Roll", { blend: 6 }), true);
    assert.equal(slot(game, "link", 0).name, null, "not before the actor's update");
    await game.frames(1);
    assert.equal(slot(game, "link", 0).name, "Roll");
    assert.equal(slot(game, "link", 0).blend, 6);
    assert.equal(expression(link, "FaceGlad"), true);
    await game.frames(1);
    assert.equal(slot(game, "link", 4).name, "FaceGlad");
    assert.throws(() => play(link, 0, "NoSuchState"), /no state named/);
    assert.throws(() => expression(link, "Roll"), /no face animation named "Roll"; it has FaceCalm, FaceGlad/);
    assert.throws(() => play(link, 40, "Roll"), /slot is 0 to 31/);
    assert.throws(() => play(link, 20, "Roll"), /9 animation slots/);
    assert.throws(() => stopAnimation(link, 9), /9 animation slots/);
    assert.throws(() => setAnimRate(link, 12, 1), /9 animation slots/);
    assert.throws(() => play(link, 0, "a b"), /1 to 63 bytes/);
    assert.throws(() => play(link, 0, "Roll", { blend: 601 }), /0 to 600/);
    assert.equal(expression(actor("Pot"), "FaceCalm"), true, "any actor with a face slot and face states");
  },

  // (some of the game's characters wait in a `Wait` no record of their graph names: play refused it, so a mod that had
  // one play something else could not give him his own state back)
  "a state the game played on an actor can be asked of it again, though its graph's list misses it": async (game, assert) => {
    scene(game);
    await game.frames(2);
    const pot = actor("Pot");
    const body = () => animation(pot)!.find((s) => s.slot === animSlots.body)!.name;
    assert.throws(() => play(pot, 0, "Wait"), /no state named/, "never seen on it");
    game.playAnimation("pot", 0, "Wait");
    assert.equal(body(), "Wait");
    assert.equal(play(pot, 0, "Roll"), true);
    await game.frames(2);
    assert.equal(body(), "Roll");
    assert.equal(play(pot, 0, "Wait"), true, "its own state, read above");
    await game.frames(2);
    assert.equal(body(), "Wait");
    assert.throws(() => play(actor("Player"), 0, "Wait"), /no state named/, "another actor's");
    await game.frames(2);
    assert.equal(play(pot, 0, "Roll"), true);
    await game.frames(2);
    game.setFaces("pot", ["FaceGlad"]);
    assert.throws(() => play(pot, 0, "Wait"), /no state named/, "read with the animation set it had before");
  },

  "a state the game played on an actor is taken however many were read on it": async (game, assert) => {
    const many = Array.from({ length: 70 }, (_, i) => `Many${i}`);
    scene(game).setFaces("pot", many);
    await game.frames(2);
    const pot = actor("Pot");
    const read = (names: string[]) => {
      for (const name of names) {
        game.playAnimation("pot", 0, name);
        animation(pot);
      }
    };
    read(many);
    game.playAnimation("pot", 0, "Wait");
    assert.equal(play(pot, 0, "Wait"), true, "playing now, 70 read before");
    await game.frames(2);
    read(many);
    assert.equal(play(pot, 0, "Wait"), true, "read before the last 70");
  },

  "a held speed beats the game's reset, and is put back when cleared": async (game, assert) => {
    scene(game);
    await game.frames(2);
    const link = actor("Player");
    const pot = actor("Pot");
    play(link, 0, "Walk");
    play(pot, 0, "Walk");
    await game.frames(2);
    assert.equal(setAnimRate(link, animSlots.body, 0.5), true);
    assert.equal(setAnimRate(pot, 0, 0.25), true);
    await game.frames(3);
    const t0 = [slot(game, "link", 0).time, slot(game, "pot", 0).time];
    await game.frames(40);
    const t1 = [slot(game, "link", 0).time, slot(game, "pot", 0).time];
    assert.ok(Math.abs(t1[0] - t0[0] - 20) < 0.01, `Link's body: half speed in spite of his reset (${t1[0] - t0[0]})`);
    assert.ok(Math.abs(t1[1] - t0[1] - 10) < 0.01, "the pot's: a quarter");
    assert.equal(slot(game, "link", 0).rate, 0.5);
    assert.equal(clearAnimRate(link, { slot: 0 }), true);
    assert.equal(clearAnimRate(link), false, "none left");
    clearAnimRate(pot);
    await game.frames(8);
    assert.deepEqual([slot(game, "link", 0).rate, slot(game, "pot", 0).rate], [1, 1], "put back, the pot's too: the game does not");
    assert.throws(() => setAnimRate(link, 0, 17), /0 to 16/);
    assert.throws(() => setAnimRate(link, 0, Number.NaN), /finite/);
  },

  "rules cancel, replace and change the game's plays, and the event says what was done": async (game, assert) => {
    scene(game);
    await game.frames(2);
    const link = actor("Player");
    const seen: string[] = [];
    animated.on((e) => seen.push(`${e.label ?? e.slot}:${e.name}:${e.blend}:${e.result}`));
    game.playAnimation("link", 0, "Walk", { blend: 3 });
    await game.frames(2);
    assert.equal(setAnimationRules([
      { slot: 4, cancel: true },
      { slot: 0, name: "Roll", replace: "Walk", blend: 9 },
    ]), true);
    await game.frames(2);
    game.playAnimation("link", 4, "FaceGlad");
    game.playAnimation("link", 0, "Roll");
    game.playAnimation("link", 0, "Idle");
    await game.frames(2);
    assert.equal(slot(game, "link", 4).name, null, "the face play was cancelled");
    assert.equal(slot(game, "link", 0).name, "Idle");
    assert.deepEqual(seen, ["body:Walk:3:played", "face:FaceGlad:null:cancelled", "body:Roll:null:changed", "body:Idle:null:played"]);
    game.playAnimation("link", 0, "Roll");
    await game.frames(1);
    assert.deepEqual([slot(game, "link", 0).name, slot(game, "link", 0).blend], ["Walk", 9], "replaced, with its cross-fade");
    assert.equal(clearAnimationRules(), true);
    await game.frames(2);
    game.playAnimation("link", 4, "FaceGlad");
    assert.equal(slot(game, "link", 4).name, "FaceGlad", "no rule: played");
    assert.equal(clearAnimationRules(), false);
    assert.throws(() => setAnimationRules([{ slot: 4 }]), /cancels the play/);
    assert.throws(() => setAnimationRules([{ replace: "a b" }]), /1 to 63 bytes/);
    assert.throws(() => setAnimationRules(Array.from({ length: 17 }, () => ({ cancel: true }))), /at most 16/);
    void link;
  },

  "a rule for one type of actor leaves the others alone": async (game, assert) => {
    scene(game);
    await game.frames(2);
    setAnimationRules([{ type: "Pot", cancel: true }]);
    await game.frames(2);
    game.playAnimation("link", 0, "Roll");
    game.playAnimation("pot", 0, "Roll");
    await game.frames(1);
    assert.deepEqual([slot(game, "link", 0).name, slot(game, "pot", 0).name], ["Roll", null]);
  },

  "stopping a slot, and a variable the controller has": async (game, assert) => {
    scene(game);
    await game.frames(2);
    const link = actor("Player");
    play(link, 0, "Walk");
    await game.frames(2);
    assert.equal(stopAnimation(link, 0, { blend: 4 }), true);
    await game.frames(1);
    assert.equal(slot(game, "link", 0).name, null);
    assert.equal(setAnimVar(link, "VarInt", 3), true);
    assert.equal(setAnimVar(link, "VarFlag", true), true);
    await game.frames(1);
    assert.deepEqual(game.animation("link").variables, { VarInt: 3, VarFlag: true });
    assert.throws(() => setAnimVar(link, "x", "no" as unknown as number), /number or a boolean/);
  },
} satisfies Tests;
