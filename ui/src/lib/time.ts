import type { CooldownView } from "@/protocol/CooldownView";
import type { CooldownAnchor } from "@/state/types";

const clamp = (v: number, min: number, max: number) => Math.min(Math.max(v, min), max);

/**
 * Fixa o fim do cooldown no relógio local. Ao vivo o cooldown acabou de começar, então dura o
 * total (imune a relógios diferentes). Num snapshot ele já está em andamento: sobra o que falta
 * até `expires_at`, nunca mais que o total.
 */
export function anchorCooldown(
  prev: CooldownAnchor | undefined,
  cd: CooldownView | null,
  now: number,
  live: boolean,
): CooldownAnchor | undefined {
  if (!cd) return undefined;
  if (prev?.expiresAt === cd.expires_at) return prev;
  const totalMs = cd.total_seconds * 1000;
  // PERF: `Date.parse` só no snapshot e só quando a expiração muda; nunca por quadro.
  const left = live ? totalMs : Date.parse(cd.expires_at) - now;
  // Expiração ilegível conta como expirada: um NaN aqui chegaria até a tela.
  const endsAt = now + (Number.isNaN(left) ? 0 : clamp(left, 0, totalMs));
  return { expiresAt: cd.expires_at, endsAt, totalMs };
}

/** `fraction` é restante/total, de 0 a 1. */
// PERF: chamada a cada quadro pelos anéis; só aritmética, mais um objeto pequeno de vida curta
// que o GC geracional recolhe barato.
export function remaining(a: CooldownAnchor | undefined, now: number): { ms: number; fraction: number } {
  if (!a || a.totalMs <= 0) return { ms: 0, fraction: 0 };
  const ms = clamp(a.endsAt - now, 0, a.totalMs);
  return { ms, fraction: ms / a.totalMs };
}

/** Relógio do bot menos o local; 0 se o texto for ilegível. */
export function clockOffset(botTimestamp: string, localNow: number): number {
  const bot = Date.parse(botTimestamp);
  return Number.isNaN(bot) ? 0 : bot - localNow;
}
