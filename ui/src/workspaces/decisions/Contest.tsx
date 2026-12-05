// A disputa: toda opção que o bot pontuou naquele tick, da melhor para a pior. Os scores são
// quase todos degraus fixos de prioridade, por isso cada tipo leva uma explicação.
import { Play } from "lucide-react";
import { useI18n } from "@/i18n";
import { readable } from "@/lib/format";
import type { OptionView } from "@/protocol/OptionView";

/** Os nomes de candidato que o bot manda (`decision_name`). */
export const CANDIDATE_KINDS = [
  "Gather", "Rest", "Deposit", "Fight", "Craft", "Withdraw", "AcceptTask", "CompleteTask", "EquipLoadout",
  "TaskGather", "TaskCraft", "TradeTask", "CancelTask", "GearCraft", "GearGather", "GearHunt", "GearWithdraw",
  "Train", "GearStage", "BuyItem", "SellSurplus", "CancelStaleOrder", "RoleTrain", "FulfillRequest", "Achieve",
] as const;

export function Contest({ options }: { options: OptionView[] }) {
  const { lang, t } = useI18n();
  const kinds = t.decisions.kind as Record<string, { name: string; why: string }>;
  const score = (v: number) => v.toLocaleString(lang, { minimumFractionDigits: 2, maximumFractionDigits: 3 });
  return (
    <ol className="flex flex-col gap-2 text-[12px]">
      {options.map((o, i) => {
        const text = kinds[o.kind] ?? { name: readable(o.kind), why: t.decisions.unknownKind };
        const off = o.score <= 0;
        return (
          <li key={i} aria-current={o.chosen ? "true" : undefined} className={off ? "opacity-60" : ""}>
            <div className="flex items-baseline gap-1.5">
              <span className="w-3 shrink-0 self-center text-primary">
                {o.chosen && <Play aria-label={t.decisions.chosen} className="size-3" />}
              </span>
              <span className={`min-w-0 flex-1 break-words ${o.chosen ? "font-semibold" : ""}`}>
                {text.name}
                {o.target && <span data-selectable className="text-muted-foreground"> · {o.target}</span>}
              </span>
              <span className="shrink-0 tabular-nums">{off ? "—" : score(o.score)}</span>
            </div>
            <div aria-hidden className="mt-0.5 ml-[18px] h-1 rounded-full bg-white/[0.06]">
              <div
                className={`h-full rounded-full ${o.chosen ? "bg-primary" : "bg-muted-foreground/50"}`}
                style={{ width: `${Math.min(1, Math.max(0, o.score)) * 100}%` }}
              />
            </div>
            <p data-testid="why" className="ml-[18px] truncate text-[11px] text-muted-foreground" title={text.why}>
              {text.why}
            </p>
          </li>
        );
      })}
    </ol>
  );
}
