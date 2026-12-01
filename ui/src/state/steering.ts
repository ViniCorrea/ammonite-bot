// Envio dos comandos de direção: guarda de conexão, trava contra clique duplo, convergência do
// `ControlState` e aviso com "Desfazer" (o comando inverso, tirado do estado anterior).
import { create } from "zustand";
import { CommandError, createCommandApi, type CommandApi } from "@/connection/commands";
import type { Profile } from "@/connection/profiles";
import { messages } from "@/i18n/messages";
import type { CommandResult } from "@/protocol/CommandResult";
import type { ControlState } from "@/protocol/ControlState";
import type { SkipDuration } from "@/protocol/SkipDuration";
import { activeProfile, useSettings } from "./settings";
import { useBot } from "./store";
import { useToasts } from "./toasts";

export type SteeringCommand =
  | { type: "pin"; character: string; achievement: string; objective: number | null }
  | { type: "unpin"; character: string }
  | { type: "skip"; character: string; achievement: string; objective: number; duration: SkipDuration }
  | { type: "unskip"; character: string; achievement: string; objective: number }
  | { type: "pause" | "resume" | "auto"; character: string }
  | { type: "replan" }
  | { type: "start" }
  | { type: "stop" };

/**
 * Chave de "em andamento". Pausar/retomar e fixar/desafixar são o mesmo botão em dois estados,
 * então dividem a chave; pulos são por alvo.
 */
export function commandKey(cmd: SteeringCommand): string {
  switch (cmd.type) {
    case "replan":
      return "replan";
    // Mesmo botão em dois estados: um clique em andamento segura o outro.
    case "start":
    case "stop":
      return "bot";
    case "pause":
    case "resume":
      return `pause:${cmd.character}`;
    case "pin":
    case "unpin":
      return `pin:${cmd.character}`;
    case "skip":
    case "unskip":
      return `skip:${cmd.character}:${cmd.achievement}:${cmd.objective}`;
    case "auto":
      return `auto:${cmd.character}`;
  }
}

/**
 * Comandos que devolvem o controle ao que era em `prev`; vazio = nada a desfazer. `next` é o
 * estado respondido pelo bot (diz qual objetivo um pin sem índice escolheu).
 */
export function inverseCommands(cmd: SteeringCommand, prev: ControlState, next: ControlState): SteeringCommand[] {
  // Partir e parar não têm "desfazer": o Stop confirma antes e o botão faz o caminho de volta.
  if (cmd.type === "replan" || cmd.type === "start" || cmd.type === "stop") return [];
  const { character } = cmd;
  const pin = prev.pins.find((p) => p.character === character);
  const restorePin: SteeringCommand[] = pin
    ? [{ type: "pin", character, achievement: pin.achievement, objective: pin.objective }]
    : [];
  // PERF: buscas lineares em listas de poucas entradas, uma vez por comando manual.
  const skipsOf = prev.skips.filter((s) => s.character === character);
  const reskip = (list: typeof skipsOf): SteeringCommand[] =>
    list.map(({ achievement, objective, duration }) => ({ type: "skip", character, achievement, objective, duration }));
  const same = (a: { achievement: string; objective: number | null }, b: { achievement: string; objective: number | null }) =>
    a.achievement === b.achievement && a.objective === b.objective;

  switch (cmd.type) {
    case "pin": {
      const objective = cmd.objective ?? next.pins.find((p) => p.character === character)?.objective ?? null;
      const target = { achievement: cmd.achievement, objective };
      if (pin && same(pin, target)) return [];
      // Fixar apaga o pulo do mesmo alvo no bot: volta junto.
      const skips = reskip(skipsOf.filter((s) => same(s, target)));
      // Com pin anterior, o pulo vai antes: restaurar o pin pode ser recusado e interromper o resto.
      return pin ? [...skips, ...restorePin] : [{ type: "unpin", character }, ...skips];
    }
    case "unpin":
      return restorePin;
    case "skip": {
      const before = skipsOf.filter((s) => same(s, cmd));
      if (before.length > 0) return reskip(before);
      const { achievement, objective } = cmd;
      // Pular o alvo fixado também desfaz o pin no bot.
      return [{ type: "unskip", character, achievement, objective }, ...(pin && same(pin, cmd) ? restorePin : [])];
    }
    case "unskip":
      return reskip(skipsOf.filter((s) => same(s, cmd)));
    case "pause":
      return prev.paused.includes(character) ? [] : [{ type: "resume", character }];
    case "resume":
      return prev.paused.includes(character) ? [{ type: "pause", character }] : [];
    case "auto":
      // O pin por último: é o único que o bot pode recusar, e a recusa interrompe o resto.
      return [...reskip(skipsOf), ...restorePin];
  }
}

