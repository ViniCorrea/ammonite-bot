// Frases de "Por que este objetivo" e "Próximos passos". Só dizem o que o bot informou: nada de
// taxa zero fingindo número, nem de uma sequência de passos que o bot não planejou.
import { translateBot } from "@/i18n/bot";
import { messages } from "@/i18n/messages";
import type { Language } from "@/i18n/types";
import type { CharacterView } from "@/protocol/CharacterView";
import type { GoalDecision } from "@/protocol/GoalDecision";
import type { GoalWhy } from "@/protocol/GoalWhy";
import { duration, humanize, integer, pointsPerHour, unblockHeadline } from "./format";

const DECISION_KEY = {
  best: "best",
  kept: "kept",
  switched: "switched",
  slots_taken: "slotsTaken",
  pinned: "pinned",
} as const satisfies Record<GoalDecision, string>;

export function whySentences(why: GoalWhy | null, lang: Language): string[] {
  if (!why) return [];
  const w = messages(lang).why;
  // O bot manda 0 quando não há estimativa finita.
  const rate = (v: number) => (Number.isFinite(v) && v > 0 ? w.rate(pointsPerHour(v, lang)) : w.noRate);
  const lines = [w[DECISION_KEY[why.decision]](rate(why.points_per_hour))];
  if (why.runner_up) {
    lines.push(w.runnerUp(humanize(why.runner_up.achievement), rate(why.runner_up.points_per_hour)));
  }
  // `sharers` conta o próprio personagem.
  if (why.sharers > 1) lines.push(w.sharers(why.sharers - 1));
  return lines;
}

/** Passo atual mais o que o objetivo ainda pede. É uma estimativa: o bot decide um passo por vez. */
export function nextSteps(c: CharacterView, lang: Language): string[] {
  const { detail: d, fleet } = messages(lang);
  const running = c.supervisor.state === "running" && c.loaded;
  const lines = [
    running && c.step
      ? d.currentStep(translateBot(c.step.label, lang))
      : running
        ? fleet.choosingNextStep
        : fleet.noCurrentStep,
  ];
  const g = c.goal;
  if (!g) return lines;
  if (g.prerequisite !== null) lines.push(d.first(unblockHeadline(g.prerequisite, c.name, lang)));
  const left = g.total - g.done;
  if (g.total > 0 && Number.isFinite(left) && left > 0) {
    lines.push(d.remaining(integer(left, lang), translateBot(g.work, lang)));
  }
  if (running && /^(Kill|Farm|Fight)\b/.test(g.work)) lines.push(d.restsWhenLow);
  if (g.eta_seconds !== null && Number.isFinite(g.eta_seconds)) {
    lines.push(d.timeLeft(`~${duration(g.eta_seconds, lang)}`));
  }
  return lines;
}
