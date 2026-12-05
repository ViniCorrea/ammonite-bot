import { emptyEconomy } from "@/lib/economy";
// Dados inventados e tipados, para os testes e para o modo demo (só em desenvolvimento).
import type { CharacterView } from "@/protocol/CharacterView";
import type { DecisionView } from "@/protocol/DecisionView";
import type { Event } from "@/protocol/Event";
import type { EventPayload } from "@/protocol/EventPayload";
import type { GoalView } from "@/protocol/GoalView";
import type { HealthSample } from "@/protocol/HealthSample";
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
    skin: "",
    layer: "overworld",
    tile: null,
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
    bot: { state: "running", since: "2026-11-29T12:00:00Z", ended: null },
    economy: emptyEconomy(),
    recent_events: [],
    ...over,
  };
}

export function event(seq: number, payload: EventPayload, at = "2026-11-29T12:00:00Z"): Event {
  return { seq, at, payload };
}

const tileOf = (skin: string, kind?: string, code?: string) => ({
  skin,
  content: kind && code ? { kind, code } : null,
});

/** Tiles de verdade do jogo, usados pelas cenas do modo demo. */
export const demoTiles = {
  chicken: tileOf("forest_chicken1", "monster", "chicken"),
  ash: tileOf("forest_ashtree2", "resource", "ash_tree"),
  copper: tileOf("forest_copperore1", "resource", "copper_rocks"),
  bank: tileOf("forest_bank1", "bank", "bank"),
  forest: tileOf("forest_3"),
};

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
  item: null,
  flow: null,
});

type Cycle = [StepKind, string, string, number][];
type StepFailure = { code: number; message: string };

