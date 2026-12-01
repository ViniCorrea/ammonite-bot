// Motor puro de detecção de notificações a partir de transições ao vivo de `BotData`.
import { messages, type Language } from "@/i18n";
import { humanize } from "@/lib/format";
import type { NotificationPrefs } from "@/state/settings";
import type { BotData } from "@/state/types";

export const CONNECTION_LOST_NOTIFY_MS = 30_000;
export const RESTART_BURST_THRESHOLD = 3;

export type OutgoingNotification = { key: string; title: string; body: string };

/**
 * Compara dois estados consecutivos ao vivo (`prev -> next`) e devolve os alertas a disparar.
 * Nunca deve ser chamada para snapshots iniciais ou resyncs (tratados por `useNotifications`).
 */
export function detectDataNotifications(
  prev: BotData,
  next: BotData,
  prefs: NotificationPrefs,
  lang: Language,
): OutgoingNotification[] {
  if (!prefs.enabled) return [];

  const m = messages(lang).notifications.events;
  const out: OutgoingNotification[] = [];

  // PERF: busca linear em `prev.characters`; com 5 personagens é menor e mais rápida que alocar um Map.
  for (const nextChar of next.characters) {
    const prevChar = prev.characters.find((c) => c.name === nextChar.name);
    if (!prevChar) continue;

    if (prefs.characterStopped && prevChar.supervisor.state !== nextChar.supervisor.state) {
      if (nextChar.supervisor.state === "given_up") {
        out.push({
          key: `stopped:${nextChar.name}:given_up`,
          title: m.characterGivenUpTitle(nextChar.name),
          body: m.characterGivenUpBody,
        });
      } else if (nextChar.supervisor.state === "finished" && next.bot.state === "running") {
        // Com o bot parando ou parado, quem pediu foi o operador: não é notícia. O bot publica
        // `stopping` antes de os personagens terminarem.
        out.push({
          key: `stopped:${nextChar.name}:finished`,
          title: m.characterFinishedTitle(nextChar.name),
          body: m.characterFinishedBody,
        });
      }
    }

    if (
      prefs.restartBurst &&
      prevChar.supervisor.restarts_last_hour < RESTART_BURST_THRESHOLD &&
      nextChar.supervisor.restarts_last_hour >= RESTART_BURST_THRESHOLD
    ) {
      out.push({
        key: `restart-burst:${nextChar.name}`,
        title: m.restartBurstTitle(nextChar.name),
        body: m.restartBurstBody(nextChar.supervisor.restarts_last_hour),
      });
    }

    if (prefs.pinnedStuck) {
      const prevStuck = prevChar.goal?.source === "pinned" ? prevChar.stuck : null;
      const nextStuck = nextChar.goal?.source === "pinned" ? nextChar.stuck : null;
      if (nextStuck !== null && nextStuck !== "" && nextStuck !== prevStuck) {
        out.push({
          key: `pinned-stuck:${nextChar.name}:${nextStuck}`,
          title: m.pinnedStuckTitle(nextChar.name),
          body: m.pinnedStuckBody(nextStuck),
        });
      }
    }
  }

  if (prefs.achievementEarned && next.feed.length > 0) {
    // PERF: o feed cresce em ordem cronológica de `seq` (até 20 mil itens); varrer de trás para
    // frente e parar ao cruzar `prev.seq` mantém o custo O(1) em eventos normais.
    const fresh: OutgoingNotification[] = [];
    for (let i = next.feed.length - 1; i >= 0; i--) {
      const ev = next.feed[i];
      if (ev.seq <= prev.seq) break;
      if (ev.payload.kind === "AchievementEarned") {
        fresh.push({
          key: `achievement:${ev.seq}:${ev.payload.code}`,
          title: m.achievementTitle,
          body: m.achievementBody(humanize(ev.payload.code), ev.payload.points),
        });
      }
    }
    for (let i = fresh.length - 1; i >= 0; i--) out.push(fresh[i]);
  }

  return out;
}
