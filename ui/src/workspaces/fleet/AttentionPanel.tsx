// O que pede um olhar, num lugar só. Some quando não há nada.
import { ChevronRight, TriangleAlert } from "lucide-react";
import { useId } from "react";
import { useI18n } from "@/i18n";
import { attentionItems, type AttentionItem } from "@/lib/attention";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";

export function AttentionPanel() {
  const characters = useBot((s) => s.data?.characters);
  const bot = useBot((s) => s.data?.bot.state);
  const open = useSettings((s) => s.openCharacter);
  const { t } = useI18n();
  const id = useId();
  const items = characters && bot ? attentionItems(characters, bot) : [];
  if (items.length === 0) return null;

  const a = t.attention;
  const text = (i: AttentionItem) =>
    i.problem === "stuck" ? a.stuck(i.detail ?? "") : i.problem === "restart_burst" ? a.restartBurst(i.restarts) : a[i.problem];

  return (
    <section aria-labelledby={id} className="rounded-xl border border-status-warning/30 bg-status-warning/[0.06] px-4 py-3">
      <h2 id={id} className="flex items-center gap-2 text-[13px] font-medium text-status-warning">
        <TriangleAlert aria-hidden className="size-4" />
        {a.title}
      </h2>
      <ul className="mt-1.5 flex flex-col">
        {items.map((i) => (
          <li key={`${i.name}:${i.problem}`}>
            <button
              type="button"
              onClick={() => open(i.name)}
              className="flex w-full items-center gap-3 rounded-md px-1.5 py-1 text-left text-[12.5px] transition-colors hover:bg-white/[0.05] focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-ring"
            >
              <span className="w-28 shrink-0 truncate font-medium">{i.name}</span>
              <span className="min-w-0 flex-1 break-words text-muted-foreground">{text(i)}</span>
              <ChevronRight aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}
