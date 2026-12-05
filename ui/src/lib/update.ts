// Regras puras da atualização do app: nada aqui fala com o Tauri nem com as lojas.
import type { Hello } from "@/protocol/Hello";
import type { ConnState } from "@/state/types";

export type Compatibility = "match" | "differs" | "unknown";
export type CheckOrigin = "startup" | "periodic" | "manual";

/** Campo `protocol` do `latest.json`; qualquer outra coisa conta como desconhecido. */
export function readProtocol(raw: unknown): number | null {
  if (typeof raw !== "object" || raw === null) return null;
  const v = (raw as Record<string, unknown>).protocol;
  return typeof v === "number" && Number.isInteger(v) && v > 0 ? v : null;
}

export function compatibility(release: number | null, bot: number | null): Compatibility {
  if (release === null || bot === null) return "unknown";
  return release === bot ? "match" : "differs";
}

/** Protocolo do bot que está do outro lado agora; um `Hello` de uma conexão caída não vale. */
export function botProtocol(conn: ConnState, hello: Hello | null): number | null {
  if (conn.phase === "incompatible") return conn.botVersion ?? null;
  return conn.phase === "live" ? (hello?.protocol_version ?? null) : null;
}

/** Instalar sem perguntar: só na abertura, e uma única vez por versão (senão uma instalação
 *  que não "pega" reiniciaria o app para sempre). */
export function shouldAutoInstall(a: {
  origin: CheckOrigin;
  auto: boolean;
  compat: Compatibility;
  version: string;
  attempted: string | null;
}): boolean {
  return a.origin === "startup" && a.auto && a.compat === "match" && a.version !== a.attempted;
}
