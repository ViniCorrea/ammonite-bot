import { character } from "@/demo/fixtures";
import type { StepKind } from "@/protocol/StepKind";
import type { ActivityEvent } from "@/state/types";
import { activityOf, buildLanes, latestAt, laneSummary, MAX_OPEN_MS, WINDOW_MS, type Segment } from "./timeline";

// Relógio do bot 5 min à frente do local: tudo aqui está no relógio do bot.
const LOCAL = Date.parse("2026-11-29T12:00:00Z");
const NOW = LOCAL + 5 * 60_000;
const S = 1_000;
const at = (ms: number) => new Date(ms).toISOString();

let seq = 0;
function started(name: string, tick: number, t: number, kind: StepKind = "fight", label = "Fight"): ActivityEvent {
  return {
    seq: ++seq,
    at: at(t),
    payload: { kind: "StepStarted", character: name, step: { tick, kind, label, decision: "d", item: null, flow: null } },
  };
}
function finished(
  name: string,
  tick: number,
  t: number,
  ok = true,
  kind: StepKind = "fight",
  message: string | null = null,
): ActivityEvent {
  return {
    seq: ++seq,
    at: at(t),
    payload: {
      kind: "StepFinished",
      character: name,
      step: { tick, kind, label: "Fight", decision: "d", item: null, flow: null },
      ok,
      error_code: ok ? null : 497,
      message,
    },
  };
}

const running = character({ name: "Ayla" });
const sleeping = character({
  name: "Dara",
  supervisor: { state: "sleeping", restarts_last_hour: 0, next_restart_at: null, reason: "idle" },
});

const pick = (s: Segment) => [s.start, s.end, s.activity, s.ok, s.count];

it("pairs_start_and_finish_and_carries_the_failure_message", () => {
  const lanes = buildLanes(
    [
      started("Ayla", 1, NOW - 100 * S),
      finished("Ayla", 1, NOW - 60 * S),
      started("Ayla", 2, NOW - 50 * S, "gather", "Gather"),
      finished("Ayla", 2, NOW - 20 * S, false, "gather", "inventory is full"),
    ],
    [running],
    NOW,
  );
  expect(lanes.Ayla.map(pick)).toEqual([
    [NOW - 100 * S, NOW - 60 * S, "fight", true, 1],
    [NOW - 50 * S, NOW - 20 * S, "gather", false, 1],
  ]);
  expect(lanes.Ayla[0]).toMatchObject({ label: "Fight", message: null });
  expect(lanes.Ayla[1]).toMatchObject({ label: "Gather", message: "inventory is full" });
});

it("finish_without_start_is_ignored", () => {
  const lanes = buildLanes([finished("Ayla", 7, NOW - 10 * S)], [running], NOW);
  expect(lanes.Ayla).toEqual([]);
  // Um fim com outro tick também não fecha o passo aberto.
  const other = buildLanes([started("Ayla", 1, NOW - 30 * S), finished("Ayla", 2, NOW - 20 * S)], [running], NOW);
  expect(other.Ayla.map(pick)).toEqual([[NOW - 30 * S, NOW, "fight", true, 1]]);
});

it("open_step_of_a_running_character_extends_but_not_past_five_minutes", () => {
  const recent = buildLanes([started("Ayla", 1, NOW - 30 * S)], [running], NOW);
  expect(recent.Ayla.map(pick)).toEqual([[NOW - 30 * S, NOW, "fight", true, 1]]);
  const old = buildLanes([started("Ayla", 1, NOW - 20 * 60_000)], [running], NOW);
  expect(old.Ayla.map(pick)).toEqual([[NOW - 20 * 60_000, NOW - 20 * 60_000 + MAX_OPEN_MS, "fight", true, 1]]);
});

