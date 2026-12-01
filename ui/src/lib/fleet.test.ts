import { character } from "@/demo/fixtures";
import type { GoalView } from "@/protocol/GoalView";
import type { SupervisorView } from "@/protocol/SupervisorView";
import { characterStatus, fleetHealth, goalSummary, spendTone, totalGold } from "./fleet";

// O relógio do bot 3 min à frente do local: as contagens têm de usar o do bot.
const LOCAL = Date.parse("2026-11-29T12:00:00Z");
const BOT = LOCAL + 3 * 60_000;
const at = (ms: number) => new Date(ms).toISOString();

const sup = (over: Partial<SupervisorView>): SupervisorView => ({
  state: "running",
  restarts_last_hour: 0,
  next_restart_at: null,
  reason: null,
  ...over,
});
const status = (s: Partial<SupervisorView>, loaded = true) =>
  characterStatus(character({ loaded, supervisor: sup(s) }), BOT);

it("character_status_labels", () => {
  expect(status({}, false)).toEqual({ label: "Starting…", tone: "neutral" });
  expect(status({})).toEqual({ label: "Running", tone: "good" });
  expect(status({ state: "sleeping", reason: "idle", next_restart_at: at(BOT + 9 * 60_000) })).toEqual({
    label: "Idle · back in 9m",
    tone: "neutral",
  });
  expect(status({ state: "sleeping", reason: "failure", next_restart_at: at(BOT + 2 * 60_000) })).toEqual({
    label: "Restarting in 2m",
    tone: "warning",
  });
  expect(status({ state: "sleeping", reason: "restart_cap", next_restart_at: at(BOT + 28 * 60_000) })).toEqual({
    label: "Too many restarts · back in 28m",
    tone: "serious",
  });
  expect(status({ state: "given_up", reason: "not_found" })).toEqual({ label: "Character not found", tone: "critical" });
  expect(status({ state: "given_up", reason: null })).toEqual({ label: "Stopped", tone: "critical" });
  expect(status({ state: "finished" })).toEqual({ label: "Finished", tone: "neutral" });
  expect(status({ state: "paused" })).toEqual({ label: "Paused", tone: "neutral" });
});

it("a_restart_time_already_past_on_the_bot_clock_reads_now", () => {
  // No relógio local ainda faltariam 2 min; no do bot já passou 1.
  const r = status({ state: "sleeping", reason: "failure", next_restart_at: at(BOT - 60_000) });
  expect(r.label).toBe("Restarting now");
  expect(r.tone).toBe("warning");
});

it("a_sleeping_character_without_a_wake_time_has_no_countdown", () => {
  expect(status({ state: "sleeping", reason: "idle" }).label).toBe("Idle");
  expect(status({ state: "sleeping", reason: "failure", next_restart_at: "garbage" }).label).toBe("Restarting");
});

const goal = (over: Partial<GoalView>): GoalView => ({
  achievement: "art_of_teleportation",
  objective: 0,
  work: "Kill chicken",
  prerequisite: null,
  points: 1,
  done: 0,
  total: 100,
  eta_seconds: null,
  why: null,
  source: "auto",
  ...over,
});

it("goal_with_a_prerequisite_has_no_progress_value", () => {
  const c = character({
    name: "Vang",
    goal: goal({ prerequisite: "Vang to level 16", done: 0, total: 50, eta_seconds: 765 }),
  });
  expect(goalSummary(c)).toEqual({
    headline: "Reach level 16",
    sub: "unblocks Art of teleportation",
    progress: null,
    progressLabel: null,
    eta: "~12m",
  });
});

it("plain_goal_shows_done_over_total", () => {
  const c = character({ goal: goal({ work: "Gather copper_ore", done: 2_359, total: 6_000, eta_seconds: 71_436 }) });
  expect(goalSummary(c)).toEqual({
    headline: "Gather copper ore",
    sub: "Art of teleportation",
    progress: 2_359 / 6_000,
    progressLabel: "2,359 / 6,000",
    eta: "~19h 50m",
  });
});

