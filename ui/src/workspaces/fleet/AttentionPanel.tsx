// O que pede um olhar, num lugar só. Some quando não há nada.
import { ChevronRight, TriangleAlert } from "lucide-react";
import { useId } from "react";
import { useI18n } from "@/i18n";
import { attentionItems, historyProblem, type AttentionItem } from "@/lib/attention";
import { useSettings } from "@/state/settings";
import { useBot } from "@/state/store";

export function AttentionPanel() {
  const characters = useBot((s) => s.data?.characters);
  const bot = useBot((s) => s.data?.bot.state);
  const history = useBot((s) => historyProblem(s.data?.history ?? null));
  const open = useSettings((s) => s.openCharacter);
  const go = useSettings((s) => s.go);
  const { t } = useI18n();
  const id = useId();
  const items = characters && bot ? attentionItems(characters, bot) : [];
  if (items.length === 0 && history === null) return null;

  const a = t.attention;
  const text = (i: AttentionItem) =>
    i.problem === "stuck" ? a.stuck(i.detail ?? "") : i.problem === "restart_burst" ? a.restartBurst(i.restarts) : a[i.problem];

  // O histórico não é de um personagem: vem primeiro e leva à aba dele.
  const rows = [
    ...(history ? [{ key: history, name: t.workspaces.history, text: a[history], open: () => go("history") }] : []),
    ...items.map((i) => ({ key: `${i.name}:${i.problem}`, name: i.name, text: text(i), open: () => open(i.name) })),
  ];

  return (
    <section aria-labelledby={id} className="rounded-xl border border-status-warning/30 bg-status-warning/[0.06] px-4 py-3">
      <h2 id={id} className="flex items-center gap-2 text-[13px] font-medium text-status-warning">
        <TriangleAlert aria-hidden className="size-4" />
        {a.title}
      </h2>
      <ul className="mt-1.5 flex flex-col">
        {rows.map((row) => (
          <li key={row.key}>
            <button
              type="button"
              onClick={row.open}
              className="flex w-full items-center gap-3 rounded-md px-1.5 py-1 text-left text-[12.5px] transition-colors hover:bg-white/[0.05] focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-ring"
            >
              <span className="w-28 shrink-0 truncate font-medium">{row.name}</span>
              <span className="min-w-0 flex-1 break-words text-muted-foreground">{row.text}</span>
              <ChevronRight aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}
