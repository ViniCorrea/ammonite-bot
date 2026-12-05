// A dica do ícone na bandeja: como está a frota sem abrir a janela.
import { messages } from "@/i18n/messages";
import type { Language } from "@/i18n/types";
import type { BotData } from "@/state/types";
import { attentionItems } from "./attention";
import { fleetHealth } from "./fleet";

export function trayStatus(data: BotData | null, live: boolean, lang: Language): string {
  const t = messages(lang).tray;
  const lines = (...rest: string[]) => ["Artifacts Control", ...rest].join("\n");
  if (!data || !live) return lines(t.offline);
  if (data.bot.state !== "running") return lines(t[data.bot.state]);
  const h = fleetHealth(data.characters);
  const counts = (["running", "waiting", "paused", "restarting", "stopped"] as const)
    .filter((k) => h[k] > 0)
    .map((k) => t.count[k](h[k]));
  const attention = new Set(attentionItems(data.characters, data.bot.state).map((i) => i.name)).size;
  return lines(counts.join(" · "), ...(attention > 0 ? [t.attention(attention)] : []));
}