it("goal_with_zero_total_has_no_progress", () => {
  const s = goalSummary(character({ goal: goal({ done: 0, total: 0 }) }));
  expect(s.progress).toBeNull();
  expect(s.progressLabel).toBeNull();
  expect(s.eta).toBe("no estimate");
});

it("progress_never_leaves_zero_to_one", () => {
  expect(goalSummary(character({ goal: goal({ done: 150, total: 100 }) })).progress).toBe(1);
});

it("no_goal", () => {
  expect(goalSummary(character({ goal: null }))).toEqual({
    headline: "No goal assigned",
    sub: null,
    progress: null,
    progressLabel: null,
    eta: "no estimate",
  });
});

it("fleet_health_counts_every_state", () => {
  const cs = [
    character({ supervisor: sup({ restarts_last_hour: 1 }) }),
    character({ loaded: false }),
    character({ supervisor: sup({ state: "sleeping", reason: "idle" }) }),
    character({ supervisor: sup({ state: "paused" }) }),
    character({ supervisor: sup({ state: "sleeping", reason: "failure", restarts_last_hour: 3 }) }),
    character({ supervisor: sup({ state: "sleeping", reason: "restart_cap", restarts_last_hour: 5 }) }),
    character({ supervisor: sup({ state: "given_up", reason: "not_found" }) }),
    character({ supervisor: sup({ state: "finished" }) }),
  ];
  expect(fleetHealth(cs)).toEqual({ running: 2, waiting: 1, paused: 1, restarting: 2, stopped: 2, restartsLastHour: 9 });
});

it("total_gold_is_unknown_until_a_character_loads", () => {
  expect(totalGold([character({ loaded: false, gold: 0 })], 500)).toBeNull();
  expect(totalGold([character({ gold: 40 }), character({ loaded: false, gold: 999 })], 500)).toBe(540);
});

it("spend_tone_thresholds", () => {
  expect(spendTone(10, 0)).toBe("neutral");
  expect(spendTone(10, -1)).toBe("neutral");
  expect(spendTone(0, 200)).toBe("good");
  expect(spendTone(159, 200)).toBe("good");
  expect(spendTone(160, 200)).toBe("warning");
  expect(spendTone(199, 200)).toBe("warning");
  expect(spendTone(200, 200)).toBe("critical");
  expect(spendTone(260, 200)).toBe("critical");
});

it("character_status_and_goal_summary_translate_to_portuguese", () => {
  expect(characterStatus(character({ supervisor: sup({ state: "sleeping", reason: "failure", next_restart_at: at(BOT + 2 * 60_000) }) }), BOT, "pt-BR")).toEqual({
    label: "Reiniciando em 2 min",
    tone: "warning",
  });
  expect(characterStatus(character({ supervisor: sup({ state: "paused" }) }), BOT, "pt-BR")).toEqual({
    label: "Pausado",
    tone: "neutral",
  });
  const c = character({
    name: "Vang",
    goal: goal({ work: "Gather copper_ore at copper_rocks", done: 2_359, total: 6_000, eta_seconds: 71_436 }),
  });
  expect(goalSummary(c, "pt-BR")).toEqual({
    headline: "Coletar copper ore em copper rocks",
    sub: "Art of teleportation",
    progress: 2_359 / 6_000,
    progressLabel: "2.359 / 6.000",
    eta: "~19 h 50 min",
  });
  expect(goalSummary(character({ goal: null }), "pt-BR")).toMatchObject({
    headline: "Sem objetivo definido",
    eta: "sem estimativa",
  });
});

it("a_stopped_bot_outranks_whatever_the_supervisor_last_said", () => {
  for (const state of ["running", "sleeping", "paused", "given_up", "finished"] as const) {
    const c = character({ supervisor: { state, restarts_last_hour: 0, next_restart_at: null, reason: null } });
    expect(characterStatus(c, 0, "en", "stopped")).toEqual({ label: "Stopped", tone: "neutral" });
  }
  expect(characterStatus(character(), 0, "en", "stopping").label).toBe("Running");
});
