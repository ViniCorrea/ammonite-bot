import { useCallback, useEffect, useMemo, useRef } from "react";
import { connect, type Connection } from "@/connection/client";
import type { Profile } from "@/connection/profiles";
import { useBot } from "@/state/store";

// Cliques seguidos em "Reconnect now" abririam um socket cada; o bot aceita só 8 sessões.
export const RECONNECT_DEBOUNCE_MS = 2_000;

/**
 * Liga a loja `useBot` ao bot do perfil. Chamar **uma vez só**, no `App`: cada chamada abre o
 * seu próprio socket. Trocar de perfil (ou de endereço/token) zera a loja e reconecta.
 */
export function useBotConnection(profile: Profile): { reconnectNow(): void } {
  const conn = useRef<Connection | null>(null);
  const lastManual = useRef(-Infinity);
  // O nome do perfil não entra: renomear não deve derrubar a conexão.
  const { id, url, token } = profile;

  useEffect(() => {
    const bot = useBot.getState;
    // Dados de outro bot não podem aparecer nem por um quadro sob o perfil novo.
    bot().reset();
    const c = connect(
      { id, name: "", url, token },
      {
        onHello: (h) => bot().onHello(h, Date.now()),
        onSnapshot: (s) => bot().onSnapshot(s, Date.now()),
        onEvent: (e) => bot().onEvent(e, Date.now()),
        onState: (s) => bot().onConn(s, Date.now()),
      },
    );
    conn.current = c;

    // Ao voltar para a aba (ou o notebook acordar), a vigia mede o tempo real já.
    const onVisible = () => {
      if (document.visibilityState === "visible") c.check();
    };
    // A rede voltou: se estávamos esperando o backoff, não faz sentido esperar mais.
    const onOnline = () => (bot().conn.phase === "down" ? c.reconnectNow() : c.check());
    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener("online", onOnline);
    return () => {
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("online", onOnline);
      c.dispose();
      if (conn.current === c) conn.current = null;
    };
  }, [id, url, token]);

  const reconnectNow = useCallback(() => {
    const now = Date.now();
    if (now - lastManual.current < RECONNECT_DEBOUNCE_MS) return;
    lastManual.current = now;
    conn.current?.reconnectNow();
  }, []);

  return useMemo(() => ({ reconnectNow }), [reconnectNow]);
}