it("open_step_of_a_sleeping_character_is_dropped", () => {
  const lanes = buildLanes(
    [started("Dara", 1, NOW - 90 * S), finished("Dara", 1, NOW - 80 * S), started("Dara", 2, NOW - 30 * S)],
    [sleeping],
    NOW,
  );
  expect(lanes.Dara.map(pick)).toEqual([[NOW - 90 * S, NOW - 80 * S, "fight", true, 1]]);
});

it("a_new_start_closes_a_still_open_step_capped_at_five_minutes", () => {
  const lanes = buildLanes(
    [
      started("Ayla", 1, NOW - 40 * 60_000),
      started("Ayla", 2, NOW - 30 * 60_000, "craft", "Craft"),
      finished("Ayla", 2, NOW - 29 * 60_000, true, "craft"),
    ],
    [running],
    NOW,
  );
  expect(lanes.Ayla.map(pick)).toEqual([
    [NOW - 40 * 60_000, NOW - 35 * 60_000, "fight", true, 1],
    [NOW - 30 * 60_000, NOW - 29 * 60_000, "craft", true, 1],
  ]);
});

it("merges_across_a_3s_gap_but_not_a_6s_one", () => {
  const close = buildLanes(
    [
      started("Ayla", 1, NOW - 100 * S),
      finished("Ayla", 1, NOW - 60 * S),
      started("Ayla", 2, NOW - 57 * S),
      finished("Ayla", 2, NOW - 20 * S),
    ],
    [running],
    NOW,
  );
  expect(close.Ayla.map(pick)).toEqual([[NOW - 100 * S, NOW - 20 * S, "fight", true, 2]]);
  const far = buildLanes(
    [
      started("Ayla", 1, NOW - 100 * S),
      finished("Ayla", 1, NOW - 60 * S),
      started("Ayla", 2, NOW - 54 * S),
      finished("Ayla", 2, NOW - 20 * S),
    ],
    [running],
    NOW,
  );
  expect(far.Ayla).toHaveLength(2);
});

it("never_merges_a_failure_with_a_success", () => {
  const lanes = buildLanes(
    [
      started("Ayla", 1, NOW - 100 * S),
      finished("Ayla", 1, NOW - 60 * S),
      started("Ayla", 2, NOW - 59 * S),
      finished("Ayla", 2, NOW - 20 * S, false, "fight", "boom"),
    ],
    [running],
    NOW,
  );
  expect(lanes.Ayla.map((s) => s.ok)).toEqual([true, false]);
});

it("logistics_merge_keeps_both_labels", () => {
  const lanes = buildLanes(
    [
      started("Ayla", 1, NOW - 30 * S, "move", "Move to (4, 1)"),
      finished("Ayla", 1, NOW - 20 * S, true, "move"),
      started("Ayla", 2, NOW - 18 * S, "bank", "Deposit all"),
      finished("Ayla", 2, NOW - 10 * S, true, "bank"),
    ],
    [running],
    NOW,
  );
  expect(lanes.Ayla).toHaveLength(1);
  expect(lanes.Ayla[0]).toMatchObject({ activity: "logistics", count: 2, label: "Move to (4, 1) · Deposit all" });
});

it("a_block_straddling_the_left_edge_is_trimmed", () => {
  const left = NOW - WINDOW_MS;
  const lanes = buildLanes(
    [
      started("Ayla", 1, left - 5 * 60_000),
      finished("Ayla", 1, left - 4 * 60_000),
      started("Ayla", 2, left - 60 * S),
      finished("Ayla", 2, left + 30 * S),
    ],
    [running],
    NOW,
  );
  expect(lanes.Ayla.map(pick)).toEqual([[left, left + 30 * S, "fight", true, 1]]);
});

it("a_trimmed_block_keeps_its_full_extent", () => {
  const left = NOW - WINDOW_MS;
  const lanes = buildLanes([started("Ayla", 1, left - 60 * S), finished("Ayla", 1, left + 30 * S)], [running], NOW);
  expect(lanes.Ayla[0]).toMatchObject({ start: left, fullStart: left - 60 * S, fullEnd: left + 30 * S });
});