// Um ciclo de passos [tipo, frase, decisão, segundos] repetido de `from` a `to` (ms epoch).
// Passos cujo índice está em `failures` falham. Devolve o último passo iniciado, que fica em aberto.
function history(name: string, cycle: Cycle, from: number, to: number, failures: Record<number, StepFailure> = {}) {
  const events: Omit<Event, "seq">[] = [];
  let step: StepInfo | null = null;
  let at = from;
  for (let i = 0; at < to; i++) {
    const [kind, label, decision, seconds] = cycle[i % cycle.length];
    step = stepInfo(i + 1, kind, label, decision);
    events.push({ at: iso(at), payload: { kind: "StepStarted", character: name, step } });
    const end = at + seconds * 1000;
    if (end >= to) break;
    const failure = failures[i];
    const ok = failure === undefined;
    events.push({
      at: iso(end),
      payload: {
        kind: "StepFinished",
        character: name,
        step,
        ok,
        error_code: ok ? null : failure.code,
        message: ok ? null : failure.message,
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

  const ayla = history("Ayla", fight, start, now, { 20: { code: 497, message: "inventory is full" } });
  const brom = history("Brom", train, start, now, { 78: { code: 499, message: "character in cooldown" } });
  const cleo = history("Cleo", gather, start, now);
  // Os dois que dormem param antes de agora.
  const dara = history("Dara", gather, start, now - 20 * minute);
  const edric = history("Edric", fight, start, now - 5 * minute, {
    40: { code: 497, message: "inventory is full" },
    100: { code: 499, message: "character in cooldown" },
    125: { code: 500, message: "upstream gateway timeout" },
    127: { code: 499, message: "character in cooldown" },
    134: { code: 500, message: "upstream gateway timeout" },
  });

  const earned: Omit<Event, "seq"> = {
    at: iso(now - 25 * minute),
    payload: { kind: "AchievementEarned", code: "first_blood", points: 1 },
  };
  const logs: Omit<Event, "seq">[] = [
    {
      at: iso(now - 34 * minute),
      payload: {
        kind: "Log",
        character: null,
        line: "planejador: geração #6 recalculada em 38 ms (0,19 pts/h previstos)",
      },
    },
    {
      at: iso(now - 24 * minute),
      payload: {
        kind: "Log",
        character: "Edric",
        line: "supervisor: Edric reiniciado após erro 499 (2/5 na última hora)",
      },
    },
    {
      at: iso(now - 20 * minute),
      payload: {
        kind: "Log",
        character: "Dara",
        line: "supervisor: Dara entrou em repouso por ociosidade; próximo despertar em 29 min",
      },
    },
    {
      at: iso(now - 18 * minute),
      payload: {
        kind: "Log",
        character: "Brom",
        line: "forja: 12x copper_bar produzidas; weaponcrafting nível 14",
      },
    },
    {
      at: iso(now - 12 * minute),
      payload: {
        kind: "Log",
        character: null,
        line: "rate-limiter: balde action 390/3950, data 240/1580 na janela atual",
      },
    },
    {
      at: iso(now - 8 * minute),
      payload: {
        kind: "Log",
        character: "Cleo",
        line: "coleta: depósito no banco concluído (812/1000 copper_ore)",
      },
    },
    {
      at: iso(now - 5 * minute),
      payload: {
        kind: "Log",
        character: "Edric",
        line: "circuit-breaker aberto para Edric: 3 falhas consecutivas; reinício em 2 min",
      },
    },
  ];
  // PERF: um `Date.parse` por comparação; são poucas centenas de eventos e só no modo demo.
  const recent = [ayla, brom, cleo, dara, edric]
    .flatMap((h) => h.events)
    .concat(earned, logs)
    .sort((a, b) => Date.parse(a.at) - Date.parse(b.at))
    // `seq` com buracos, como no histórico do bot.
    .map((e, i) => ({ seq: (i + 1) * 3, ...e }));

  // 40 amostras a cada 90 s cobrindo os últimos 58,5 min até `now`.
  const sampleCount = 40;
  const sampleStepMs = 90_000;
  const samples: HealthSample[] = Array.from({ length: sampleCount }, (_, i) => {
    const t = now - (sampleCount - 1 - i) * sampleStepMs;
    const isLast = i === sampleCount - 1;
    // Pico de latência próximo ao disparo do circuit-breaker em Edric (cerca de 5–8 min atrás).
    const spike = i >= 33 && i <= 36 ? 95 - Math.abs(i - 34.5) * 20 : 0;
    const latency = isLast ? 142 : Math.round(124 + Math.sin(i * 0.45) * 22 + Math.cos(i * 0.9) * 11 + spike);
    const actionUsed = isLast ? 390 : Math.round(350 + Math.sin(i * 0.3) * 115 + i * 2.5);
    const dataUsed = isLast ? 240 : Math.round(210 + Math.cos(i * 0.25) * 65 + i * 1.4);
    return {
      at: iso(t),
      rate: [
        { bucket: "action", used: actionUsed, limit: 3_950 },
        { bucket: "data", used: dataUsed, limit: 1_580 },
      ],
      latency_ms: latency,
    };
  });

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
    bot: { state: "running", since: new Date(start).toISOString(), ended: null },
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
        skin: "men1",
        tile: demoTiles.chicken,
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
        skin: "men2",
        tile: demoTiles.forest,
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
        skin: "women1",
        tile: demoTiles.copper,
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
      character({ name: "Dara", role: "gatherer", level: 9, supervisor: sleeping("idle", 0, 9), skin: "women2", tile: demoTiles.forest }),
      character({ name: "Edric", role: "generalist", level: 11, hp: 35, supervisor: sleeping("failure", 3, 2), skin: "men3", tile: demoTiles.bank }),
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
      errors_by_code: [
        { code: 497, count: 2 },
        { code: 499, count: 3 },
        { code: 500, count: 2 },
      ],
      rate: [
        { bucket: "action", used: 390, limit: 3_950 },
        { bucket: "data", used: 240, limit: 1_580 },
      ],
      latency_ms: 142,
      samples,
      circuit_breaker_trips: [
        {
          at: iso(now - 5 * minute),
          character: "Edric",
          reason: "3 falhas consecutivas na etapa (500 upstream gateway timeout)",
        },
      ],
      circuit_breaker_total: 1,
    },
    recent_events: recent,
  });
}

/** Histórico inventado da tela de Decisões: uma caça no meio de uma cadeia longa, no fim. */
export function demoDecisions(now: number): DecisionView[] {
  const node = (depth: number, kind: string, label: string, have: number | null = null, need: number | null = null, active = false) => ({
    depth,
    kind,
    label,
    have,
    need,
    active,
    rate: kind === "achievement" ? 0.09 : null,
  });
  const option = (kind: string, target: string, score: number, chosen = false) => ({ kind, target, score, chosen });
  const chain = [
    node(0, "achievement", "highway_patrol"),
    node(1, "prereq_gear", "highwayman"),
    node(2, "gear", "iron_sword", 0, 1),
    node(3, "item", "iron_bar", 2, 6),
    node(4, "gather", "iron_ore (iron_rocks)", 10, 40),
    node(3, "item", "hard_leather", 0, 2),
    node(4, "hunt", "cowhide (cow)", 1, 4, true),
    node(4, "buy", "jasper_crystal", 0, 1),
    node(3, "hunt", "feather (chicken)", 2, 2),
  ];
  const options = [
    option("GearHunt", "cowhide (cow)", 0.5898, true),
    option("Achieve", "highwayman", 0.585),
    option("Fight", "cow", 0.58),
    option("AcceptTask", "", 0.57),
    option("EquipLoadout", "cow", 0.52),
    option("SellSurplus", "", 0.51),
    option("RoleTrain", "mining", 0.508),
    option("FulfillRequest", "6× copper_bar", 0.509),
    option("Gather", "copper_rocks", 0.5),
    option("Fight", "chicken", 0.5),
    option("Rest", "", 0.31),
    option("CancelStaleOrder", "", 0.44),
    option("Craft", "copper_dagger", 0.3),
    option("Withdraw", "4× ash_plank", 0.2),
    option("Deposit", "", 0),
  ];
  return Array.from({ length: 100 }, (_, i) => {
    const last = i === 99;
    const wait = !last && i % 23 === 7;
    const failed = i % 31 === 11;
    return {
      id: i + 1,
      tick: i + 1,
      at: new Date(now - (99 - i) * 25_000).toISOString(),
      label: wait ? "claim_taken" : "Kill cow",
      source: wait ? ("wait" as const) : ("contest" as const),
      options: wait ? [] : options,
      chain: wait ? [] : chain,
      hp: 148,
      max_hp: 200,
      bag_used: 40,
      bag_max: 100,
      x: 0,
      y: 1,
      outcome: last ? null : { ok: !failed && !wait, message: failed ? "Character is already at destination" : null },
    };
  });
}
