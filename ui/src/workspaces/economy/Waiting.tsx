// O que depende de você: recompensas por resgatar e mercadores temporários presentes.
import { useI18n } from "@/i18n";
import { duration, humanize, integer } from "@/lib/format";
import type { MerchantView } from "@/protocol/MerchantView";
import type { PendingView } from "@/protocol/PendingView";
import { Panel } from "./parts";

export function Waiting({ pending, merchants, now }: { pending: PendingView[]; merchants: MerchantView[]; now: number }) {
  const { lang, t } = useI18n();
  // Entre uma leitura e outra o mercador pode ter ido embora.
  const here = merchants.filter((m) => !(Date.parse(m.expires_at) <= now));
  return (
    <Panel title={t.economy.waiting}>
      <div className="flex max-h-[360px] flex-col gap-4 overflow-y-auto p-4 text-[12.5px]">
        <div>
          <h3 className="mb-1.5 text-[11.5px] font-medium text-muted-foreground">{t.economy.rewards}</h3>
          {pending.length === 0 ? (
            <p className="text-muted-foreground">{t.economy.noRewards}</p>
          ) : (
            <ul className="flex flex-col gap-1">
              {pending.map((p) => (
                <li key={p.id}>
                  <span className="text-foreground">
                    {[...p.items.map((i) => `${integer(i.quantity, lang)}× ${humanize(i.code)}`), ...(p.gold > 0 ? [t.economy.goldAmount(integer(p.gold, lang))] : [])].join(", ") || "—"}
                  </span>
                  {p.description && <span className="text-muted-foreground"> · {p.description}</span>}
                </li>
              ))}
            </ul>
          )}
        </div>
        <div>
          <h3 className="mb-1.5 text-[11.5px] font-medium text-muted-foreground">{t.economy.merchants}</h3>
          {here.length === 0 ? (
            <p className="text-muted-foreground">{t.economy.noMerchants}</p>
          ) : (
            <ul className="flex flex-col gap-1">
              {here.map((m) => {
                const left = (Date.parse(m.expires_at) - now) / 1000;
                return (
                  <li key={m.code} className="flex justify-between gap-3">
                    <span className="text-foreground">{humanize(m.code)}</span>
                    <span className="text-muted-foreground tabular-nums">{t.economy.timeLeft(duration(left, lang))}</span>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </div>
    </Panel>
  );
}
