import { character } from "@/demo/fixtures";
import type { GoalDecision } from "@/protocol/GoalDecision";
import type { GoalView } from "@/protocol/GoalView";
import type { GoalWhy } from "@/protocol/GoalWhy";
import { nextSteps, whySentences } from "./why";

const why = (over: Partial<GoalWhy> = {}): GoalWhy => ({
  points_per_hour: 0.19,
  runner_up: null,
  decision: "best",
  sharers: 1,
  ...over,
});

const goal: GoalView = {
  achievement: "chicken_slayer",
  objective: 0,
  work: "Kill chicken",
  prerequisite: null,
  points: 1,
  done: 2359,
  total: 6000,
  eta_seconds: 3600,
  why: null,
  source: "auto",
};

const DECISIONS: [GoalDecision, RegExp, RegExp][] = [
  ["best", /Best option/, /Melhor opção/],
  ["kept", /Kept/, /Mantido/],
  ["switched", /Switched/, /Trocou/],
  ["slots_taken", /Better options/, /opções melhores/],
  ["pinned", /You pinned/, /Você fixou/],
];

it.each(DECISIONS)("why_%s_in_both_languages_with_and_without_extras", (decision, en, pt) => {
  const bare = why({ decision });
  expect(whySentences(bare, "en")).toHaveLength(1);
  expect(whySentences(bare, "en")[0]).toMatch(en);
  expect(whySentences(bare, "en")[0]).toContain("0.19 points/hour");
  expect(whySentences(bare, "pt-BR")[0]).toMatch(pt);
  expect(whySentences(bare, "pt-BR")[0]).toContain("0,19 pontos/hora");

  const full = why({ decision, sharers: 3, runner_up: { achievement: "copper_collector", points_per_hour: 0.09 } });
  expect(whySentences(full, "en").slice(1)).toEqual([
    "Next best: Copper collector (0.09 points/hour).",
    "Shared with 2 other characters.",
  ]);
  expect(whySentences(full, "pt-BR").slice(1)).toEqual([
    "Segunda opção: Copper collector (0,09 pontos/hora).",
    "Dividido com mais 2 personagens.",
  ]);
});

it("a_rate_without_estimate_is_never_shown_as_a_number", () => {
  for (const bad of [0, NaN, Infinity]) {
    const [first] = whySentences(why({ points_per_hour: bad }), "en");
    expect(first).toContain("no estimate");
    expect(first).not.toMatch(/NaN|Infinity|\d/);
  }
  expect(whySentences(null, "en")).toEqual([]);
  expect(whySentences(why({ sharers: 2 }), "en")[1]).toBe("Shared with 1 other character.");
});

const step = { tick: 1, kind: "fight" as const, label: "Fight", decision: "Fight", item: null, flow: null };

it("next_steps_states_current_step_and_remaining_work", () => {
  const c = character({ goal, step });
  expect(nextSteps(c, "en")).toEqual([
    "Now: Fight",
    "3,641 remaining: Kill chicken",
    "Rests when HP is low.",
    "Time left: ~1h 0m",
  ]);
  expect(nextSteps(c, "pt-BR")).toEqual([
    "Agora: Lutar",
    "Faltam 3.641: Derrotar chicken",
    "Descansa quando o HP estiver baixo.",
    "Tempo restante: ~1 h 0 min",
  ]);
});

it("next_steps_invents_nothing", () => {
  expect(nextSteps(character(), "en")).toEqual(["Choosing the next step…"]);
  const stopped = character({
    step,
    supervisor: { state: "paused", restarts_last_hour: 0, next_restart_at: null, reason: null },
    goal: { ...goal, work: "Craft iron_sword", total: 0, eta_seconds: null },
  });
  expect(nextSteps(stopped, "en")).toEqual(["No current step"]);
  const blocked = character({
    goal: { ...goal, prerequisite: "Ayla to level 15", eta_seconds: null },
  });
  expect(nextSteps(blocked, "en")).toEqual([
    "Choosing the next step…",
    "First: Reach level 15",
    "3,641 remaining: Kill chicken",
    "Rests when HP is low.",
  ]);
});
