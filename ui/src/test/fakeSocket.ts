import { PROTOCOL_VERSION } from "@/connection/version";
import { snapshot } from "@/demo/fixtures";
import type { Snapshot } from "@/protocol/Snapshot";

type Handler = ((ev: unknown) => void) | null;

/** WebSocket falso para os testes de tela: registra instâncias e quadros; os métodos sem `close` fazem o papel do bot. */
export class FakeSocket {
  static instances: FakeSocket[] = [];
  readyState = 0;
  sent: string[] = [];
  closed = false;
  onopen: Handler = null;
  onmessage: Handler = null;
  onclose: Handler = null;
  onerror: Handler = null;
  constructor(public url: string) {
    FakeSocket.instances.push(this);
  }
  static open() {
    return FakeSocket.instances.filter((s) => !s.closed);
  }
  send(data: string) {
    this.sent.push(data);
  }
  close() {
    this.closed = true;
    this.readyState = 3;
  }
  receive(msg: unknown) {
    this.onmessage?.({ data: JSON.stringify(msg) });
  }
  /** Abre e manda `Hello` e `Snapshot`: a sessão fica ao vivo. */
  goLive(over: Partial<Snapshot> = {}) {
    this.readyState = 1;
    this.onopen?.({});
    this.receive(hello());
    this.receive({ type: "Snapshot", ...snapshot(over) });
  }
  drop() {
    this.closed = true;
    this.readyState = 3;
    this.onclose?.({ code: 1006 });
  }
}

export const hello = (protocol_version = PROTOCOL_VERSION) => ({
  type: "Hello",
  protocol_version,
  bot_version: "0.1.0",
  started_at: new Date(Date.now() - 3_600_000).toISOString(),
  server_time: new Date().toISOString(),
});

/** Troca `WebSocket` e `fetch` globais; o `fetch` falha sempre, então o diagnóstico dá "unreachable". */
export function stubNetwork() {
  FakeSocket.instances = [];
  vi.stubGlobal("WebSocket", FakeSocket);
  vi.stubGlobal("fetch", async () => {
    throw new TypeError("Failed to fetch");
  });
}
