// O que a faixa do cartão mostra: só dados, derivados do passo, da contagem e do tile.
import type { CharacterView } from "@/protocol/CharacterView";
import type { StepInfo } from "@/protocol/StepInfo";
import type { TileView } from "@/protocol/TileView";

export type Pose =
  | "frozen" | "waiting" | "fight" | "gather" | "move" | "craft" | "deposit"
  | "withdraw" | "rest" | "eat" | "equip" | "hand";

export type Scene = {
  pose: Pose;
  /** `null` = ainda sem aparência: a faixa fica vazia. */
  character: string | null;
  target: string | null;
  /** URL, ou `"coin"` (ícone desenhado na interface). */
  item: string | null;
  tool: string | null;
  /** `null` = chão liso. */
  ground: string | null;
  /** Só andando, quando a origem é conhecida e diferente. */
  groundFrom: string | null;
};

const image = (kind: "characters" | "maps" | "monsters" | "resources" | "items", code: string) =>
  `https://artifactsmmo.com/images/${kind}/${encodeURIComponent(code)}.png`;

const groundOf = (t: TileView | null | undefined) => (t ? image("maps", t.skin) : null);

function poseOf(step: StepInfo): Pose {
  switch (step.kind) {
    case "bank":
      return step.flow === "withdraw" ? "withdraw" : "deposit";
    case "rest":
      return step.item ? "eat" : "rest";
    case "task":
    case "market":
      return "hand";
    case "other":
      return "waiting";
    default:
      return step.kind;
  }
}

// PERF: um objeto e poucas strings por render do cartão, que só redesenha quando o dado muda.
export function sceneFor({
  c,
  frozen,
  active,
  stepTile,
}: {
  c: CharacterView;
  frozen: boolean;
  active: boolean;
  stepTile: TileView | undefined;
}): Scene {
  const step = !frozen && active ? c.step : null;
  const pose: Pose = frozen ? "frozen" : step ? poseOf(step) : "waiting";
  const idle = pose === "frozen" || pose === "waiting";
  // Fora de uma ação (e andando) vale onde o personagem está; numa ação, onde ela começou.
  const tile = idle || pose === "move" ? c.tile : (stepTile ?? c.tile);
  const ground = groundOf(tile);
  const from = pose === "move" ? groundOf(stepTile) : null;

  let target: string | null = null;
  if (pose === "fight" && tile?.content?.kind === "monster") target = image("monsters", tile.content.code);
  if (pose === "gather" && tile?.content?.kind === "resource") target = image("resources", tile.content.code);

  const weapon = pose === "gather" ? c.equipment.find((e) => e.slot === "weapon")?.code : undefined;

  let item: string | null = null;
  if (step && !idle) {
    const carries = ["craft", "deposit", "withdraw", "eat", "equip", "hand"].includes(pose);
    const coin = pose === "deposit" || pose === "withdraw" || pose === "hand";
    if (carries) item = step.item ? image("items", step.item) : coin ? "coin" : null;
  }

  return {
    pose,
    character: c.loaded && c.skin !== "" ? image("characters", c.skin) : null,
    target,
    item,
    tool: weapon ? image("items", weapon) : null,
    ground,
    groundFrom: from !== ground ? from : null,
  };
}
