import { create } from "zustand";
import { clockOffset } from "@/lib/time";
import type { ControlState } from "@/protocol/ControlState";
import type { DecisionView } from "@/protocol/DecisionView";
import type { Event } from "@/protocol/Event";
import type { Hello } from "@/protocol/Hello";
import type { Snapshot } from "@/protocol/Snapshot";
import { mergeDecisions } from "./decisions";
import { applyEvent, fromSnapshot } from "./reducer";
import type { BotData, Clock, ConnState } from "./types";

export type BotStore = {
  hello: Hello | null;
  data: BotData | null;
  /** Sobe a cada `onSnapshot` (conexão inicial ou resync) para distinguir substituição de evento ao vivo. */
  snapshotGen: number;
  conn: ConnState;
  /** Instante local em que a conexão deixou de estar ao vivo; `null` ao vivo ou antes disso. */
  staleSince: number | null;
  /** Relógio do bot menos o local. */
  clockOffsetMs: number;
  onHello(h: Hello, now: number): void;
  onSnapshot(s: Snapshot, now: number): void;
  onEvent(e: Event, now: number): void;
  onConn(c: ConnState, now: number): void;
  /** Resposta HTTP de um comando: só vale se o controle ainda for o `expected` (o de antes do envio). */
  applyControl(control: ControlState, expected: ControlState): void;
  /** Começa a guardar as decisões de um personagem (antes de pedir o histórico). */
  watchDecisions(character: string): void;
  setDecisions(character: string, list: DecisionView[]): void;
  reset(): void;
};

const initial = {
  hello: null,
  data: null,
  snapshotGen: 0,
  conn: { phase: "connecting" } as ConnState,
  staleSince: null,
  clockOffsetMs: 0,
};

const clockAt = (now: number, offset: number): Clock => ({ local: now, bot: now + offset });

// PERF: cada evento é um `set` e notifica todos os assinantes. Numa rajada, juntar eventos por
// quadro reduziria os renders; o volume é limitado pelo cooldown do jogo.
export const useBot = create<BotStore>()((set) => ({
  ...initial,
  onHello: (hello, now) => set({ hello, clockOffsetMs: clockOffset(hello.server_time, now) }),
  onSnapshot: (s, now) =>
    set((st) => ({ data: fromSnapshot(s, clockAt(now, st.clockOffsetMs)), snapshotGen: st.snapshotGen + 1 })),
  onEvent: (e, now) =>
    set((st) => {
      // Um `at` ilegível mantém a diferença já medida em vez de zerá-la.
      const offset = Number.isNaN(Date.parse(e.at)) ? st.clockOffsetMs : clockOffset(e.at, now);
      return { clockOffsetMs: offset, data: st.data && applyEvent(st.data, e, clockAt(now, offset)) };
    }),
  onConn: (conn, now) =>
    set((st) => {
      // A nova tentativa a cada 30 s de um bot incompatível passa por "connecting" sem motivo;
      // a tela de bloqueio fica até entrar ao vivo ou aparecer outra falha, em vez de piscar.
      if (st.conn.phase === "incompatible" && conn.phase === "connecting" && conn.reason === undefined) return {};
      return {
        conn,
        staleSince: conn.phase === "live" ? null : st.conn.phase === "live" ? now : st.staleSince,
      };
    }),
  // Se o WebSocket já trocou o controle, ele é mais novo que a resposta HTTP (e também traz a
  // nossa mudança, publicada antes da resposta). O `seq` não muda: isto não é um evento.
  applyControl: (control, expected) =>
    set((st) => (st.data && st.data.control === expected ? { data: { ...st.data, control } } : {})),
  watchDecisions: (character) =>
    set((st) =>
      st.data && !st.data.decisions[character]
        ? { data: { ...st.data, decisions: { ...st.data.decisions, [character]: [] } } }
        : {},
    ),
  setDecisions: (character, list) =>
    set((st) => {
      if (!st.data) return {};
      const merged = mergeDecisions(st.data.decisions[character] ?? [], list);
      return { data: { ...st.data, decisions: { ...st.data.decisions, [character]: merged } } };
    }),
  reset: () => set(initial),
}));
