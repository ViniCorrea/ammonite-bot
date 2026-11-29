// Dados inventados e tipados, para os testes e para o modo demo (só em desenvolvimento).
import type { CharacterView } from "@/protocol/CharacterView";
import type { Event } from "@/protocol/Event";
import type { EventPayload } from "@/protocol/EventPayload";
import type { GoalView } from "@/protocol/GoalView";
import type { ObjectiveView } from "@/protocol/ObjectiveView";
import type { RankedView } from "@/protocol/RankedView";
import type { Snapshot } from "@/protocol/Snapshot";
import type { StepInfo } from "@/protocol/StepInfo";
import type { StepKind } from "@/protocol/StepKind";

export function character(over: Partial<CharacterView> = {}): CharacterView {
  return {
    name: "Ayla",
    role: "generalist",
    loaded: true,
    level: 10,
    hp: 200,
    max_hp: 200,
    x: 0,
    y: 0,
    gold: 100,
    inventory_used: 10,
    inventory_max: 100,
    skills: [],
    equipment: [],
    cooldown: null,
    supervisor: { state: "running", restarts_last_hour: 0, next_restart_at: null, reason: null },
    goal: null,
    step: null,
    stuck: null,
    ...over,
  };
}

export function snapshot(over: Partial<Snapshot> = {}): Snapshot {
  return {
    seq: 1,
    account: {
      account: "demo",
      points_earned: 3,
      points_total: 210,
      points_today: 2,
      bank_gold: 1000,
      spent_today: 0,
      daily_cap: 200,
      tick: 1,
    },
    characters: [character()],
    planner: {
      ranked: [],
      plan_ms: 5,
      generation: 1,
      next_refresh_tick: 50,
      planned_points_per_hour: 0,
      trend: [],
    },
    health: {
      errors_by_code: [],
      rate: [],
      latency_ms: null,
      samples: [],
      circuit_breaker_trips: [],
      circuit_breaker_total: 0,
    },
    control: { pins: [], skips: [], paused: [] },
    recent_events: [],
    ...over,
  };
}

export function event(seq: number, payload: EventPayload, at = "2026-11-29T12:00:00Z"): Event {
  return { seq, at, payload };
}

const iso = (ms: number) => new Date(ms).toISOString();

function goal(over: Partial<GoalView>): GoalView {
  return {
    achievement: "chicken_slayer",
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
  };
}

function ranked(
  code: string,
  points: number,
  pointsPerHour: number,
  assigned: string[],
  blocked: string | null = null,
  objectives: ObjectiveView[] = [],
): RankedView {
  return { code, points, points_per_hour: pointsPerHour, eta_seconds: null, assigned_to: assigned, pinned_by: [], blocked, objectives };
}

function objective(work: string, remaining: number, total: number, over: Partial<ObjectiveView> = {}): ObjectiveView {
  return {
    index: 0,
    remaining,
    total,
    work,
    prerequisite: null,
    eta_seconds: null,
    executors: ["Ayla", "Brom", "Cleo", "Dara", "Edric"],
    blocked: null,
    ...over,
  };
}

const stepInfo = (tick: number, kind: StepKind, label: string, decision: string): StepInfo => ({
  tick,
  kind,
  label,
  decision,
});

type Cycle = [StepKind, string, string, number][];

// Um ciclo de passos [tipo, frase, decisão, segundos] repetido de `from` a `to` (ms epoch).
// O passo de índice `failAt` falha. Devolve o último passo iniciado, que fica em aberto.
function history(name: string, cycle: Cycle, from: number, to: number, failAt = -1) {
  const events: Omit<Event, "seq">[] = [];
  let step: StepInfo | null = null;
  let at = from;
  for (let i = 0; at < to; i++) {
    const [kind, label, decision, seconds] = cycle[i % cycle.length];
    step = stepInfo(i + 1, kind, label, decision);
    events.push({ at: iso(at), payload: { kind: "StepStarted", character: name, step } });
    const end = at + seconds * 1000;
    if (end >= to) break;
    const ok = i !== failAt;
    events.push({
      at: iso(end),
      payload: {
        kind: "StepFinished",
        character: name,
        step,
        ok,
        error_code: ok ? null : 497,
        message: ok ? null : "inventory is full",
      },
    });
    at = end + 2_000;
  }
  return { events, step };
}

