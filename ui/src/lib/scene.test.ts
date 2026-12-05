import { character } from "@/demo/fixtures";
import type { CharacterView } from "@/protocol/CharacterView";
import type { StepInfo } from "@/protocol/StepInfo";
import type { StepKind } from "@/protocol/StepKind";
import type { TileView } from "@/protocol/TileView";
import { sceneFor } from "./scene";

const forest: TileView = { skin: "forest_1", content: { kind: "monster", code: "chicken" } };
const spawn: TileView = { skin: "spawn", content: null };
const rocks: TileView = { skin: "rocks_1", content: { kind: "resource", code: "copper_rocks" } };
const img = (k: string, c: string) => `https://artifactsmmo.com/images/${k}/${c}.png`;
const hero = (over: Partial<CharacterView> = {}) => character({ skin: "men1", tile: forest, ...over });
const step = (kind: StepKind, over: Partial<StepInfo> = {}): StepInfo => ({
  tick: 1, kind, label: kind, decision: "d", item: null, flow: null, ...over,
});
const run = (c: CharacterView, over: Partial<Parameters<typeof sceneFor>[0]> = {}) =>
  sceneFor({ c, frozen: false, active: true, stepTile: undefined, ...over });

it("fight uses the tile where it started, even after the character is moved", () => {
  const s = run(hero({ tile: spawn, step: step("fight") }), { stepTile: forest });
  expect([s.pose, s.ground, s.target]).toEqual(["fight", img("maps", "forest_1"), img("monsters", "chicken")]);
  expect(s.character).toBe(img("characters", "men1"));
});

it("fight on a tile without a monster has no target", () => {
  expect(run(hero({ tile: spawn, step: step("fight") })).target).toBeNull();
});

it("gather shows the resource and the equipped weapon as tool", () => {
  const equipment = [{ slot: "weapon", code: "copper_pickaxe" }];
  const s = run(hero({ tile: rocks, equipment, step: step("gather") }));
  expect([s.target, s.tool]).toEqual([img("resources", "copper_rocks"), img("items", "copper_pickaxe")]);
  expect(run(hero({ tile: rocks, step: step("gather") })).tool).toBeNull();
});

it("walk goes from the starting tile to the current one", () => {
  const s = run(hero({ tile: spawn, step: step("move") }), { stepTile: forest });
  expect([s.groundFrom, s.ground]).toEqual([img("maps", "forest_1"), img("maps", "spawn")]);
  expect(run(hero({ tile: spawn, step: step("move") })).groundFrom).toBeNull();
  expect(run(hero({ tile: spawn, step: step("move") }), { stepTile: spawn }).groundFrom).toBeNull();
});

it.each([
  ["craft", { item: "copper_bar" }, "craft", img("items", "copper_bar")],
  ["bank", { flow: "deposit" }, "deposit", "coin"],
  ["bank", { flow: "withdraw", item: "copper_ore" }, "withdraw", img("items", "copper_ore")],
  ["rest", {}, "rest", null],
  ["rest", { item: "apple" }, "eat", img("items", "apple")],
  ["equip", { item: "copper_dagger" }, "equip", img("items", "copper_dagger")],
  ["equip", {}, "equip", null],
  ["task", {}, "hand", "coin"],
  ["market", { item: "egg" }, "hand", img("items", "egg")],
  ["other", {}, "waiting", null],
] as const)("%s %o", (kind, over, pose, item) => {
  const s = run(hero({ step: step(kind, over) }));
  expect([s.pose, s.item]).toEqual([pose, item]);
});

it("frozen wins, and a finished countdown means waiting on the current tile", () => {
  const c = hero({ tile: spawn, step: step("fight") });
  expect(run(c, { frozen: true }).pose).toBe("frozen");
  const w = run(c, { active: false, stepTile: forest });
  expect([w.pose, w.ground, w.target]).toEqual(["waiting", img("maps", "spawn"), null]);
});

it("no appearance yet means no character, no tile means plain floor", () => {
  expect(run(hero({ loaded: false })).character).toBeNull();
  expect(run(hero({ skin: "" })).character).toBeNull();
  expect(run(hero({ tile: null })).ground).toBeNull();
});
