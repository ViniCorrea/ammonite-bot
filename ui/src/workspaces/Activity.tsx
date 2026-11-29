// Tela de Atividade: feed virtualizado de passos, logs e conquistas com filtros, busca e pausa de rolagem.
import { observeElementRect, useVirtualizer } from "@tanstack/react-virtual";
import { ArrowDown, Check, ChevronDown, Terminal, TriangleAlert, Trophy, X } from "lucide-react";
import { AnimatePresence, motion } from "motion/react";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { useReducedMotionPref } from "@/hooks/useReducedMotionPref";
import { translateBot, useI18n } from "@/i18n";
import {
  enteringSeqs,
  feedCharacter,
  filterFeed,
  isFeedError,
  SYSTEM_CHARACTER,
  type FeedKind,
} from "@/lib/activity";
import { humanize, integer } from "@/lib/format";
import { clockTime } from "@/lib/status";
import { cn } from "@/lib/utils";
import type { CharacterView } from "@/protocol/CharacterView";
import { useBot } from "@/state/store";
import type { FeedEvent } from "@/state/types";

const KINDS: readonly FeedKind[] = ["all", "step", "log", "achievement"];
const KIND_KEY = {
  all: "kindAll",
  step: "kindSteps",
  log: "kindLogs",
  achievement: "kindAchievements",
} as const;
const ALL_CHARACTERS = "__all__";
const RING = "focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-ring";
const EMPTY_SET: ReadonlySet<number> = new Set();
const ROW_ESTIMATE_PX = 34;
const BOTTOM_THRESHOLD_PX = 24;
const ENTER_BURST_CAP = 6;
const INITIAL_RECT = { width: 800, height: 600 };

// Em ambientes sem motor de layout (jsdom), `clientHeight` é 0 e apagaria `initialRect`.
const observeNonEmptyRect: typeof observeElementRect = (instance, cb) =>
  observeElementRect(instance, (rect) => {
    if (rect.height > 0 || rect.width > 0) cb(rect);
  });

const EMPTY_CHARACTERS: CharacterView[] = [];

export function Activity() {
  const feed = useBot((s) => s.data?.feed);
  const characters = useBot((s) => s.data?.characters);
  if (!feed) return null;
  return <ActivityView feed={feed} characters={characters ?? EMPTY_CHARACTERS} />;
}

