// Modo demo: leva os personagens inventados por todas as cenas do cartão.
import type { StepInfo } from "@/protocol/StepInfo";
import type { StepKind } from "@/protocol/StepKind";
import { useBot } from "@/state/store";
import { demoTiles } from "./fixtures";

type Act = {
  kind: StepKind;
  label: string;
  tile: keyof typeof demoTiles;
  item?: string;
  flow?: StepInfo["flow"];
  weapon?: string;
};

// Cada ação acontece onde a caminhada anterior chegou.
const CYCLE: Act[] = [
  { kind: "move", label: "Move to (0, 1)", tile: "chicken" },
  { kind: "fight", label: "Fight", tile: "chicken" },
  { kind: "move", label: "Move to (-1, 0)", tile: "ash" },
  { kind: "gather", label: "Gather", tile: "ash", weapon: "copper_axe" },
  { kind: "move", label: "Move to (1, 0)", tile: "forest" },
  { kind: "craft", label: "Craft copper_bar", tile: "forest", item: "copper_bar" },
  { kind: "move", label: "Move to (4, 1)", tile: "bank" },
  { kind: "bank", label: "Deposit all", tile: "bank", flow: "deposit" },
  { kind: "bank", label: "Withdraw 6× copper_ore", tile: "bank", flow: "withdraw", item: "copper_ore" },
  { kind: "rest", label: "Rest", tile: "bank" },
  { kind: "rest", label: "Use 1× apple", tile: "bank", item: "apple" },
  { kind: "equip", label: "Equip copper_dagger (weapon)", tile: "bank", item: "copper_dagger" },
  { kind: "market", label: "Sell 3× egg to NPC", tile: "bank", item: "egg" },
];

/** Troca a ação dos personagens em execução a cada `everyMs`; devolve como parar. */
export function startDemoScenes(everyMs = 6_000): () => void {
  let tick = 0;
  const send = (payload: Parameters<ReturnType<typeof useBot.getState>["onEvent"]>[0]["payload"]) => {
    const now = Date.now();
    const seq = (useBot.getState().data?.seq ?? 0) + 1;
    useBot.getState().onEvent({ seq, at: new Date(now).toISOString(), payload }, now);
  };
  const timer = setInterval(() => {
    const running = useBot.getState().data?.characters.filter((c) => c.supervisor.state === "running") ?? [];
    running.forEach((c, i) => {
      // Cada um num ponto diferente do ciclo, para as cenas não andarem em coro.
      const a = CYCLE[(tick + i * 4) % CYCLE.length];
      const step: StepInfo = {
        tick: tick + 1,
        kind: a.kind,
        label: a.label,
        decision: "Demo",
        item: a.item ?? null,
        flow: a.flow ?? null,
      };
      send({ kind: "StepStarted", character: c.name, step });
      const current = useBot.getState().data!.characters.find((x) => x.name === c.name)!;
      send({
        kind: "CharacterUpdated",
        character: {
          ...current,
          tile: demoTiles[a.tile],
          equipment: a.weapon ? [{ slot: "weapon", code: a.weapon }] : [],
          cooldown: { expires_at: new Date(Date.now() + everyMs).toISOString(), total_seconds: everyMs / 1000, reason: a.kind },
        },
      });
    });
    tick += 1;
  }, everyMs);
  return () => clearInterval(timer);
}
