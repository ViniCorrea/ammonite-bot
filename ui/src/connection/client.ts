// Cliente WebSocket do bot: Hello → Snapshot → eventos em sequência, com resync, vigia de
// silêncio, diagnóstico de falha e reconexão com backoff.
//
// Invariantes (ver src/server/mod.rs):
// - Cada sessão começa com `Hello` e depois `Snapshot`. Um `Snapshot` sem `Hello` no meio da
//   sessão é resposta a `Resync` ou a atraso (lag) do cliente no servidor.
// - O servidor só atende um resync por segundo por sessão e junta pedidos repetidos; por isso
//   mandamos um só e esperamos.
// - O navegador não mostra os pings do servidor ao JavaScript: silêncio aqui é ausência de
//   mensagens de dados, e um socket meio aberto só é notado pedindo um snapshot.

import type { Event } from "@/protocol/Event";
import type { Hello } from "@/protocol/Hello";
import type { ServerMessage } from "@/protocol/ServerMessage";
import type { Snapshot } from "@/protocol/Snapshot";
import type { ConnState, FailReason } from "@/state/types";
import { backoffMs } from "./backoff";
import { diagnose } from "./diagnose";
import { wsUrl, type Profile } from "./profiles";
import { PROTOCOL_VERSION } from "./version";

export const SILENCE_MS = 60_000,
  SNAPSHOT_TIMEOUT_MS = 30_000,
  WATCHDOG_EVERY_MS = 5_000,
  INCOMPATIBLE_RETRY_MS = 30_000,
  // Folga para o snapshot do resync de silêncio chegar antes de deixarmos de dizer "ao vivo":
  // num bot quieto ele chega em ~1 s e a tela não pisca; depois de o notebook dormir, os dados
  // de horas atrás não ficam 30 s passando por atuais.
  RESYNC_GRACE_MS = 5_000;

export type ConnectionHandlers = {
  onHello(h: Hello): void;
  onSnapshot(s: Snapshot): void;
  onEvent(e: Event): void;
  onState(c: ConnState): void;
};
export type ConnectionDeps = { WebSocket: typeof WebSocket; fetch: typeof fetch; random(): number };
export type Connection = { reconnectNow(): void; check(): void; dispose(): void };

// `WebSocket.OPEN`; literal para não depender da classe injetada expor as constantes.
const OPEN = 1;
const RESYNC = JSON.stringify({ type: "Resync" });

const defaultDeps = (): ConnectionDeps => ({
  WebSocket: globalThis.WebSocket,
  // Embrulhado: `fetch` solto, chamado sem `this` = window, lança "Illegal invocation".
  fetch: (input, init) => globalThis.fetch(input, init),
  random: Math.random,
});

function parse(data: unknown): ServerMessage | null {
  if (typeof data !== "string") return null;
  try {
    const msg: unknown = JSON.parse(data);
    if (typeof msg !== "object" || msg === null || typeof (msg as { type?: unknown }).type !== "string") return null;
    return msg as ServerMessage;
  } catch {
    return null;
  }
}

