import type { HistoryView } from "@/protocol/HistoryView";
import { buckets, dropRows, errorStack, levelSteps, niceCeil, xpByCharacter } from "./history";

const H = 3_600_000;
const view = (over: Partial<HistoryView> = {}): HistoryView => ({
  from: 0,
  to: 2 * H,
  bucket_ms: H,
  tz_offset_ms: 0,
  details: { status: "ok", last_error: null, last_write_at: null, dropped: 0, size_bytes: 0 },
  xp: [],
  errors: [],
  levels: [],
  events: [],
  drops: [],
  ...over,
});

it("buckets_follow_the_zone_and_include_the_one_holding_to", () => {
  expect(buckets(view({ from: 10, to: 2 * H + 10 }))).toEqual([0, H, 2 * H]);
  // Dia local em UTC-3: começa às 03:00 UTC.
  const D = 24 * H;
  expect(buckets(view({ from: D, to: 2 * D, bucket_ms: D, tz_offset_ms: -3 * H }))).toEqual([3 * H, D + 3 * H]);
});

it("xp_fills_empty_intervals_with_zero_and_sorts_by_name", () => {
  const v = view({
    xp: [
      { t: 0, character: "Bo", xp: 5 },
      { t: 2 * H, character: "Bo", xp: 7 },
      { t: H, character: "Ana", xp: 3 },
    ],
  });
  expect(xpByCharacter(v)).toEqual([
    { character: "Ana", total: 3, points: [{ t: 0, xp: 0 }, { t: H, xp: 3 }, { t: 2 * H, xp: 0 }] },
    { character: "Bo", total: 12, points: [{ t: 0, xp: 5 }, { t: H, xp: 0 }, { t: 2 * H, xp: 7 }] },
  ]);
});

it("error_stack_keeps_the_four_biggest_codes_in_numeric_order_and_folds_the_rest", () => {
  const errors = ([[499, 10], [598, 9], [478, 8], [null, 7], [497, 2], [486, 1]] as const).map(([code, count]) => ({
    t: 0,
    code,
    count,
  }));
  const stack = errorStack(view({ errors }));
  expect(stack.keys).toEqual(["478", "499", "598", "?", "other"]);
  expect(stack.points).toEqual([
    { t: 0, "478": 8, "499": 10, "598": 9, "?": 7, other: 3 },
    { t: H, "478": 0, "499": 0, "598": 0, "?": 0, other: 0 },
    { t: 2 * H, "478": 0, "499": 0, "598": 0, "?": 0, other: 0 },
  ]);
});

it("error_stack_has_no_other_with_four_codes_or_fewer", () => {
  expect(errorStack(view({ errors: [{ t: H, code: 499, count: 1 }] })).keys).toEqual(["499"]);
  expect(errorStack(view()).keys).toEqual([]);
});

it("level_steps_filter_the_skill_and_hold_the_last_level_until_the_end", () => {
  const v = view({
    levels: [
      { t: 0, character: "Bo", skill: "mining", level: 2 },
      { t: 0, character: "Ana", skill: "", level: 9 },
      { t: 0, character: "Ana", skill: "mining", level: 4 },
      { t: H, character: "Ana", skill: "mining", level: 5 },
      { t: 2 * H, character: "Bo", skill: "mining", level: 3 },
    ],
  });
  expect(levelSteps(v, "mining")).toEqual([
    { character: "Ana", points: [{ t: 0, level: 4 }, { t: H, level: 5 }, { t: 2 * H, level: 5 }] },
    { character: "Bo", points: [{ t: 0, level: 2 }, { t: 2 * H, level: 3 }] },
  ]);
  expect(levelSteps(v, "fishing")).toEqual([]);
});

it("the_axis_ceiling_is_a_round_number", () => {
  expect([0, 7, 1060, 2000, 2400, 6100].map(niceCeil)).toEqual([1, 8, 1500, 2000, 2500, 7500]);
});

it("drop_rows_carry_the_rate_and_sort_by_quantity", () => {
  const drop = { kind: "fight", source: "chicken" };
  const rows = dropRows(
    view({
      drops: [
        { ...drop, code: "egg", quantity: 2, actions: 0 },
        { ...drop, code: "feather", quantity: 30, actions: 120 },
      ],
    }),
  );
  expect(rows.map((r) => [r.code, r.rate])).toEqual([["feather", 0.25], ["egg", null]]);
});
