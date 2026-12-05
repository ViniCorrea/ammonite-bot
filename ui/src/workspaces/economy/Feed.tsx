// Negócios do mais novo ao mais antigo: o que, quanto, quem, quando e por quê.
import { useI18n } from "@/i18n";
import { humanize, integer } from "@/lib/format";
import { cn } from "@/lib/utils";
import type { TradeKind } from "@/protocol/TradeKind";
import type { TradeView } from "@/protocol/TradeView";
import { Empty, Panel, shortTime } from "./parts";

// Entrada de ouro em verde, saída em âmbar; cancelamento e saque não mudam a riqueza.
const TONE: Record<TradeKind, string> = {
  sold: "text-status-good",
  npc_sold: "text-status-good",
  bought: "text-status-warning",
  npc_bought: "text-status-warning",
  cancelled: "text-muted-foreground",
  withdrew: "text-muted-foreground",
};

export function Feed({ trades }: { trades: TradeView[] }) {
  const { lang, t } = useI18n();
  const n = (v: number) => integer(v, lang);
  return (
    <Panel title={t.economy.trades}>
      {trades.length === 0 ? (
        <Empty text={t.economy.noTrades} />
      ) : (
        // PERF: ≤ 200 linhas simples; virtualizar (como na Atividade) não pagaria o código.
        <ul aria-label={t.economy.trades} className="max-h-[420px] divide-y divide-border overflow-y-auto text-[12.5px]">
          {trades.map((x, i) => (
            <li key={`${x.at}:${x.kind}:${i}`} className="grid grid-cols-[1fr_auto] gap-x-3 px-4 py-2">
              <span className="min-w-0 truncate">
                <span className={cn("font-medium", TONE[x.kind])}>{t.economy.kind[x.kind]}</span>{" "}
                {x.code !== null && (
                  <span className="text-foreground">
                    {x.quantity > 0 && `${n(x.quantity)}× `}
                    {humanize(x.code)}
                  </span>
                )}
              </span>
              <span className="text-right font-medium text-foreground tabular-nums">{x.kind === "cancelled" ? "" : n(x.total)}</span>
              <span className="min-w-0 truncate text-[11.5px] text-muted-foreground">
                <span>{x.character ?? "—"}</span> · <span>{x.reason ? t.economy.reason[x.reason.key](humanize(x.reason.item ?? "")) : "—"}</span>
              </span>
              <span className="text-right text-[11.5px] text-muted-foreground tabular-nums">{shortTime(x.at, lang)}</span>
            </li>
          ))}
        </ul>
      )}
    </Panel>
  );
}