export function connect(profile: Profile, handlers: ConnectionHandlers, deps?: Partial<ConnectionDeps>): Connection {
  const d = { ...defaultDeps(), ...deps };

  let disposed = false;
  // Geração do socket atual: callbacks e diagnósticos de uma geração antiga são descartados.
  // Os handlers do socket velho também são desligados; a geração cobre o que já estava na fila.
  let gen = 0;
  let socket: WebSocket | null = null;
  let sawHello = false;
  let live = false;
  let lastSeq = 0;
  let lastMessageAt = 0;
  // Instante desde o qual esperamos um snapshot (socket novo ou resync); `null` = não esperando.
  let waitingSince: number | null = null;
  let attempt = 0;
  let lastReason: FailReason | undefined;
  let retryTimer: ReturnType<typeof setTimeout> | null = null;
  let retryAt = 0;
  // Instante do resync de silêncio ainda sem resposta; `null` = nenhum.
  let silenceResyncAt: number | null = null;
  let graceTimer: ReturnType<typeof setTimeout> | null = null;

  const emit = (c: ConnState) => {
    if (!disposed) handlers.onState(c);
  };

  const clearRetry = () => {
    if (retryTimer !== null) clearTimeout(retryTimer);
    retryTimer = null;
  };

  const clearGrace = () => {
    if (graceTimer !== null) clearTimeout(graceTimer);
    graceTimer = null;
    silenceResyncAt = null;
  };

  // Resync de silêncio sem resposta dentro da folga: o que está na tela pode ser velho.
  const checkGrace = (now: number) => {
    if (silenceResyncAt === null || !live || now - silenceResyncAt < RESYNC_GRACE_MS) return;
    clearGrace();
    live = false;
    emit({ phase: "connecting" });
  };

  // Solta e fecha o socket atual sem que ele avise mais nada.
  const dropSocket = () => {
    gen++;
    clearGrace();
    const s = socket;
    socket = null;
    live = false;
    waitingSince = null;
    if (s === null) return;
    s.onopen = s.onmessage = s.onclose = s.onerror = null;
    try {
      s.close();
    } catch {
      // Fechar um socket já fechado (ou falho na construção) não tem o que tratar.
    }
  };

  const schedule = (delay: number, state: ConnState) => {
    clearRetry();
    retryAt = Date.now() + delay;
    retryTimer = setTimeout(open, delay);
    emit({ ...state, retryAt });
  };

  const fail = (reason: FailReason) => {
    lastReason = reason;
    schedule(backoffMs(attempt++, d.random), { phase: "down", reason });
  };

  const send = (frame: string) => {
    if (socket === null || socket.readyState !== OPEN) return;
    try {
      socket.send(frame);
    } catch {
      // Socket fechando; o `onclose` (ou a vigia) cuida do resto.
    }
  };

  const requestResync = () => {
    waitingSince = Date.now();
    send(RESYNC);
  };

  // Fechou antes do `Hello`: o navegador não diz por quê, então perguntamos ao bot por HTTP.
  const closedBeforeHello = (myGen: number) => {
    diagnose(profile, d.fetch)
      .catch((): FailReason => "unreachable")
      .then((reason) => {
        // Descartado se, enquanto diagnosticava, houve dispose ou outra tentativa começou.
        if (disposed || myGen !== gen || socket !== null) return;
        fail(reason);
      });
  };

  const onMessage = (msg: ServerMessage) => {
    switch (msg.type) {
      case "Hello": {
        if (msg.protocol_version !== PROTOCOL_VERSION) {
          dropSocket();
          lastReason = undefined;
          schedule(INCOMPATIBLE_RETRY_MS, { phase: "incompatible", botVersion: msg.protocol_version });
          return;
        }
        sawHello = true;
        // PERF: repassa a mensagem inteira (com o campo `type`) em vez de copiar sem ele: o tipo
        // é compatível e poupa uma cópia por mensagem; o campo a mais é inofensivo na loja.
        handlers.onHello(msg);
        return;
      }
      case "Snapshot": {
        // Sem `Hello` não sabemos se o formato é o nosso.
        if (!sawHello) return;
        const snap = msg;
        // Antes do estado `live`: a loja limpa a marca de "velho" ao entrar em live, e os dados
        // têm de já ser os novos nesse instante.
        handlers.onSnapshot(snap);
        lastSeq = snap.seq;
        waitingSince = null;
        clearGrace();
        attempt = 0;
        lastReason = undefined;
        if (!live) {
          live = true;
          emit({ phase: "live" });
        }
        return;
      }
      case "Event": {
        if (!live || waitingSince !== null || msg.seq <= lastSeq) return;
        if (msg.seq > lastSeq + 1) {
          // Buraco: um só pedido; tudo até o snapshot novo é ignorado (o servidor também para
          // de mandar eventos com resync pendente).
          requestResync();
          return;
        }
        lastSeq = msg.seq;
        handlers.onEvent(msg);
        return;
      }
    }
  };

  function open() {
    if (disposed) return;
    clearRetry();
    dropSocket();
    const myGen = gen;
    sawHello = false;
    lastMessageAt = Date.now();
    waitingSince = Date.now();
    emit(lastReason === undefined ? { phase: "connecting" } : { phase: "connecting", reason: lastReason });
    let s: WebSocket;
    try {
      s = new d.WebSocket(wsUrl(profile.url, profile.token));
    } catch {
      // URL inválida ou esquema recusado: mesmo caminho de um handshake recusado.
      socket = null;
      waitingSince = null;
      closedBeforeHello(myGen);
      return;
    }
    socket = s;
    s.onmessage = (ev: MessageEvent) => {
      if (disposed || myGen !== gen) return;
      lastMessageAt = Date.now();
      const msg = parse(ev.data);
      if (msg !== null) onMessage(msg);
    };
    s.onclose = () => {
      if (disposed || myGen !== gen) return;
      const hadHello = sawHello;
      dropSocket();
      if (hadHello) {
        fail("lost");
      } else {
        closedBeforeHello(gen);
      }
    };
  }

  // Compara instantes em vez de contar ticks: numa aba escondida o navegador espaça os timers
  // (até 1/min), e o próximo tick ou um `check()` vê o tempo real decorrido.
  const watchdog = () => {
    if (disposed) return;
    const now = Date.now();
    if (socket !== null && waitingSince !== null && now - waitingSince >= SNAPSHOT_TIMEOUT_MS) {
      const hadHello = sawHello;
      dropSocket();
      // Sem `Hello` o bot nunca falou: o diagnóstico diz mais que "parou de responder".
      if (hadHello) fail("timeout");
      else closedBeforeHello(gen);
    } else if (live && waitingSince === null && now - lastMessageAt >= SILENCE_MS) {
      // PERF: num bot quieto (todos dormindo), cada minuto de silêncio custa um snapshot
      // inteiro serializado no servidor e reaplicado na loja. É o preço de notar um socket meio
      // aberto sem acesso aos pings; um `Ping` de aplicação no protocolo sairia mais barato.
      requestResync();
      silenceResyncAt = now;
      // Timer próprio além da vigia: com ela a 5 s a folga viraria até 10 s.
      graceTimer = setTimeout(() => checkGrace(Date.now()), RESYNC_GRACE_MS);
    } else {
      checkGrace(now);
    }
    // Nova tentativa atrasada pelo estrangulamento de timers da aba: roda já.
    if (retryTimer !== null && now >= retryAt) open();
  };
  // PERF: um intervalo fixo de 5 s mesmo quando não há nada a vigiar (ex.: esperando nova
  // tentativa). Armar timers só nos prazos exatos economizaria acordadas, mas o custo é
  // desprezível e um relógio único é mais simples de raciocinar e de testar.
  const watchdogTimer = setInterval(watchdog, WATCHDOG_EVERY_MS);

  open();

  return {
    reconnectNow() {
      if (disposed) return;
      open();
    },
    check: watchdog,
    dispose() {
      if (disposed) return;
      disposed = true;
      clearRetry();
      clearInterval(watchdogTimer);
      dropSocket();
    },
  };
}
