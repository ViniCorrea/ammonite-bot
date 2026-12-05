// Peças comuns da aba Economia: o cartão com título e o instante curto.
import type { ReactNode } from "react";
import type { Language } from "@/i18n";

export function Panel({ title, right, children }: { title: string; right?: ReactNode; children: ReactNode }) {
  return (
    <section className="flex min-h-0 min-w-0 flex-col overflow-hidden rounded-xl border border-border bg-card shadow-[inset_0_1px_0_rgb(255_255_255/0.035)]">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border px-4 py-3">
        <h2 className="text-[13px] font-semibold text-foreground">{title}</h2>
        {right}
      </div>
      {children}
    </section>
  );
}

export function Empty({ text }: { text: string }) {
  return <p className="px-4 py-6 text-center text-[12.5px] text-muted-foreground">{text}</p>;
}

// PERF: um formatador por idioma, criado uma vez (`Intl.DateTimeFormat` é caro de instanciar).
const SHORT: Record<Language, Intl.DateTimeFormat> = {
  en: new Intl.DateTimeFormat("en-US", { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" }),
  "pt-BR": new Intl.DateTimeFormat("pt-BR", { day: "2-digit", month: "2-digit", hour: "2-digit", minute: "2-digit" }),
};

export function shortTime(at: string, lang: Language): string {
  const ms = Date.parse(at);
  return Number.isFinite(ms) ? SHORT[lang].format(ms) : "—";
}
