import { character, event, snapshot } from "@/demo/fixtures";
import { emptyEconomy } from "@/lib/economy";
import { fromSnapshot } from "@/state/reducer";
import type { Snapshot } from "@/protocol/Snapshot";
import { awaySummary, mergeSeen, takeSeen } from "./away";

const T0 = Date.parse("2026-11-29T08:00:00Z");
const HOUR = 3_600_000;
const at = (ms: number) => new Date(ms).toISOString();
const data = (over: Partial<Snapshot> = {}) => fromSnapshot(snapshot(over), { local: T0, bot: T0 });

const ana = (level: number, mining: number, gold = 100) =>
  character({ name: "Ana", level, gold, skills: [{ name: "mining", level: mining }] });

it("nothing_to_remember_before_a_character_loads", () => {
  expect(takeSeen(data({ characters: [character({ loaded: false })] }), T0)).toBeNull();
});

it("summarizes_points_gold_levels_achievements_sales_and_trips_since_last_seen", () => {
  const before = takeSeen(data({ characters: [ana(10, 4)] }), T0)!;
  const later = data({
    account: { ...snapshot().account, points_earned: 6, bank_gold: 1_500 },
    characters: [ana(11, 6, 80)],
    health: {
      ...snapshot().health,
      circuit_breaker_trips: [
        { at: at(T0 - HOUR), character: "Ana", reason: "old" },
        { at: at(T0 + HOUR), character: "Ana", reason: "new" },
      ],
    },
    economy: emptyEconomy({
      trades: [
        { at: at(T0 + HOUR), kind: "sold", code: "egg", quantity: 2, price: 5, total: 10, character: "Ana", reason: null },
        { at: at(T0 + HOUR), kind: "bought", code: "egg", quantity: 1, price: 5, total: 5, character: "Ana", reason: null },
        { at: at(T0 - HOUR), kind: "sold", code: "egg", quantity: 9, price: 9, total: 81, character: "Ana", reason: null },
      ],
    }),
    recent_events: [
      event(1, { kind: "AchievementEarned", code: "old_one", points: 1 }, at(T0 - HOUR)),
      event(2, { kind: "AchievementEarned", code: "chicken_slayer", points: 3 }, at(T0 + HOUR)),
    ],
  });
  expect(awaySummary(before, later)).toEqual({
    since: T0,
    points: 3,
    // 100 + 1000 antes; 80 + 1500 agora.
    gold: 480,
    levels: [
      { name: "Ana", skill: null, from: 10, to: 11 },
      { name: "Ana", skill: "mining", from: 4, to: 6 },
    ],
    achievements: ["chicken_slayer"],
    sales: { count: 1, total: 10 },
    trips: 1,
  });
});

it("gold_is_unknown_when_a_remembered_character_is_not_loaded", () => {
  const bia = character({ name: "Bia", gold: 50 });
  const before = takeSeen(data({ characters: [ana(10, 4), bia] }), T0)!;
  const later = data({ characters: [ana(10, 4), { ...bia, loaded: false, gold: 0 }] });
  expect(awaySummary(before, later)!.gold).toBeNull();
});

it("another_account_is_not_compared", () => {
  const before = takeSeen(data(), T0)!;
  const other = data({ account: { ...snapshot().account, account: "other" } });
  expect(awaySummary(before, other)).toBeNull();
});

it("an_unloaded_character_keeps_what_was_remembered", () => {
  const before = takeSeen(data({ characters: [ana(10, 4), character({ name: "Bia" })] }), T0)!;
  const next = takeSeen(data({ characters: [ana(11, 4), character({ name: "Bia", loaded: false })] }), T0 + HOUR)!;
  const merged = mergeSeen(before, next);
  expect(merged.at).toBe(T0 + HOUR);
  expect(merged.characters.Ana.level).toBe(11);
  expect(merged.characters.Bia).toEqual(before.characters.Bia);
});
