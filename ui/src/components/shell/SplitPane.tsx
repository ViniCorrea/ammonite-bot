// Dois painéis lado a lado com um divisor ajustável por ponteiro ou teclado. A largura do painel
// esquerdo (em %) fica em `useSettings.splitSizes[id]`.
import { useRef, useState } from "react";
import { useSettings } from "@/state/settings";

const MIN = 30;
const MAX = 75;
const KEY_STEP = 2;
const clamp = (v: number) => Math.round(Math.min(MAX, Math.max(MIN, v)));

type Props = {
  id: string;
  /** Nome acessível do divisor. */
  label: string;
  defaultPct: number;
  left: React.ReactNode;
  right: React.ReactNode;
};

export function SplitPane({ id, label, defaultPct, left, right }: Props) {
  const saved = useSettings((s) => s.splitSizes[id]);
  const setSplitSize = useSettings((s) => s.setSplitSize);
  const [drag, setDrag] = useState<number | null>(null);
  const root = useRef<HTMLDivElement>(null);
  const pct = drag ?? clamp(saved ?? defaultPct);

  const fromPointer = (clientX: number) => {
    const box = root.current?.getBoundingClientRect();
    return box && box.width > 0 ? clamp(((clientX - box.left) / box.width) * 100) : pct;
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    const to: Record<string, number> = { ArrowLeft: pct - KEY_STEP, ArrowRight: pct + KEY_STEP, Home: MIN, End: MAX };
    if (!(e.key in to)) return;
    e.preventDefault();
    setSplitSize(id, clamp(to[e.key]));
  };

  return (
    <div ref={root} className="flex h-full min-h-0 w-full">
      <div className="min-h-0 min-w-0 overflow-y-auto" style={{ width: `${pct}%` }}>
        {left}
      </div>
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label={label}
        aria-valuemin={MIN}
        aria-valuemax={MAX}
        aria-valuenow={pct}
        tabIndex={0}
        onKeyDown={onKeyDown}
        onPointerDown={(e) => {
          if (e.button !== 0) return;
          e.preventDefault();
          // A captura mantém o arrasto mesmo com o ponteiro fora do divisor (o jsdom não a tem).
          e.currentTarget.setPointerCapture?.(e.pointerId);
          setDrag(pct);
        }}
        // PERF: um render por movimento (o conteúdo dos painéis são os mesmos elementos, o React
        // não os refaz); a gravação síncrona no armazenamento fica só para quando solta.
        onPointerMove={(e) => drag !== null && setDrag(fromPointer(e.clientX))}
        onPointerUp={() => {
          if (drag === null) return;
          setSplitSize(id, drag);
          setDrag(null);
        }}
        onPointerCancel={() => setDrag(null)}
        className="w-1.5 shrink-0 cursor-col-resize touch-none border-l border-border transition-colors hover:bg-primary/25 focus-visible:bg-primary/40 focus-visible:outline-2 focus-visible:outline-solid focus-visible:-outline-offset-2 focus-visible:outline-ring"
      />
      <div className="min-h-0 min-w-0 flex-1 overflow-y-auto">{right}</div>
    </div>
  );
}
