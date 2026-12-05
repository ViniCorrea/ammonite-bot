// Modo demo (`?demo`, só em desenvolvimento): enche a loja com dados inventados sem conectar.
// Importado dinamicamente atrás de `import.meta.env.DEV`, então não entra no build.
import { MotionGlobalConfig } from "motion/react";
import { setDecisionsFetcher } from "@/connection/decisions";
import { setHistoryFetcher } from "@/connection/history";
import { PROTOCOL_VERSION } from "@/connection/version";
import { takeSeen } from "@/lib/away";
import { useAway } from "@/state/away";
import { useSettings, WORKSPACE_LABEL, type Workspace } from "@/state/settings";
import { setCommandApiFactory } from "@/state/steering";
import { useBot } from "@/state/store";
import { createDemoCommandApi } from "./commands";
import { demoDecisions, demoHistory, demoSnapshot } from "./fixtures";
import { startDemoScenes } from "./scenes";

/**
 * `still`: sem animação (capturas de tela). `state`: "stale", "offline" ou "incompatible" para ver os avisos de
 * conexão. `workspace`: tela inicial, para capturar outras telas além da Fleet. `palette`: começa com a
 * paleta de comandos aberta.
 */
export function startDemo(
  still: boolean,
  state: string | null = null,
  workspace: string | null = null,
  palette = false,
  botState: string | null = null,
  tab: string | null = null,
  away = false,
) {
  const now = Date.now();
  const bot = useBot.getState();
  // Os controles mexem só na loja em memória: nenhum comando sai do navegador.
  setCommandApiFactory(createDemoCommandApi);
  bot.reset();
  bot.onHello(
    {
      protocol_version: PROTOCOL_VERSION,
      bot_version: "0.0.0-demo",
      started_at: new Date(now - (3 * 60 + 12) * 60_000).toISOString(),
      server_time: new Date(now).toISOString(),
    },
    now,
  );
  const snap = demoSnapshot(now);
  if (botState === "stopped" || botState === "starting" || botState === "stopping") {
    snap.bot = { ...snap.bot, state: botState };
  }
  bot.onSnapshot(snap, now);
  bot.onConn({ phase: "live" }, now);
  // Resumo inventado do "enquanto você esteve fora": parte do estado atual, um pouco menor.
  const seen = away ? takeSeen(useBot.getState().data!, now - 7 * 3_600_000) : null;
  if (seen) {
    const characters = Object.fromEntries(
      Object.entries(seen.characters).map(([n, c], i) => [n, i < 2 ? { ...c, level: c.level - 1, gold: c.gold - 120 } : c]),
    );
    useAway.setState({ from: { ...seen, points: seen.points - 3, characters } });
  }
  if (state === "stale") bot.onConn({ phase: "down", reason: "lost", retryAt: now + 8_000 }, now);
  if (state === "incompatible") {
    bot.reset();
    bot.onConn({ phase: "incompatible", botVersion: 1, retryAt: now + 30_000 }, now);
  }
  if (state === "offline") {
    bot.reset();
    bot.onConn({ phase: "down", reason: "unreachable", retryAt: now + 8_000 }, now);
  }
  // `setState` direto, não `setReducedMotion`: a captura de tela não vira preferência salva.
  if (workspace !== null && workspace in WORKSPACE_LABEL) useSettings.getState().go(workspace as Workspace);
  if (palette) useSettings.getState().setPaletteOpen(true);
  // Sem servidor: o histórico de decisões é inventado.
  setDecisionsFetcher(async () => demoDecisions(now));
  setHistoryFetcher(async () => demoHistory(now));
  if (tab === "decisions") {
    useSettings.getState().openCharacter(snap.characters[0].name);
    useSettings.getState().setDetailTab("decisions");
  }
  // `skipAnimations` também pula fades: a captura de tela sai no estado final, não no meio.
  if (still) {
    useSettings.setState({ reducedMotion: "on" });
    MotionGlobalConfig.skipAnimations = true;
  } else if (state === null && botState === null) {
    // Só na demo "ao vivo": os avisos de conexão e de bot parado ficam como estão.
    startDemoScenes();
  }
}
