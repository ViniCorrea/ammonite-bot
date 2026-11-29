// Assinatura ao vivo de notificações do sistema. Deve ser montada apenas no `LiveApp` (nunca no modo demo).
import { useEffect, useRef } from "react";
import type { Profile } from "@/connection/profiles";
import { messages } from "@/i18n";
import { CONNECTION_LOST_NOTIFY_MS, detectDataNotifications } from "@/lib/notifications";
import { getPlatform } from "@/platform";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";

export function useNotifications(profile: Profile): void {
  const { id, url, token } = profile;
  // Renomear o perfil não reinicia a vigia de queda, mas o corpo do alerta usa o nome mais recente.
  const profileNameRef = useRef(profile.name);
  useEffect(() => {
    profileNameRef.current = profile.name;
  }, [profile.name]);
  const prevProfileKeyRef = useRef<string | null>(null);

  useEffect(() => {
    const profileKey = `${id}\0${url}\0${token}`;
    const switched = prevProfileKeyRef.current !== null && prevProfileKeyRef.current !== profileKey;
    prevProfileKeyRef.current = profileKey;

    // Só arma o alerta de queda depois que a sessão atual realmente alcançou `live`.
    let wasLive = !switched && useBot.getState().conn.phase === "live";
    let notifiedOutage = false;
    let outageTimer: ReturnType<typeof setTimeout> | null = null;

    const clearTimer = () => {
      if (outageTimer !== null) {
        clearTimeout(outageTimer);
        outageTimer = null;
      }
    };

    // PERF: assinar direto na loja Zustand evita re-renderizar o `LiveApp` a cada evento do bot
    // e garante observar todas as transições mesmo agrupadas no mesmo quadro React.
    const unsub = useBot.subscribe((state, prev) => {
      if (
        state.data !== prev.data &&
        state.data !== null &&
        prev.data !== null &&
        state.snapshotGen === prev.snapshotGen
      ) {
        const { notifications, language } = useSettings.getState();
        const alerts = detectDataNotifications(prev.data, state.data, notifications, language);
        if (alerts.length > 0) {
          const platform = getPlatform();
          for (const alert of alerts) void platform.notify(alert.title, alert.body);
        }
      }

      if (state.conn.phase !== prev.conn.phase) {
        if (state.conn.phase === "live") {
          wasLive = true;
          notifiedOutage = false;
          clearTimer();
        } else if (state.conn.phase === "incompatible") {
          clearTimer();
        } else if (wasLive && !notifiedOutage && outageTimer === null) {
          outageTimer = setTimeout(() => {
            outageTimer = null;
            notifiedOutage = true;
            const { notifications, language } = useSettings.getState();
            if (!notifications.enabled || !notifications.connectionLost) return;
            if (useBot.getState().conn.phase === "live") return;
            const m = messages(language).notifications.events;
            void getPlatform().notify(m.connectionLostTitle, m.connectionLostBody(profileNameRef.current));
          }, CONNECTION_LOST_NOTIFY_MS);
        }
      }
    });

    return () => {
      clearTimer();
      unsub();
    };
  }, [id, url, token]);
}