function send(api: CommandApi, cmd: SteeringCommand): Promise<CommandResult> {
  switch (cmd.type) {
    case "pin":
      return api.pin({ character: cmd.character, achievement: cmd.achievement, objective: cmd.objective });
    case "unpin":
      return api.unpin({ character: cmd.character });
    case "skip":
      return api.skip({
        character: cmd.character,
        achievement: cmd.achievement,
        objective: cmd.objective,
        duration: cmd.duration,
      });
    case "unskip":
      return api.unskip({ character: cmd.character, achievement: cmd.achievement, objective: cmd.objective });
    case "pause":
      return api.pause(cmd.character);
    case "resume":
      return api.resume(cmd.character);
    case "auto":
      return api.auto(cmd.character);
    case "replan":
      return api.replan();
    case "start":
      return api.start();
    case "stop":
      return api.stop();
  }
}

type ApiFactory = (profile: Profile) => CommandApi;
let factory: ApiFactory | null = null;

/** O modo demo (e os testes) trocam o HTTP por outra coisa; `null` volta ao normal. */
export function setCommandApiFactory(f: ApiFactory | null) {
  factory = f;
}

export const useSteering = create<{ pending: Record<string, true> }>()(() => ({ pending: {} }));

function setPending(key: string, on: boolean) {
  useSteering.setState((s) => {
    const pending = { ...s.pending };
    if (on) pending[key] = true;
    else delete pending[key];
    return { pending };
  });
}

const texts = () => messages(useSettings.getState().language).steering;

/** Identidade do bot: um comando (ou desfazer) nunca atravessa uma troca de conexão. */
const botId = () => {
  const { id, url, token } = activeProfile(useSettings.getState());
  return JSON.stringify([id, url, token]);
};

const fail = (message: string) => void useToasts.getState().push({ kind: "error", message });

/** Envia um comando e aplica a resposta. `false` = não aplicado (o aviso de erro já saiu). */
async function execute(cmd: SteeringCommand, bot: string): Promise<CommandResult | null> {
  const t = texts();
  if (bot !== botId()) {
    fail(t.errors.otherBot);
    return null;
  }
  const { data, conn } = useBot.getState();
  // Com dados velhos na tela não se comanda o bot às cegas.
  if (!data || conn.phase !== "live") {
    fail(t.errors.disconnected);
    return null;
  }
  const profile = activeProfile(useSettings.getState());
  const api = (factory ?? createCommandApi)(profile);
  try {
    const result = await send(api, cmd);
    if (bot !== botId()) return null;
    useBot.getState().applyControl(result.control, data.control);
    if (!result.ok) {
      const code = result.error?.code ?? "";
      const reason = Object.hasOwn(t.refusals, code) ? t.refusals[code as keyof typeof t.refusals] : t.refusals.other;
      const detail = result.error?.message;
      fail(detail ? `${reason}: ${detail}` : reason);
      return null;
    }
    return result;
  } catch (e) {
    if (bot === botId()) fail(texts().errors[e instanceof CommandError ? e.kind : "bad_response"]);
    return null;
  }
}

function successMessage(cmd: SteeringCommand): string {
  const t = texts().done;
  switch (cmd.type) {
    case "pin":
      return t.pin(cmd.character, cmd.achievement);
    case "skip":
      return t.skip(cmd.character, cmd.achievement);
    case "unskip":
      return t.unskip(cmd.character, cmd.achievement);
    case "replan":
      return t.replan;
    case "start":
      return t.start;
    case "stop":
      return t.stop;
    default:
      return t[cmd.type](cmd.character);
  }
}

async function undoAll(key: string, commands: SteeringCommand[], bot: string) {
  if (useSteering.getState().pending[key]) return fail(texts().errors.busy);
  setPending(key, true);
  try {
    // Em ordem e parando na primeira recusa: um desfazer velho não insiste contra o bot.
    for (const cmd of commands) {
      if (!(await execute(cmd, bot))) return;
    }
    useToasts.getState().push({ kind: "success", message: texts().undone });
  } finally {
    setPending(key, false);
  }
}

/**
 * Executa um comando do usuário. Resolve `true` se o bot aceitou; `false` se foi recusado,
 * falhou ou já havia um igual em andamento (quem chama usa isto para a animação de recusa).
 */
export async function runSteeringCommand(cmd: SteeringCommand): Promise<boolean> {
  const key = commandKey(cmd);
  if (useSteering.getState().pending[key]) return false;
  const bot = botId();
  const prev = useBot.getState().data?.control;
  setPending(key, true);
  try {
    const result = await execute(cmd, bot);
    if (!result || !prev) return false;
    const inverse = inverseCommands(cmd, prev, result.control);
    useToasts.getState().push({
      kind: "success",
      message: successMessage(cmd),
      undo: inverse.length > 0 ? () => undoAll(key, inverse, bot) : undefined,
    });
    return true;
  } finally {
    setPending(key, false);
  }
}