it("ids_are_stable_as_the_window_slides_even_when_the_first_merged_step_leaves", () => {
  const left = NOW - WINDOW_MS;
  const events = [
    started("Ayla", 1, left + 10 * S),
    finished("Ayla", 1, left + 50 * S),
    started("Ayla", 2, left + 52 * S),
    finished("Ayla", 2, left + 90 * S),
    started("Ayla", 3, left + 30 * 60_000, "craft", "Craft"),
    finished("Ayla", 3, left + 31 * 60_000, true, "craft"),
  ];
  const before = buildLanes(events, [running], NOW);
  // 60 s depois o primeiro passo do bloco juntado já saiu da janela.
  const after = buildLanes(events, [running], NOW + 60 * S);
  expect(before.Ayla.map((s) => s.id)).toEqual([events[0].seq, events[4].seq]);
  expect(after.Ayla.map((s) => s.id)).toEqual([events[0].seq, events[4].seq]);
  expect(after.Ayla[0]).toMatchObject({ start: left + 60 * S, fullStart: left + 10 * S, count: 2 });
});

it("latest_at_finds_the_newest_event", () => {
  expect(latestAt([])).toBe(-Infinity);
  expect(latestAt([started("Ayla", 1, NOW - 5 * S), started("Ayla", 2, NOW + 3 * S), started("Ayla", 3, NOW)])).toBe(NOW + 3 * S);
});

it("bot_clock_ahead_of_local_still_places_events_in_the_window", () => {
  // Eventos dos últimos minutos no relógio do bot, que está 5 min à frente do local.
  const lanes = buildLanes([started("Ayla", 1, NOW - 2 * 60_000), finished("Ayla", 1, NOW - 60 * S)], [running], NOW);
  expect(lanes.Ayla.map(pick)).toEqual([[NOW - 2 * 60_000, NOW - 60 * S, "fight", true, 1]]);
});

it("every_character_gets_a_lane_and_others_are_ignored", () => {
  const lanes = buildLanes([started("Ghost", 1, NOW - 10 * S)], [running, sleeping], NOW);
  expect(Object.keys(lanes)).toEqual(["Ayla", "Dara"]);
  expect(lanes.Ayla).toEqual([]);
  expect(lanes.Dara).toEqual([]);
});

it("unreadable_timestamps_are_skipped", () => {
  const bad = { ...started("Ayla", 1, NOW - 10 * S), at: "nonsense" };
  expect(buildLanes([bad], [running], NOW).Ayla).toEqual([]);
});

it("activity_of_every_kind", () => {
  const kinds: Record<StepKind, string> = {
    fight: "fight",
    gather: "gather",
    craft: "craft",
    rest: "rest",
    bank: "logistics",
    move: "logistics",
    equip: "logistics",
    task: "logistics",
    market: "logistics",
    other: "logistics",
  };
  for (const [kind, activity] of Object.entries(kinds)) expect(activityOf(kind as StepKind)).toBe(activity);
});

it("lane_summary_adds_minutes_and_errors", () => {
  const seg = (activity: Segment["activity"], minutes: number, ok = true, count = 1): Segment => ({
    id: 1,
    fullStart: 0,
    fullEnd: minutes * 60_000,
    start: 0,
    end: minutes * 60_000,
    activity,
    ok,
    label: "",
    count,
    message: null,
  });
  expect(laneSummary([seg("fight", 2), seg("fight", 1.5), seg("rest", 1), seg("gather", 3, false, 2)])).toEqual({
    minutes: { fight: 3.5, gather: 3, craft: 0, logistics: 0, rest: 1 },
    errors: 2,
  });
  expect(laneSummary([])).toEqual({ minutes: { fight: 0, gather: 0, craft: 0, logistics: 0, rest: 0 }, errors: 0 });
});
