import { character, event, snapshot } from "@/demo/fixtures";
import type { StepInfo } from "@/protocol/StepInfo";
import { ACTIVITY_CAP, ACTIVITY_RETENTION_MS, FEED_CAP, applyEvent, fromSnapshot } from "./reducer";
import { useBot } from "./store";

const NOW = Date.parse("2026-11-29T12:00:00Z");
const clock = { local: NOW, bot: NOW };
const iso = (offsetMs: number) => new Date(NOW + offsetMs).toISOString();
const step: StepInfo = { tick: 7, kind: "fight", label: "Fight", decision: "Fight", item: null, flow: null };
const cooldown = { expires_at: iso(30_000), total_seconds: 30, reason: "fight" };
const base = () => fromSnapshot(snapshot({ seq: 10, characters: [character({ name: "Ayla" })] }), clock);

it("o estado do histórico vem do snapshot e muda por evento", () => {
  const d = fromSnapshot(snapshot({ seq: 10, history: "ok" }), clock);
  expect(d.history).toBe("ok");
  const next = applyEvent(d, { seq: 11, at: iso(0), payload: { kind: "HistoryChanged", status: "unavailable" } }, clock);
  expect(next.history).toBe("unavailable");
});

it("bot_changed_replaces_the_bot_state", () => {
  const bot = { state: "stopping", since: iso(0), ended: null } as const;
  const next = applyEvent(base(), event(11, { kind: "BotChanged", bot }, iso(0)), clock);
  expect(next.bot).toEqual(bot);
  expect(next).toMatchObject({ seq: 11, activity: [], feed: [] });
});

// Passa pelo store: é ele que decide o que sobra do estado anterior quando chega um snapshot.
it("a_new_snapshot_replaces_everything_from_the_previous_run", () => {
  useBot.getState().reset();
  const a = snapshot({ seq: 500, characters: [character({ name: "Old", cooldown })] });
  useBot.getState().onSnapshot(a, NOW);
  useBot.getState().onEvent(event(501, { kind: "StepStarted", character: "Old", step }, iso(0)), NOW);
  useBot.getState().onEvent(event(502, { kind: "AchievementEarned", code: "x", points: 1 }, iso(0)), NOW);
  expect(useBot.getState().data?.activity).toHaveLength(2);

  const b = snapshot({ seq: 2, characters: [character({ name: "New" })] });
  useBot.getState().onSnapshot(b, NOW);
  expect(useBot.getState().data).toEqual(fromSnapshot(b, clock));
  expect(useBot.getState().data).toMatchObject({ seq: 2, activity: [], cooldowns: {} });
});

it("snapshot_history_is_filtered_and_its_seq_is_ignored", () => {
  const d = fromSnapshot(
    snapshot({
      seq: 3,
      recent_events: [
        event(900, { kind: "StepStarted", character: "Ayla", step }, iso(-ACTIVITY_RETENTION_MS - 1)),
        event(950, { kind: "Log", character: null, line: "x" }, iso(-10)),
        event(2, { kind: "StepStarted", character: "Ayla", step }, iso(-9)),
        event(990, { kind: "AchievementEarned", code: "x", points: 1 }, iso(-8)),
      ],
    }),
    clock,
  );
  expect(d.seq).toBe(3);
  expect(d.activity.map((e) => e.seq)).toEqual([2, 990]);
});

it("snapshot_anchors_cooldowns_from_the_expiry", () => {
  const d = fromSnapshot(
    snapshot({
      characters: [
        character({ name: "Ayla", cooldown: { ...cooldown, expires_at: iso(10_000) } }),
        character({ name: "Brom", cooldown: null }),
      ],
    }),
    clock,
  );
  expect(d.cooldowns.Ayla.endsAt).toBe(NOW + 10_000);
  expect(d.cooldowns).not.toHaveProperty("Brom");
});

it("character_updated_replaces_by_name_and_reanchors", () => {
  const next = character({ name: "Ayla", level: 11, cooldown });
  let d = applyEvent(base(), event(11, { kind: "CharacterUpdated", character: next }, iso(0)), clock);
  expect(d.characters).toEqual([next]);
  expect(d.cooldowns.Ayla.endsAt).toBe(NOW + 30_000);
  expect(d.seq).toBe(11);

  const cleared = character({ name: "Ayla", cooldown: null });
  d = applyEvent(d, event(12, { kind: "CharacterUpdated", character: cleared }, iso(0)), clock);
  expect(d.cooldowns).toEqual({});
});