function ActivityView({ feed, characters }: { feed: FeedEvent[]; characters: CharacterView[] }) {
  const { lang, t } = useI18n();
  const reduced = useReducedMotionPref();

  const [character, setCharacter] = useState("");
  const [kind, setKind] = useState<FeedKind>("all");
  const [errorsOnly, setErrorsOnly] = useState(false);
  const [search, setSearch] = useState("");
  // Quando o usuário rola para longe do final, guarda o último `seq` do feed naquele instante
  // para contar eventos recém-chegados sem precisar de estado extra em efeitos.
  const [pausedAtSeq, setPausedAtSeq] = useState<number | null>(null);

  const feedLastSeq = feed.length > 0 ? feed[feed.length - 1].seq : null;

  // Guarda o `seq` do render anterior para animar apenas linhas recém-chegadas (0 na carga inicial).
  const [seqTrack, setSeqTrack] = useState<{ prev: number | null; current: number | null }>(() => ({
    prev: null,
    current: feedLastSeq,
  }));
  if (seqTrack.current !== feedLastSeq) {
    const prev =
      feedLastSeq !== null && seqTrack.current !== null && feedLastSeq > seqTrack.current
        ? seqTrack.current
        : feedLastSeq !== null && seqTrack.current === null
          ? 0
          : null;
    setSeqTrack({ prev, current: feedLastSeq });
  }

  // PERF: lista de nomes da frota (5 personagens) mais eventuais nomes extras vistos no feed;
  // memoizada para não varrer até 20 mil eventos a cada digitação na busca ou rolagem.
  const characterNames = useMemo(() => {
    const seen = new Set<string>();
    const names: string[] = [];
    for (const c of characters) {
      if (!seen.has(c.name)) {
        seen.add(c.name);
        names.push(c.name);
      }
    }
    const extras: string[] = [];
    for (const e of feed) {
      const owner = feedCharacter(e);
      if (owner !== null && !seen.has(owner)) {
        seen.add(owner);
        extras.push(owner);
      }
    }
    extras.sort();
    return names.concat(extras);
  }, [characters, feed]);

  // PERF: memoiza o filtro sobre até 20 mil eventos para que eventos de rolagem (`pausedAtSeq`)
  // não refiltrem toda a lista.
  const visible = useMemo(
    () => filterFeed(feed, { character, kind, errorsOnly, search }, lang),
    [feed, character, kind, errorsOnly, search, lang],
  );

  // Reinicia a pausa se filtros zerarem a lista ou se um reinício do bot derrubar `seq` abaixo de `pausedAtSeq`.
  if (pausedAtSeq !== null && (visible.length === 0 || feedLastSeq === null || pausedAtSeq > feedLastSeq)) {
    setPausedAtSeq(null);
  }

  // PERF: varredura reversa que para assim que `seq <= pausedAtSeq`, proporcional só aos novos itens.
  let unseenCount = 0;
  if (pausedAtSeq !== null) {
    for (let i = visible.length - 1; i >= 0 && visible[i].seq > pausedAtSeq; i--) {
      unseenCount++;
    }
  }

  const entering = reduced ? EMPTY_SET : enteringSeqs(seqTrack.prev, visible, ENTER_BURST_CAP);
  const atBottom = pausedAtSeq === null;
  const scrollRef = useRef<HTMLDivElement>(null);

  // PERF: virtualiza o feed inteiro (até 20 mil linhas), mantendo no DOM apenas a janela visível + overscan.
  // eslint-disable-next-line react-hooks/incompatible-library -- `useVirtualizer` é o contrato do @tanstack/react-virtual
  const virtualizer = useVirtualizer({
    count: visible.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_ESTIMATE_PX,
    overscan: 12,
    initialRect: INITIAL_RECT,
    observeElementRect: observeNonEmptyRect,
  });

  // Rola para o final ao montar e quando chegam novos eventos enquanto a rolagem automática está ativa.
  useEffect(() => {
    if (!atBottom || visible.length === 0) return;
    const el = scrollRef.current;
    if (!el) return;
    virtualizer.scrollToIndex(visible.length - 1, { align: "end" });
    el.scrollTop = el.scrollHeight;
  }, [atBottom, visible.length, feedLastSeq, virtualizer]);

  const hasFilters = character !== "" || kind !== "all" || errorsOnly || search.trim() !== "";
  const clearFilters = () => {
    setCharacter("");
    setKind("all");
    setErrorsOnly(false);
    setSearch("");
  };

  const toggleCharacter = (target: string) => {
    setCharacter((cur) => (cur === target ? "" : target));
  };

  const onScroll = () => {
    const el = scrollRef.current;
    if (!el || visible.length === 0) return;
    const nearBottom = el.scrollHeight - el.scrollTop - el.clientHeight <= BOTTOM_THRESHOLD_PX;
    if (nearBottom) {
      if (pausedAtSeq !== null) setPausedAtSeq(null);
    } else if (pausedAtSeq === null) {
      setPausedAtSeq(feedLastSeq ?? 0);
    }
  };

  const resumeAutoscroll = () => {
    setPausedAtSeq(null);
    const el = scrollRef.current;
    if (visible.length > 0) {
      virtualizer.scrollToIndex(visible.length - 1, { align: "end" });
    }
    if (el) el.scrollTop = el.scrollHeight;
  };

  const characterLabel =
    character === ""
      ? t.activity.characterAll
      : character === SYSTEM_CHARACTER
        ? t.activity.characterSystem
        : character;

  const virtualItems = virtualizer.getVirtualItems();

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex flex-wrap items-center gap-x-3 gap-y-2 border-b border-border px-4 py-2.5">
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button size="sm" variant="outline" aria-label={t.activity.characterAria} className="h-7 gap-1.5 text-[12px]">
              <span className="max-w-36 truncate">{characterLabel}</span>
              <ChevronDown aria-hidden className="size-3.5 text-muted-foreground" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start" className="w-auto min-w-44">
            <DropdownMenuRadioGroup
              value={character === "" ? ALL_CHARACTERS : character}
              onValueChange={(v) => setCharacter(v === ALL_CHARACTERS ? "" : v)}
            >
              <DropdownMenuRadioItem value={ALL_CHARACTERS}>{t.activity.characterAll}</DropdownMenuRadioItem>
              {characterNames.map((name) => (
                <DropdownMenuRadioItem key={name} value={name}>
                  {name}
                </DropdownMenuRadioItem>
              ))}
              <DropdownMenuRadioItem value={SYSTEM_CHARACTER}>{t.activity.characterSystem}</DropdownMenuRadioItem>
            </DropdownMenuRadioGroup>
          </DropdownMenuContent>
        </DropdownMenu>

        <KindPills value={kind} onChange={setKind} />

        <button
          type="button"
          aria-pressed={errorsOnly}
          onClick={() => setErrorsOnly((v) => !v)}
          className={cn(
            "inline-flex h-7 items-center gap-1.5 rounded-full border px-2.5 text-[12px] transition-colors",
            RING,
            errorsOnly
              ? "border-status-critical/60 bg-status-critical/15 text-foreground"
              : "border-border text-muted-foreground hover:text-foreground",
          )}
        >
          <TriangleAlert aria-hidden className="size-3.5" />
          {t.activity.errorsOnly}
        </button>

        <Input
          type="search"
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          placeholder={t.activity.searchPlaceholder}
          aria-label={t.activity.searchPlaceholder}
          className="h-7 w-56 text-[12px]"
        />

        <div className="ml-auto flex items-center gap-2">
          {hasFilters && (
            <Button size="sm" variant="ghost" onClick={clearFilters} className="h-7 px-2 text-[12px]">
              {t.activity.clearFilters}
            </Button>
          )}
          <span data-testid="feed-count" className="text-[12px] text-muted-foreground tabular-nums">
            {t.activity.count(integer(visible.length, lang), integer(feed.length, lang))}
          </span>
        </div>
      </header>

      <div className="relative flex min-h-0 flex-1 flex-col">
        <div
          ref={scrollRef}
          data-testid="activity-scroll"
          onScroll={onScroll}
          className="relative min-h-0 flex-1 overflow-y-auto px-3 py-2"
        >
          {visible.length === 0 ? (
            <p className="p-4 text-muted-foreground">{feed.length === 0 ? t.activity.emptyFeed : t.activity.emptyFiltered}</p>
          ) : (
            <div style={{ height: virtualizer.getTotalSize(), position: "relative", width: "100%" }}>
              {virtualItems.map((vItem) => {
                const ev = visible[vItem.index];
                if (!ev) return null;
                return (
                  <div
                    key={ev.seq}
                    data-feed-row=""
                    data-seq={ev.seq}
                    style={{
                      position: "absolute",
                      top: 0,
                      left: 0,
                      width: "100%",
                      height: vItem.size,
                      transform: `translateY(${vItem.start}px)`,
                    }}
                  >
                    <FeedRow
                      event={ev}
                      activeCharacter={character}
                      entering={entering.has(ev.seq)}
                      reduced={reduced}
                      onToggleCharacter={toggleCharacter}
                    />
                  </div>
                );
              })}
            </div>
          )}
        </div>

        <AnimatePresence>
          {!atBottom && visible.length > 0 && (
            <motion.div
              key="resume-pill"
              initial={reduced ? false : { opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={reduced ? undefined : { opacity: 0, y: 8 }}
              transition={reduced ? { duration: 0 } : { duration: 0.16, ease: [0.2, 0, 0, 1] }}
              className="pointer-events-none absolute inset-x-0 bottom-4 flex justify-center"
            >
              <button
                type="button"
                onClick={resumeAutoscroll}
                className={cn(
                  "pointer-events-auto inline-flex items-center gap-1.5 rounded-full border border-primary/50 bg-card/95 px-3 py-1 text-[12px] font-medium text-foreground shadow-md backdrop-blur-xs transition-colors hover:border-primary hover:bg-accent tabular-nums",
                  RING,
                )}
              >
                <ArrowDown aria-hidden className="size-3.5 text-primary" />
                <span>{t.activity.resumeAutoscroll(unseenCount)}</span>
              </button>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </div>
  );
}

function KindPills({ value, onChange }: { value: FeedKind; onChange(v: FeedKind): void }) {
  const { t } = useI18n();
  const name = useId();
  return (
    <div role="radiogroup" aria-label={t.activity.kindAria} className="flex gap-1">
      {/* Rádios nativos: navegação por setas e foco vêm prontos do navegador. */}
      {KINDS.map((k) => (
        <label
          key={k}
          className="rounded-full border border-border px-2.5 py-0.5 text-[12px] text-muted-foreground transition-colors has-checked:border-primary/60 has-checked:bg-primary/10 has-checked:text-foreground has-focus-visible:outline-2 has-focus-visible:outline-solid has-focus-visible:outline-ring"
        >
          <input type="radio" name={name} className="sr-only" checked={value === k} onChange={() => onChange(k)} />
          {t.activity[KIND_KEY[k]]}
        </label>
      ))}
    </div>
  );
}

function FeedRow({
  event,
  activeCharacter,
  entering,
  reduced,
  onToggleCharacter,
}: {
  event: FeedEvent;
  activeCharacter: string;
  entering: boolean;
  reduced: boolean;
  onToggleCharacter(target: string): void;
}) {
  const { lang, t } = useI18n();
  const p = event.payload;
  const error = isFeedError(event);
  const owner = feedCharacter(event);
  const pillKey = owner ?? SYSTEM_CHARACTER;
  const pillLabel = owner ?? t.activity.characterSystem;
  const pillActive = activeCharacter === pillKey;
  const ms = Date.parse(event.at);
  const timeText = Number.isNaN(ms) ? "—" : clockTime(ms);
  const failedDetail =
    p.kind === "StepFinished" && !p.ok
      ? [p.error_code, p.message].filter((v) => v !== null && v !== "").join(" · ")
      : "";

  return (
    <motion.div
      initial={entering && !reduced ? { opacity: 0, y: 4 } : false}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? { duration: 0 } : { duration: 0.16, ease: [0.2, 0, 0, 1] }}
      data-kind={p.kind}
      data-error={error ? "" : undefined}
      className={cn(
        "flex h-full items-center gap-2.5 rounded-md border-b border-border/50 px-2 text-[12px]",
        error && "bg-status-critical/[0.06]",
        p.kind === "AchievementEarned" && "bg-status-warning/[0.07]",
      )}
    >
      <time className="w-[58px] shrink-0 text-[11.5px] text-muted-foreground tabular-nums">{timeText}</time>

      {p.kind === "StepFinished" ? (
        p.ok ? (
          <Check aria-hidden className="size-3.5 shrink-0 text-status-good" />
        ) : (
          <X aria-hidden className="size-3.5 shrink-0 text-status-critical" />
        )
      ) : p.kind === "AchievementEarned" ? (
        <Trophy aria-hidden className="size-3.5 shrink-0 text-status-warning" />
      ) : error ? (
        <TriangleAlert aria-hidden className="size-3.5 shrink-0 text-status-warning" />
      ) : (
        <Terminal aria-hidden className="size-3.5 shrink-0 text-muted-foreground/70" />
      )}

      <button
        type="button"
        aria-pressed={pillActive}
        onClick={() => onToggleCharacter(pillKey)}
        className={cn(
          "w-20 shrink-0 truncate rounded-[5px] border px-1.5 py-0.5 text-left text-[11px] leading-[14px] transition-colors",
          RING,
          pillActive
            ? "border-primary/60 bg-primary/15 text-foreground"
            : "border-white/[0.08] text-muted-foreground hover:border-white/[0.16] hover:text-foreground",
        )}
      >
        {pillLabel}
      </button>

      {p.kind === "StepFinished" && (
        <div className="min-w-0 flex-1 truncate">
          <span>{translateBot(p.step.label, lang)}</span>
          <span className="sr-only">, {p.ok ? t.activity.stepOk : t.activity.stepFailed}</span>
          {failedDetail !== "" && (
            <span data-selectable title={failedDetail} className="ml-2 text-status-critical">
              {failedDetail}
            </span>
          )}
        </div>
      )}

      {p.kind === "Log" && (
        <span
          data-selectable
          title={p.line}
          className={cn("min-w-0 flex-1 truncate font-mono text-[11.5px]", error ? "text-status-warning" : "text-foreground/90")}
        >
          {p.line}
        </span>
      )}

      {p.kind === "AchievementEarned" && (
        <span className="min-w-0 flex-1 truncate font-medium text-foreground">
          {t.activity.achievementEarned(humanize(p.code), p.points)}
        </span>
      )}
    </motion.div>
  );
}
