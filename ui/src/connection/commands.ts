// Comandos de direção do bot (`POST /api/control/*`). Recusa de regra chega como 200 com
// `ok: false` e volta como resultado; o resto (HTTP, rede, corpo estranho) vira `CommandError`.
// Os corpos de erro HTTP não são `CommandResult` (nem sempre são JSON), por isso não são lidos.
import type { CommandResult } from "@/protocol/CommandResult";
import type { PinRequest } from "@/protocol/PinRequest";
import type { SkipRequest } from "@/protocol/SkipRequest";
import type { UnpinRequest } from "@/protocol/UnpinRequest";
import type { UnskipRequest } from "@/protocol/UnskipRequest";
import type { Profile } from "./profiles";

/** Folga para o replanejamento síncrono e a fila de um comando por vez do servidor. */
export const COMMAND_TIMEOUT_MS = 30_000;

export type CommandFailure =
  | "network"
  | "timeout"
  | "unauthorized"
  | "forbidden"
  | "unavailable"
  | "invalid"
  | "unsupported"
  | "server"
  | "bad_response";

export class CommandError extends Error {
  readonly kind: CommandFailure;
  readonly status?: number;
  constructor(kind: CommandFailure, status?: number) {
    super(status === undefined ? kind : `${kind} (${status})`);
    this.name = "CommandError";
    this.kind = kind;
    this.status = status;
  }
}

export type CommandApi = {
  pin(req: PinRequest): Promise<CommandResult>;
  unpin(req: UnpinRequest): Promise<CommandResult>;
  skip(req: SkipRequest): Promise<CommandResult>;
  unskip(req: UnskipRequest): Promise<CommandResult>;
  pause(character: string): Promise<CommandResult>;
  resume(character: string): Promise<CommandResult>;
  auto(character: string): Promise<CommandResult>;
  replan(): Promise<CommandResult>;
  start(): Promise<CommandResult>;
  stop(): Promise<CommandResult>;
};

const BY_STATUS: Record<number, CommandFailure> = {
  400: "invalid",
  401: "unauthorized",
  403: "forbidden",
  404: "unsupported",
  405: "unsupported",
  413: "invalid",
  415: "invalid",
  422: "invalid",
  503: "unavailable",
};

function isResult(v: unknown): v is CommandResult {
  const r = v as Partial<CommandResult> | null;
  const c = r?.control;
  return (
    typeof r?.ok === "boolean" && Array.isArray(c?.pins) && Array.isArray(c.skips) && Array.isArray(c.paused)
  );
}

export function createCommandApi(profile: Profile, fetchImpl?: typeof fetch): CommandApi {
  const post = async (route: string, body: object): Promise<CommandResult> => {
    // O servidor só aceita o token no cabeçalho aqui; nunca na URL.
    const headers: Record<string, string> = { "Content-Type": "application/json" };
    if (profile.token !== "") headers.Authorization = `Bearer ${profile.token}`;
    const failed = (e: unknown) =>
      new CommandError((e as { name?: unknown } | null)?.name === "TimeoutError" ? "timeout" : "network");
    let res: Response;
    try {
      // Embrulhado: `fetch` solto, chamado sem `this` = window, lança "Illegal invocation".
      res = await (fetchImpl ?? globalThis.fetch.bind(globalThis))(`${profile.url}/api/control/${route}`, {
        method: "POST",
        headers,
        body: JSON.stringify(body),
        cache: "no-store",
        signal: AbortSignal.timeout(COMMAND_TIMEOUT_MS),
      });
    } catch (e) {
      throw failed(e);
    }
    if (res.status !== 200) throw new CommandError(BY_STATUS[res.status] ?? "server", res.status);
    const parsed: unknown = await res.json().catch(() => null);
    if (!isResult(parsed)) throw new CommandError("bad_response", res.status);
    return parsed;
  };

  return {
    pin: (req) => post("pin", req),
    unpin: (req) => post("unpin", req),
    skip: (req) => post("skip", req),
    unskip: (req) => post("unskip", req),
    pause: (character) => post("pause", { character }),
    resume: (character) => post("resume", { character }),
    auto: (character) => post("auto", { character }),
    replan: () => post("replan", {}),
    start: () => post("start", {}),
    stop: () => post("stop", {}),
  };
}
