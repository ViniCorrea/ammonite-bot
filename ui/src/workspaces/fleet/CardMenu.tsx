// Itens do menu de contexto de um cartão. Só monta com o menu aberto, então só aí assina o controle.
import { ContextMenuContent, ContextMenuItem } from "@/components/ui/context-menu";
import { useI18n } from "@/i18n";
import { useCanSteer } from "@/lib/botState";
import type { CharacterView } from "@/protocol/CharacterView";
import { runSteeringCommand, type SteeringCommand } from "@/state/steering";
import { useBot } from "@/state/store";

export function CardMenu({ c, onOpen }: { c: CharacterView; onOpen?(name: string): void }) {
  return (
    <ContextMenuContent>
      <Items c={c} onOpen={onOpen} />
    </ContextMenuContent>
  );
}

function Items({ c, onOpen }: { c: CharacterView; onOpen?(name: string): void }) {
  const { t } = useI18n();
  const character = c.name;
  const canSteer = useCanSteer();
  const paused = useBot((s) => s.data?.control.paused.includes(character) ?? false);
  const pinned = useBot((s) => s.data?.control.pins.some((p) => p.character === character) ?? false);
  const goal = c.goal;
  const item = (label: string, command: SteeringCommand | null) => (
    <ContextMenuItem disabled={!canSteer || !command} onSelect={() => command && void runSteeringCommand(command)}>
      {label}
    </ContextMenuItem>
  );
  return (
    <>
      <ContextMenuItem onSelect={() => onOpen?.(character)}>{t.menu.openDetails}</ContextMenuItem>
      {item(paused ? t.steering.resume : t.steering.pause, { type: paused ? "resume" : "pause", character })}
      {item(
        t.steering.skipCurrent,
        goal && { type: "skip", character, achievement: goal.achievement, objective: goal.objective, duration: "one_hour" },
      )}
      {pinned && item(t.steering.unpin, { type: "unpin", character })}
      {item(t.steering.autoMode, { type: "auto", character })}
    </>
  );
}
