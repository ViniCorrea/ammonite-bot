// Comandos do modo demo: mudam a loja em memória como o bot mudaria, publicando os mesmos
// eventos, para dar para testar cada controle e o "Desfazer" sem um bot de verdade.
import type { CommandApi } from "@/connection/commands";
import type { CommandResult } from "@/protocol/CommandResult";
import type { ControlState } from "@/protocol/ControlState";
import type { EventPayload } from "@/protocol/EventPayload";
import { useBot } from "@/state/store";

const LATENCY_MS = 350;
const HOUR_MS = 3_600_000;

function publish(payload: EventPayload) {
  const bot = useBot.getState();
  if (!bot.data) return;
  bot.onEvent({ seq: bot.data.seq + 1, at: new Date().toISOString(), payload }, Date.now());
}

const current = (): ControlState => useBot.getState().data?.control ?? { pins: [], skips: [], paused: [] };
const accepted = (): CommandResult => ({ ok: true, error: null, control: current() });
const refused = (code: string, message: string): CommandResult => ({ ok: false, error: { code, message }, control: current() });

// PERF: percorre personagens e ranking inteiros a cada comando; são poucos itens inventados.
function apply(control: ControlState) {
  publish({ kind: "ControlChanged", control });
  const data = useBot.getState().data;
  if (!data) return;
  for (const c of data.characters) {
    const paused = control.paused.includes(c.name);
    const pinned = control.pins.some((p) => p.character === c.name && p.achievement === c.goal?.achievement);
    const state = paused ? "paused" : c.supervisor.state === "paused" ? "running" : c.supervisor.state;
    const goal = c.goal && { ...c.goal, source: pinned ? ("pinned" as const) : ("auto" as const) };
    publish({ kind: "CharacterUpdated", character: { ...c, goal, supervisor: { ...c.supervisor, state } } });
  }
  const ranked = data.planner.ranked.map((r) => ({
    ...r,
    pinned_by: control.pins.filter((p) => p.achievement === r.code).map((p) => p.character),
  }));
  publish({ kind: "PlanUpdated", planner: { ...data.planner, ranked, generation: data.planner.generation + 1 } });
}

// Partida e parada do modo demo: passam pelo estado intermediário, como o bot.
function demoBot(command: "start" | "stop"): CommandResult {
  const state = useBot.getState().data?.bot.state;
  if (command === "start" && state !== "stopped") return refused("already_running", "o bot já está rodando");
  if (command === "stop" && state !== "running") return refused("not_running", "o bot já está parado");
  const set = (next: "starting" | "running" | "stopping" | "stopped") =>
    publish({ kind: "BotChanged", bot: { state: next, since: new Date().toISOString(), ended: null } });
  set(command === "start" ? "starting" : "stopping");
  setTimeout(() => set(command === "start" ? "running" : "stopped"), LATENCY_MS * 4);
  return accepted();
}

export function createDemoCommandApi(): CommandApi {
  const run = async (character: string | null, change: () => CommandResult) => {
    await new Promise((r) => setTimeout(r, LATENCY_MS));
    if (character !== null && !useBot.getState().data?.characters.some((c) => c.name === character)) {
      return refused("unknown_character", `personagem '${character}' desconhecido`);
    }
    return change();
  };
  const commit = (next: Partial<ControlState>) => {
    apply({ ...current(), ...next });
    return accepted();
  };
  const setPaused = (character: string, on: boolean) =>
    run(character, () => {
      const others = current().paused.filter((c) => c !== character);
      return commit({ paused: on ? [...others, character] : others });
    });
  const otherPins = (character: string) => current().pins.filter((p) => p.character !== character);

  return {
    pin: ({ character, achievement, objective }) =>
      run(character, () => {
        const ach = useBot.getState().data?.planner.ranked.find((r) => r.code === achievement);
        if (!ach) return refused("unknown_achievement", `conquista '${achievement}' não encontrada no catálogo`);
        const index = objective ?? ach.objectives[0]?.index ?? 0;
        const target = ach.objectives.find((o) => o.index === index);
        if (!target) return refused("unknown_objective", `objetivo #${index} não existe em '${achievement}'`);
        if (target.blocked !== null) return refused("hard_blocked", `'${achievement}' #${index}: ${target.blocked}`);
        return commit({
          pins: [...otherPins(character), { character, achievement, objective: index }],
          skips: current().skips.filter(
            (s) => !(s.character === character && s.achievement === achievement && s.objective === index),
          ),
        });
      }),
    unpin: ({ character }) => run(character, () => commit({ pins: otherPins(character) })),
    skip: ({ character, achievement, objective, duration }) =>
      run(character, () => {
        const target = (s: { character: string; achievement: string; objective: number }) =>
          s.character === character && s.achievement === achievement && s.objective === objective;
        const expires_at = duration === "one_hour" ? new Date(Date.now() + HOUR_MS).toISOString() : null;
        return commit({
          skips: [...current().skips.filter((s) => !target(s)), { character, achievement, objective, duration, expires_at }],
          pins: current().pins.filter((p) => !target(p)),
        });
      }),
    unskip: ({ character, achievement, objective }) =>
      run(character, () =>
        commit({
          skips: current().skips.filter(
            (s) => !(s.character === character && s.achievement === achievement && s.objective === objective),
          ),
        }),
      ),
    pause: (character) => setPaused(character, true),
    resume: (character) => setPaused(character, false),
    auto: (character) =>
      run(character, () =>
        commit({ pins: otherPins(character), skips: current().skips.filter((s) => s.character !== character) }),
      ),
    replan: () => run(null, () => commit({})),
    start: () => run(null, () => demoBot("start")),
    stop: () => run(null, () => demoBot("stop")),
  };
}