it("same_expiry_keeps_the_anchor", () => {
  const first = applyEvent(
    base(),
    event(11, { kind: "CharacterUpdated", character: character({ name: "Ayla", cooldown }) }, iso(0)),
    clock,
  );
  const later = { local: NOW + 8_000, bot: NOW + 8_000 };
  const second = applyEvent(
    first,
    event(12, { kind: "CharacterUpdated", character: character({ name: "Ayla", hp: 1, cooldown }) }, iso(8_000)),
    later,
  );
  expect(second.cooldowns.Ayla).toBe(first.cooldowns.Ayla);
});

it("step_started_sets_the_step_and_records_activity", () => {
  const e = event(11, { kind: "StepStarted", character: "Ayla", step }, iso(0));
  const d = applyEvent(base(), e, clock);
  expect(d.characters[0].step).toEqual(step);
  expect(d.activity).toEqual([e]);
});

it("finished_steps_and_achievements_are_activity", () => {
  const finished = event(
    11,
    { kind: "StepFinished", character: "Ayla", step, ok: false, error_code: 497, message: "full" },
    iso(0),
  );
  const earned = event(12, { kind: "AchievementEarned", code: "x", points: 1 }, iso(1));
  const d = applyEvent(applyEvent(base(), finished, clock), earned, clock);
  expect(d.activity).toEqual([finished, earned]);
});

it("account_plan_and_health_updates_replace", () => {
  const { account, planner, health } = snapshot();
  const a = { ...account, bank_gold: 99 };
  const p = { ...planner, plan_ms: 42 };
  const h = { ...health, latency_ms: 7 };
  let d = applyEvent(base(), event(11, { kind: "AccountUpdated", account: a }), clock);
  d = applyEvent(d, event(12, { kind: "PlanUpdated", planner: p }), clock);
  d = applyEvent(d, event(13, { kind: "HealthUpdated", health: h }), clock);
  const c = { pins: [{ character: "Ayla", achievement: "hunter", objective: 0 }], skips: [], paused: ["Ayla"] };
  d = applyEvent(d, event(14, { kind: "ControlChanged", control: c }), clock);
  expect(d.account).toEqual(a);
  expect(d.planner).toEqual(p);
  expect(d.health).toEqual(h);
  expect(d.control).toEqual(c);
  expect(d.activity).toEqual([]);
});

it("logs_are_not_kept", () => {
  const before = base();
  const d = applyEvent(before, event(11, { kind: "Log", character: "Ayla", line: "oi" }, iso(0)), clock);
  expect(d.activity).toBe(before.activity);
  expect(d.characters).toBe(before.characters);
  expect(d.seq).toBe(11);
});

it("unknown_character_is_ignored", () => {
  const before = base();
  const ghost = character({ name: "Ghost", cooldown });
  const d = applyEvent(before, event(11, { kind: "CharacterUpdated", character: ghost }, iso(0)), clock);
  expect(d.characters).toBe(before.characters);
  expect(d.cooldowns).toBe(before.cooldowns);
});

it("activity_is_pruned_by_age_and_capped", () => {
  const started = (seq: number, at: string) => event(seq, { kind: "StepStarted", character: "Ayla", step }, at);
  let d = applyEvent(base(), started(11, iso(0)), clock);
  const later = { local: NOW, bot: NOW + ACTIVITY_RETENTION_MS + 1 };
  d = applyEvent(d, started(12, iso(ACTIVITY_RETENTION_MS)), later);
  expect(d.activity.map((e) => e.seq)).toEqual([12]);

  const many = Array.from({ length: ACTIVITY_CAP + 3 }, (_, i) => started(i, iso(0)));
  const full = fromSnapshot(snapshot({ recent_events: many }), clock);
  expect(full.activity).toHaveLength(ACTIVITY_CAP);
  expect(full.activity[0].seq).toBe(3);
  const one = applyEvent(full, started(99_999, iso(0)), clock);
  expect(one.activity).toHaveLength(ACTIVITY_CAP);
  expect(one.activity[0].seq).toBe(4);
  expect(one.activity.at(-1)?.seq).toBe(99_999);
});

it("control_changed_replaces_control_state", () => {
  const control = { pins: [{ character: "Ayla", achievement: "a", objective: 0 }], skips: [], paused: ["Ayla"] };
  const d = applyEvent(base(), event(11, { kind: "ControlChanged", control }, iso(0)), clock);
  expect(d.control).toEqual(control);
  expect(d.seq).toBe(11);
  expect(fromSnapshot(snapshot({ control }), clock).control).toEqual(control);
});

