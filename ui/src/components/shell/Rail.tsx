import { Activity, Coins, HeartPulse, LayoutGrid, ListOrdered, Settings, type LucideIcon } from "lucide-react";
import { motion } from "motion/react";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import { useSettings, WORKSPACE_LABEL, type Workspace } from "@/state/settings";
import { Kbd } from "./bits";

type Item = { workspace: Workspace; icon: LucideIcon; shortcut: string };

export const RAIL_ITEMS: Item[] = [
  { workspace: "fleet", icon: LayoutGrid, shortcut: "1" },
  { workspace: "planner", icon: ListOrdered, shortcut: "2" },
  { workspace: "activity", icon: Activity, shortcut: "3" },
  { workspace: "health", icon: HeartPulse, shortcut: "4" },
];
const SETTINGS: Item = { workspace: "settings", icon: Settings, shortcut: "," };

const ITEM =
  "relative grid size-9 place-items-center rounded-lg text-muted-foreground transition-colors focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-1 focus-visible:outline-ring";

export function Rail() {
  return (
    <nav aria-label="Workspaces" className="flex w-12 shrink-0 flex-col items-center gap-1 border-r border-border bg-chrome py-2">
      {RAIL_ITEMS.map((item) => (
        <RailButton key={item.workspace} item={item} />
      ))}
      <Tooltip>
        <TooltipTrigger asChild>
          {/* Botão desabilitado não recebe ponteiro; o span segura a dica. */}
          <span tabIndex={0} className="rounded-lg focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-ring">
            <button type="button" disabled aria-label="Economy" className={cn(ITEM, "opacity-35")}>
              <Coins className="size-[18px]" strokeWidth={1.75} />
            </button>
          </span>
        </TooltipTrigger>
        <TooltipContent side="right" sideOffset={8}>
          Economy · Coming later
        </TooltipContent>
      </Tooltip>
      <div className="flex-1" />
      <RailButton item={SETTINGS} />
    </nav>
  );
}

function RailButton({ item }: { item: Item }) {
  const active = useSettings((s) => s.workspace === item.workspace);
  const go = useSettings((s) => s.go);
  const Icon = item.icon;
  const label = WORKSPACE_LABEL[item.workspace];

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <motion.button
          type="button"
          aria-label={label}
          aria-current={active ? "page" : undefined}
          onClick={() => go(item.workspace)}
          whileTap={{ scale: 0.92 }}
          className={cn(ITEM, active ? "text-foreground" : "hover:bg-white/[0.04] hover:text-foreground")}
        >
          {active && (
            // Um só marcador com `layoutId`: ao trocar de tela ele desliza até o item novo.
            <motion.span
              layoutId="rail-active"
              transition={{ type: "spring", stiffness: 520, damping: 38 }}
              className="absolute inset-0 rounded-lg bg-white/[0.06] shadow-[inset_0_0_0_1px_rgb(255_255_255/0.07)]"
            >
              <span className="absolute top-2 bottom-2 -left-1.5 w-[2px] rounded-full bg-primary" />
            </motion.span>
          )}
          <Icon className="relative size-[18px]" strokeWidth={active ? 2 : 1.75} />
        </motion.button>
      </TooltipTrigger>
      <TooltipContent side="right" sideOffset={8}>
        {label}
        <Kbd className="border-black/15 bg-black/10 text-background/70">{item.shortcut}</Kbd>
      </TooltipContent>
    </Tooltip>
  );
}
