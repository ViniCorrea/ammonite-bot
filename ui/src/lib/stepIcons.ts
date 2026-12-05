// Ícone e cor de cada tipo de passo, no cartão e na cena.
import {
  BedDouble,
  CircleDot,
  Footprints,
  Hammer,
  Landmark,
  Pickaxe,
  ScrollText,
  Shirt,
  Store,
  Swords,
  type LucideIcon,
} from "lucide-react";
import type { StepKind } from "@/protocol/StepKind";

export const STEP_ICON: Record<StepKind, LucideIcon> = {
  fight: Swords,
  gather: Pickaxe,
  craft: Hammer,
  bank: Landmark,
  move: Footprints,
  rest: BedDouble,
  equip: Shirt,
  task: ScrollText,
  market: Store,
  other: CircleDot,
};

// As mesmas cores da linha do tempo, para o ícone e o bloco falarem a mesma língua.
export const STEP_COLOR: Record<StepKind, string> = {
  fight: "text-act-fight",
  gather: "text-act-gather",
  craft: "text-act-craft",
  bank: "text-act-bank",
  move: "text-act-bank",
  rest: "text-muted-foreground",
  equip: "text-act-bank",
  task: "text-act-bank",
  market: "text-act-bank",
  other: "text-act-bank",
};
