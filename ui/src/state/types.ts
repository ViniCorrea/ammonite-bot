import type { TileView } from "@/protocol/TileView";
import type { AccountView } from "@/protocol/AccountView";
import type { BotView } from "@/protocol/BotView";
import type { CharacterView } from "@/protocol/CharacterView";
import type { ControlState } from "@/protocol/ControlState";
import type { DecisionView } from "@/protocol/DecisionView";
import type { EconomyView } from "@/protocol/EconomyView";
import type { Event } from "@/protocol/Event";
import type { EventPayload } from "@/protocol/EventPayload";
import type { HistoryStatus } from "@/protocol/HistoryStatus";
import type { HealthView } from "@/protocol/HealthView";
import type { PlannerView } from "@/protocol/PlannerView";

export type FailReason = "unreachable" | "origin_refused" | "unauthorized" | "ws_refused" | "lost" | "timeout";

export type ConnState = {
  phase: "connecting" | "live" | "down" | "incompatible";
  reason?: FailReason;
  retryAt?: number;
  botVersion?: number;
};

/** Eventos que contam como histórico; os de estado só substituem o estado atual. */
export type ActivityEvent = Event & {
  payload: Extract<EventPayload, { kind: "StepStarted" | "StepFinished" | "AchievementEarned" }>;
};

/** Eventos do feed completo (tela Atividade): retém passos concluídos, logs e conquistas. */
export type FeedEvent = Event & {
  payload: Extract<EventPayload, { kind: "StepFinished" | "Log" | "AchievementEarned" }>;
};

/** `endsAt` é no relógio local (ms epoch); `expiresAt` é o texto do jogo, usado como identidade. */
export type CooldownAnchor = { expiresAt: string; endsAt: number; totalMs: number };

/** O mesmo instante nos dois relógios, em ms epoch. */
export type Clock = { local: number; bot: number };

export type BotData = {
  account: AccountView;
  characters: CharacterView[];
  planner: PlannerView;
  health: HealthView;
  control: ControlState;
  bot: BotView;
  economy: EconomyView;
  /** Gravação do histórico no bot; `null` = sem histórico. */
  history: HistoryStatus | null;
  activity: ActivityEvent[];
  feed: FeedEvent[];
  cooldowns: Record<string, CooldownAnchor>;
  /** Passo começou e a contagem dele ainda não chegou. */
  awaitingCooldown: Record<string, true>;
  /** Tile do personagem quando o passo atual começou (uma luta perdida o teleporta antes do fim). */
  stepTile: Record<string, TileView>;
  /** Só os personagens cuja tela de Decisões foi aberta; um snapshot novo esvazia. */
  decisions: Record<string, DecisionView[]>;
  seq: number;
};
