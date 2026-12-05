// Verifica atualizações na abertura e a cada 6 h. Só a abertura instala sozinha: depois disso
// o app nunca reinicia debaixo de quem está usando. Montar apenas no `LiveApp`.
import { useEffect } from "react";
import { messages } from "@/i18n";
import { botProtocol, compatibility, shouldAutoInstall, type CheckOrigin } from "@/lib/update";
import { getPlatform } from "@/platform";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";
import { useUpdate } from "@/state/update";

export const CHECK_INTERVAL_MS = 6 * 60 * 60 * 1000;
export const STARTUP_BOT_WAIT_MS = 15_000;
export const ATTEMPTED_KEY = "ammonite.update.attempted";

const currentBotProtocol = () => botProtocol(useBot.getState().conn, useBot.getState().hello);

/** Espera a conexão dizer o protocolo do bot, até o prazo (WSL ainda subindo, bot desligado). */
function waitForBot(): Promise<void> {
  if (currentBotProtocol() !== null) return Promise.resolve();
  return new Promise((resolve) => {
    const done = () => {
      clearTimeout(timer);
      unsubscribe();
      resolve();
    };
    const timer = setTimeout(done, STARTUP_BOT_WAIT_MS);
    const unsubscribe = useBot.subscribe(() => {
      if (currentBotProtocol() !== null) done();
    });
  });
}

/** Grava a tentativa ANTES de instalar. Sem onde gravar, não instala sozinho: poderia repetir sem fim. */
function claimAttempt(origin: CheckOrigin, version: string, protocol: number | null): boolean {
  try {
    const go = shouldAutoInstall({
      origin,
      auto: useSettings.getState().autoUpdate,
      compat: compatibility(protocol, currentBotProtocol()),
      version,
      attempted: localStorage.getItem(ATTEMPTED_KEY),
    });
    if (go) localStorage.setItem(ATTEMPTED_KEY, version);
    return go;
  } catch {
    return false;
  }
}

export function useAutoUpdate(): void {
  useEffect(() => {
    if (!getPlatform().supportsUpdates) return;
    let disposed = false;
    const notified = new Set<string>();

    const run = async (origin: CheckOrigin) => {
      const update = await useUpdate.getState().check();
      if (update === null || disposed) return;
      if (origin === "startup") {
        await waitForBot();
        if (disposed) return;
        if (claimAttempt(origin, update.version, update.protocol)) {
          await useUpdate.getState().install();
          return;
        }
      }
      const { notifications, language } = useSettings.getState();
      if (!notifications.enabled || notified.has(update.version)) return;
      notified.add(update.version);
      const m = messages(language).updates;
      void getPlatform().notify(m.notifyTitle(update.version), m.notifyBody);
    };

    void run("startup");
    const timer = setInterval(() => void run("periodic"), CHECK_INTERVAL_MS);
    return () => {
      disposed = true;
      clearInterval(timer);
    };
  }, []);
}
