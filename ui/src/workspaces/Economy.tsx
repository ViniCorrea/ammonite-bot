// Aba Economia: só leitura. O bot calcula tudo (EconomyView); aqui é desenho.
import type { JSX } from "react";
import { useNow } from "@/hooks/useNow";
import { useI18n } from "@/i18n";
import { useBot } from "@/state/store";
import { ByItem } from "./economy/ByItem";
import { Feed } from "./economy/Feed";
import { GoldChart } from "./economy/GoldChart";
import { Kpis } from "./economy/Kpis";
import { Orders } from "./economy/Orders";
import { shortTime } from "./economy/parts";
import { Waiting } from "./economy/Waiting";

export function Economy(): JSX.Element | null {
  const data = useBot((s) => s.data);
  const offset = useBot((s) => s.clockOffsetMs);
  const live = useBot((s) => s.conn.phase === "live");
  const { lang, t } = useI18n();
  const now = useNow(30_000, live) + offset;

  if (!data) return null;
  const { economy } = data;
  const nothing = economy.as_of === null && economy.orders.length === 0 && economy.trades.length === 0 && economy.gold_all.length === 0;

  if (nothing) {
    return (
      <div className="grid h-full place-items-center p-6">
        <p className="max-w-sm text-center text-[13px] text-muted-foreground">{t.economy.empty}</p>
      </div>
    );
  }

  return (
    <div className="h-full overflow-y-auto">
      <div className="mx-auto flex max-w-[1440px] flex-col gap-4 p-4">
        {data.bot.state !== "running" && economy.as_of !== null && (
          <p role="status" className="rounded-lg border border-border bg-card px-3 py-2 text-[12.5px] text-muted-foreground">
            {t.economy.asOf(shortTime(economy.as_of, lang))}
          </p>
        )}
        <Kpis economy={economy} />
        <GoldChart economy={economy} now={now} />
        <div className="grid items-start gap-4 min-[1100px]:grid-cols-[1.5fr_1fr]">
          <Orders orders={economy.orders} now={now} />
          <Feed trades={economy.trades} />
        </div>
        <div className="grid items-start gap-4 min-[1100px]:grid-cols-[1.5fr_1fr]">
          <ByItem items={economy.items} />
          <Waiting pending={economy.pending} merchants={economy.merchants} now={now} />
        </div>
      </div>
    </div>
  );
}