/** Conta inventada com um personagem em cada situação que a tela Fleet precisa mostrar. */
export function demoSnapshot(now: number): Snapshot {
  const minute = 60_000;
  const start = now - 60 * minute;
  const fight: Cycle = [
    ["fight", "Fight", "Fight", 40],
    ["rest", "Rest", "Rest", 15],
    ["fight", "Fight", "Fight", 40],
    ["move", "Move to (4, 1)", "Deposit", 10],
    ["bank", "Deposit all", "Deposit", 5],
  ];
  const train: Cycle = [
    ["gather", "Gather", "Train", 30],
    ["craft", "Craft copper_bar", "Train", 25],
    ["bank", "Deposit all", "Deposit", 5],
  ];
  const gather: Cycle = [
    ["gather", "Gather", "Gather", 35],
    ["gather", "Gather", "Gather", 35],
    ["move", "Move to (4, 1)", "Deposit", 10],
    ["bank", "Deposit all", "Deposit", 5],
  ];

  const ayla = history("Ayla", fight, start, now, 20);
  const brom = history("Brom", train, start, now);
  const cleo = history("Cleo", gather, start, now);
  // Os dois que dormem param antes de agora.
  const dara = history("Dara", gather, start, now - 20 * minute);
  const edric = history("Edric", fight, start, now - 5 * minute, 12);

  const earned: Omit<Event, "seq"> = {
    at: iso(now - 25 * minute),
    payload: { kind: "AchievementEarned", code: "first_blood", points: 1 },
  };
  // PERF: um `Date.parse` por comparação; são poucas centenas de eventos e só no modo demo.
  const recent = [ayla, brom, cleo, dara, edric]
    .flatMap((h) => h.events)
    .concat(earned)
    .sort((a, b) => Date.parse(a.at) - Date.parse(b.at))
    // `seq` com buracos, como no histórico do bot.
    .map((e, i) => ({ seq: (i + 1) * 3, ...e }));

  const cooldown = (left: number, total: number, reason: string) => ({
    expires_at: iso(now + left * 1000),
    total_seconds: total,
    reason,
  });
  const sleeping = (reason: "idle" | "failure", restarts: number, wakeInMinutes: number) => ({
    state: "sleeping" as const,
    restarts_last_hour: restarts,
    next_restart_at: iso(now + wakeInMinutes * minute),
    reason,
  });

  return snapshot({
    seq: recent.length * 3 + 1,
    account: {
      account: "demo",
      points_earned: 12,
      points_total: 210,
      points_today: 2,
      bank_gold: 12_480,
      spent_today: 60,
      daily_cap: 200,
      tick: 1_240,
    },
    characters: [
      character({
        name: "Ayla",
        role: "fighter",
        level: 18,
        hp: 310,
        max_hp: 420,
        gold: 940,
        cooldown: cooldown(22, 40, "fight"),
        goal: goal({ done: 2_359, total: 6_000, eta_seconds: 71_436 }),
        step: ayla.step,
      }),
      character({
        name: "Brom",
        role: "crafter",
        level: 14,
        gold: 215,
        inventory_used: 64,
        cooldown: cooldown(9, 25, "crafting"),
        goal: goal({
          achievement: "master_smith",
          work: "Craft iron_sword",
          prerequisite: "Brom weaponcrafting to level 15",
          points: 3,
          total: 50,
          eta_seconds: 630_703,
        }),
        step: brom.step,
      }),
      character({
        name: "Cleo",
        role: "miner",
        level: 16,
        gold: 1_320,
        inventory_used: 88,
        cooldown: cooldown(31, 35, "gathering"),
        goal: goal({
          achievement: "copper_collector",
          work: "Gather copper_ore at copper_rocks",
          points: 2,
          done: 812,
          total: 1_000,
          eta_seconds: 765,
        }),
        step: cleo.step,
      }),
      character({ name: "Dara", role: "gatherer", level: 9, supervisor: sleeping("idle", 0, 9) }),
      character({ name: "Edric", role: "generalist", level: 11, hp: 35, supervisor: sleeping("failure", 3, 2) }),
    ],
    planner: {
      // Só o necessário para a Fleet saber que já existe um plano; a tela Planner vem depois.
      ranked: [
        ranked("chicken_slayer", 1, 0.1, ["Ayla"], null, [objective("Kill chicken", 3_641, 6_000, { eta_seconds: 71_436 })]),
        ranked("copper_collector", 2, 0.09, ["Cleo"], null, [
          objective("Gather copper_ore at copper_rocks", 188, 1_000, { eta_seconds: 765 }),
        ]),
        ranked("master_smith", 3, 0.0, ["Brom"], "Brom weaponcrafting to level 15", [
          objective("Craft iron_sword", 50, 50, { prerequisite: "Brom weaponcrafting to level 15", eta_seconds: 630_703 }),
        ]),
        // Sem pré-requisito precificado: serve para ver a recusa no modo demo.
        ranked("dragon_slayer", 5, 0.0, [], "no one can beat red_dragon", [
          objective("Kill red_dragon", 10, 10, { executors: [], blocked: "no one can beat red_dragon" }),
        ]),
      ],
      plan_ms: 38,
      generation: 6,
      next_refresh_tick: 1_300,
      planned_points_per_hour: 0.19,
      trend: [0.08, 0.11, 0.1, 0.14, 0.17, 0.19],
    },
    health: {
      errors_by_code: [{ code: 497, count: 2 }],
      rate: [
        { bucket: "action", used: 390, limit: 3_950 },
        { bucket: "data", used: 240, limit: 1_580 },
      ],
      latency_ms: 142,
      samples: [],
      circuit_breaker_trips: [],
      circuit_breaker_total: 0,
    },
    recent_events: recent,
  });
}