it("applying_a_command_answer_keeps_seq_and_loses_to_a_newer_control", () => {
  useBot.getState().reset();
  useBot.getState().onSnapshot(snapshot({ seq: 10 }), NOW);
  const before = useBot.getState().data!.control;
  const next = { pins: [], skips: [], paused: ["Ayla"] };
  useBot.getState().applyControl(next, before);
  expect(useBot.getState().data).toMatchObject({ seq: 10, control: next });
  useBot.getState().applyControl({ pins: [], skips: [], paused: [] }, before);
  expect(useBot.getState().data?.control).toBe(next);
});

it("fromSnapshot_retains_logs_steps_and_achievements_in_feed_beyond_75_minutes", () => {
  const fourHoursAgo = iso(-4 * 60 * 60_000);
  const oldLog = event(1, { kind: "Log", character: null, line: "bot iniciado" }, fourHoursAgo);
  const oldFinished = event(
    2,
    { kind: "StepFinished", character: "Ayla", step, ok: true, error_code: null, message: null },
    fourHoursAgo,
  );
  const recentStarted = event(3, { kind: "StepStarted", character: "Ayla", step }, iso(-10_000));
  const recentFinished = event(
    4,
    { kind: "StepFinished", character: "Ayla", step, ok: true, error_code: null, message: null },
    iso(-5_000),
  );
  const earned = event(5, { kind: "AchievementEarned", code: "first_blood", points: 1 }, iso(-1_000));

  const d = fromSnapshot(
    snapshot({
      seq: 5,
      recent_events: [oldLog, oldFinished, recentStarted, recentFinished, earned],
    }),
    clock,
  );

  // Feed retém Log, StepFinished e AchievementEarned sem corte de 75 min, omitindo StepStarted.
  expect(d.feed.map((e) => e.seq)).toEqual([1, 2, 4, 5]);
  // Activity continua com janela de 75 min e exclui Log.
  expect(d.activity.map((e) => e.seq)).toEqual([3, 4, 5]);
});

it("applyEvent_appends_live_log_to_feed_and_caps_at_FEED_CAP", () => {
  const before = base();
  const liveLog = event(11, { kind: "Log", character: "Ayla", line: "worker pronto" }, iso(0));
  const afterLog = applyEvent(before, liveLog, clock);
  expect(afterLog.feed).toEqual([liveLog]);
  expect(afterLog.activity).toBe(before.activity);

  // Eventos fora do feed não trocam a referência do array.
  const started = event(12, { kind: "StepStarted", character: "Ayla", step }, iso(1_000));
  const afterStart = applyEvent(afterLog, started, clock);
  expect(afterStart.feed).toBe(afterLog.feed);

  // Teto FEED_CAP vale no snapshot e em eventos vivos.
  const many = Array.from({ length: FEED_CAP + 3 }, (_, i) =>
    event(i, { kind: "Log", character: null, line: `l${i}` }, iso(0)),
  );
  const full = fromSnapshot(snapshot({ recent_events: many }), clock);
  expect(full.feed).toHaveLength(FEED_CAP);
  expect(full.feed[0].seq).toBe(3);

  const oneMore = applyEvent(full, event(999_999, { kind: "Log", character: null, line: "fim" }, iso(1_000)), clock);
  expect(oneMore.feed).toHaveLength(FEED_CAP);
  expect(oneMore.feed[0].seq).toBe(4);
  expect(oneMore.feed.at(-1)?.seq).toBe(999_999);
});

const cd = (expires_at: string) => ({ expires_at, total_seconds: 10, reason: "x" });
const forest = { skin: "forest_1", content: { kind: "monster", code: "chicken" } };
const spawn = { skin: "spawn", content: null };

it("a_new_step_waits_for_its_own_countdown", () => {
  const before = fromSnapshot(snapshot({ characters: [character({ cooldown: cd("a"), tile: forest })] }), clock);
  const started = applyEvent(before, event(2, { kind: "StepStarted", character: "Ayla", step }), clock);
  expect(started.awaitingCooldown.Ayla).toBe(true);
  // posição nova com a contagem antiga não libera
  const old = character({ cooldown: cd("a"), tile: spawn, step });
  const moved = applyEvent(started, event(3, { kind: "CharacterUpdated", character: old }), clock);
  expect(moved.awaitingCooldown.Ayla).toBe(true);
  const fresh = character({ cooldown: cd("b"), tile: spawn, step });
  const counted = applyEvent(moved, event(4, { kind: "CharacterUpdated", character: fresh }), clock);
  expect(counted.awaitingCooldown.Ayla).toBeUndefined();
  expect(counted.stepTile.Ayla).toEqual(forest);
});

it("a_snapshot_starts_with_no_pending_step_and_no_remembered_tile", () => {
  const d = fromSnapshot(snapshot(), clock);
  expect([d.awaitingCooldown, d.stepTile]).toEqual([{}, {}]);
});
