// A cadeia que a ação serve, de cima para baixo (pré-ordem; `depth` dá o recuo).
import { Play } from "lucide-react";
import { useI18n } from "@/i18n";
import { readable } from "@/lib/format";
import type { ChainNode } from "@/protocol/ChainNode";

export function ChainTree({ nodes }: { nodes: ChainNode[] }) {
  const { lang, t } = useI18n();
  const kinds = t.decisions.node as Record<string, string>;
  const rate = (v: number) => v.toLocaleString(lang, { minimumFractionDigits: 2, maximumFractionDigits: 2 });
  return (
    <ol className="flex flex-col gap-0.5 text-[12px]">
      {nodes.map((n, i) => (
        <li
          key={i}
          aria-current={n.active ? "step" : undefined}
          style={{ paddingLeft: `${n.depth * 14}px` }}
          className="flex items-baseline gap-1.5"
        >
          <span aria-hidden className="w-3 shrink-0 text-muted-foreground">
            {n.depth > 0 ? "└" : ""}
          </span>
          <span className="shrink-0 text-muted-foreground">{kinds[n.kind] ?? readable(n.kind)}</span>
          <span data-selectable className={`min-w-0 break-words ${n.active ? "font-semibold text-primary" : ""}`}>
            {n.label}
          </span>
          {n.have !== null && n.need !== null && (
            <span className="shrink-0 tabular-nums text-muted-foreground">
              {n.have}/{n.need}
            </span>
          )}
          {n.have === null && n.need !== null && <span className="shrink-0 tabular-nums text-muted-foreground">×{n.need}</span>}
          {n.rate !== null && <span className="shrink-0 tabular-nums text-muted-foreground">{t.decisions.rate(rate(n.rate))}</span>}
          {n.active && (
            <span className="flex shrink-0 items-center gap-0.5 text-primary">
              <Play aria-hidden className="size-3" />
              {t.decisions.now}
            </span>
          )}
        </li>
      ))}
    </ol>
  );
}
