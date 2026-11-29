// A linha do tempo da última hora: transforma os eventos de passo em blocos por personagem.
// Funções puras, todos os instantes em ms epoch no relógio do bot.
import { messages } from "@/i18n/messages";
import type { Language } from "@/i18n/types";
import type { CharacterView } from "@/protocol/CharacterView";
import type { StepInfo } from "@/protocol/StepInfo";
import type { StepKind } from "@/protocol/StepKind";
import type { ActivityEvent } from "@/state/types";

export type Activity = "fight" | "gather" | "craft" | "logistics" | "rest";

/**
 * Um bloco da faixa; `count` passos seguidos da mesma atividade e do mesmo desfecho. `start` e
 * `end` são a parte visível (cortada na janela); `fullStart` e `fullEnd` são o bloco inteiro.
 * `id` é o `seq` do `StepStarted` do primeiro passo: não muda com a janela andando nem quando
 * o bloco cresce, então serve de chave estável para o React e para o balão.
 */
export type Segment = {
  id: number;
  fullStart: number;
  fullEnd: number;
  start: number;
  end: number;
  activity: Activity;
  ok: boolean;
  label: string;
  count: number;
  message: string | null;
};

export const WINDOW_MS = 3_600_000;
/** Um passo sem fim nunca passa disto: o fim pode ter se perdido numa queda de conexão. */
export const MAX_OPEN_MS = 5 * 60_000;
/** Até esta folga entre passos iguais, eles viram um bloco só. */
export const MERGE_GAP_MS = 5_000;

export const ACTIVITIES: readonly Activity[] = ["fight", "gather", "craft", "logistics", "rest"];

export const ACTIVITY_LABEL: Record<Activity, string> = {
  fight: "Fight",
  gather: "Gather",
  craft: "Craft",
  logistics: "Bank & move",
  rest: "Rest",
};

export function activityLabel(a: Activity, lang: Language = "en"): string {
  return messages(lang).timeline.activities[a];
}

/** Banco, viagem, equipar, tarefas e mercado são todos logística: o tempo entre o trabalho. */
export function activityOf(kind: StepKind): Activity {
  switch (kind) {
    case "fight":
    case "gather":
    case "craft":
    case "rest":
      return kind;
    default:
      return "logistics";
  }
}

type Open = { start: number; step: StepInfo; seq: number };
type Raw = {
  id: number;
  start: number;
  end: number;
  activity: Activity;
  ok: boolean;
  labels: string[];
  count: number;
  message: string | null;
};

const raw = (open: Open, end: number, ok: boolean, message: string | null): Raw => ({
  id: open.seq,
  start: open.start,
  // Relógio torto não pode dar bloco de largura negativa.
  end: Math.max(open.start, end),
  activity: activityOf(open.step.kind),
  ok,
  labels: [open.step.label],
  count: 1,
  message,
});

/** No máximo três frases distintas num bloco juntado; o resto vira "+N". */
function joinLabels(labels: string[]): string {
  const unique = [...new Set(labels)];
  if (unique.length <= 3) return unique.join(" · ");
  return `${unique.slice(0, 3).join(" · ")} +${unique.length - 3}`;
}

/**
 * Uma faixa por personagem, na ordem da frota. Um `StepStarted` abre um bloco e o `StepFinished`
 * com o mesmo `tick` o fecha; um fim sem início aberto é ignorado. Um novo início fecha o anterior
 * ainda aberto (no máximo `MAX_OPEN_MS` depois). O último passo aberto só se estende até agora se o
 * personagem está rodando; senão sai. Tudo é cortado na janela `[botNow - WINDOW_MS, botNow]`.
 */
// PERF: refaz todas as faixas do zero a cada evento e a cada batida do relógio da tela (até 5000
// eventos, com um `Date.parse` cada). Dava para manter as faixas incrementalmente no redutor, mas
// são poucos milissegundos a cada dois segundos num programa que passa o tempo esperando cooldown.
export function buildLanes(activity: ActivityEvent[], characters: CharacterView[], botNow: number): Record<string, Segment[]> {
  const from = botNow - WINDOW_MS;
  const raws = new Map<string, Raw[]>();
  const open = new Map<string, Open>();
  for (const c of characters) raws.set(c.name, []);

  for (const e of activity) {
    const p = e.payload;
    if (p.kind === "AchievementEarned") continue;
    const lane = raws.get(p.character);
    if (!lane) continue;
    const t = Date.parse(e.at);
    if (Number.isNaN(t)) continue;
    const current = open.get(p.character);
    if (p.kind === "StepStarted") {
      if (current) lane.push(raw(current, Math.min(t, current.start + MAX_OPEN_MS), true, null));
      open.set(p.character, { start: t, step: p.step, seq: e.seq });
    } else if (current && current.step.tick === p.step.tick) {
      lane.push(raw(current, t, p.ok, p.message));
      open.delete(p.character);
    }
  }

  const lanes: Record<string, Segment[]> = {};
  for (const c of characters) {
    const lane = raws.get(c.name) ?? [];
    const current = open.get(c.name);
    if (current && c.supervisor.state === "running") {
      lane.push(raw(current, Math.min(botNow, current.start + MAX_OPEN_MS), true, null));
    }
    // Junta antes de cortar: um bloco juntado mantém o `id` do primeiro passo mesmo depois que
    // esse passo sai da janela.
    lanes[c.name] = clip(merge(lane.sort((a, b) => a.start - b.start)), from, botNow);
  }
  return lanes;
}

/** Corta só a geometria visível; `fullStart`/`fullEnd` guardam o bloco inteiro para o balão. */
function clip(lane: Segment[], from: number, to: number): Segment[] {
  const out: Segment[] = [];
  for (const s of lane) {
    if (s.end < from || s.start > to) continue;
    // Um bloco de largura zero na borda esquerda é só o fim de algo que já saiu da janela.
    if (s.end === from && s.start < from) continue;
    out.push({ ...s, start: Math.max(s.start, from), end: Math.min(s.end, to) });
  }
  return out;
}

/** `lane` em ordem de início. */
function merge(lane: Raw[]): Segment[] {
  const out: Raw[] = [];
  for (const s of lane) {
    const last = out.at(-1);
    if (last && last.activity === s.activity && last.ok === s.ok && s.start - last.end <= MERGE_GAP_MS) {
      last.end = Math.max(last.end, s.end);
      last.count += s.count;
      last.labels.push(...s.labels);
      last.message = s.message ?? last.message;
    } else {
      out.push({ ...s, labels: [...s.labels] });
    }
  }
  return out.map(({ labels, ...s }) => ({ ...s, fullStart: s.start, fullEnd: s.end, label: joinLabels(labels) }));
}

/** O instante do evento mais novo (relógio do bot), ou -Infinity sem nenhum legível. */
// PERF: um `Date.parse` por evento, só quando a lista muda (eventos de atividade).
export function latestAt(activity: ActivityEvent[]): number {
  let latest = -Infinity;
  for (const e of activity) {
    const t = Date.parse(e.at);
    if (t > latest) latest = t;
  }
  return latest;
}

/** Minutos por atividade e falhas (contando cada passo de um bloco juntado). */
export function laneSummary(s: Segment[]): { minutes: Record<Activity, number>; errors: number } {
  const minutes: Record<Activity, number> = { fight: 0, gather: 0, craft: 0, logistics: 0, rest: 0 };
  let errors = 0;
  for (const seg of s) {
    minutes[seg.activity] += (seg.end - seg.start) / 60_000;
    if (!seg.ok) errors += seg.count;
  }
  return { minutes, errors };
}
