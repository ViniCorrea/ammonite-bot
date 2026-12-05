// Faixa animada do cartão: desenha um `Scene`. Todo o movimento é CSS; o React só redesenha quando a
// cena muda.
import { useEffect, useState, type CSSProperties } from "react";
import type { Scene } from "@/lib/scene";
import { STEP_COLOR, STEP_ICON } from "@/lib/stepIcons";
import { cn } from "@/lib/utils";
import type { StepKind } from "@/protocol/StepKind";
import { CharacterSprite } from "./CharacterSprite";
import "./scene.css";

const RETRY_MS = 60_000;

type Props = { scene: Scene; kind: StepKind | null; still: boolean; /** Duração da caminhada. */ moveMs: number };

export function SceneStrip({ scene, kind, still, moveMs }: Props) {
  // Por URL: outra figura é tentada de novo.
  // PERF: um Set novo por falha de carga; só acontece quando algo quebra.
  const [failed, setFailed] = useState<ReadonlySet<string>>(() => new Set());
  const fail = (url: string) => () => setFailed((s) => new Set(s).add(url));
  // Uma queda de rede não pode esconder o personagem até recarregar a tela.
  useEffect(() => {
    if (failed.size === 0) return;
    const retry = () => setFailed(new Set());
    const timer = setTimeout(retry, RETRY_MS);
    window.addEventListener("online", retry);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("online", retry);
    };
  }, [failed]);
  const sprites = [scene.character, scene.target, scene.tool, scene.item === "coin" ? null : scene.item];
  const broken = sprites.some((url) => url !== null && failed.has(url));
  const Icon = STEP_ICON[kind ?? "other"];

  return (
    <div aria-hidden className="scene" data-scene={scene.pose} data-still={still ? "" : undefined}>
      {scene.character !== null && (
        <>
          <Ground scene={scene} still={still} moveMs={moveMs} failed={failed} fail={fail} />
          {broken ? (
            <div className="scene-fallback">
              <Icon className={cn("size-7", kind ? STEP_COLOR[kind] : "text-muted-foreground")} strokeWidth={1.75} />
            </div>
          ) : (
            <>
              <div className="scene-hero">
                <CharacterSprite src={scene.character} onError={fail(scene.character)} />
              </div>
              {scene.target && (
                <img className="scene-target" data-role="target" src={scene.target} alt="" onError={fail(scene.target)} />
              )}
              {scene.tool && <img className="scene-tool" data-role="tool" src={scene.tool} alt="" onError={fail(scene.tool)} />}
              {scene.item !== null && (
                // A trilha dá a distância das viagens: o item anda 100% da largura dela.
                <div className="scene-track">
                  <div className="scene-carry">
                    {scene.item === "coin" ? (
                      <span className="scene-item scene-coin" data-role="item" />
                    ) : (
                      <img className="scene-item" data-role="item" src={scene.item} alt="" onError={fail(scene.item)} />
                    )}
                  </div>
                </div>
              )}
              {scene.pose === "rest" && <span className="scene-zzz">Z z</span>}
            </>
          )}
        </>
      )}
    </div>
  );
}

type GroundProps = {
  scene: Scene;
  still: boolean;
  moveMs: number;
  failed: ReadonlySet<string>;
  fail(url: string): () => void;
};

function Ground({ scene, still, moveMs, failed, fail }: GroundProps) {
  const to = scene.ground !== null && !failed.has(scene.ground) ? scene.ground : null;
  if (to === null) return null;
  const tile = (role: string, src: string) => <img data-role={role} src={src} alt="" onError={fail(src)} />;
  // Parado (ou sem andar) só o tile de destino.
  if (scene.pose !== "move" || still) return <div className="scene-ground">{tile("ground", to)}</div>;
  const known = scene.groundFrom !== null && !failed.has(scene.groundFrom);
  const from = known ? scene.groundFrom! : to;
  // Origem conhecida: uma passada que dura a caminhada e para no destino; senão, o tile em laço.
  // PERF: `key` reinicia a animação só quando o par de tiles muda.
  return (
    <div
      key={`${from}>${to}`}
      className={cn("scene-ground scene-scroll", known ? "scene-scroll-once" : "scene-scroll-loop")}
      style={known ? ({ animationDuration: `${moveMs}ms` } satisfies CSSProperties) : undefined}
    >
      {tile("ground-from", from)}
      {tile("ground", to)}
    </div>
  );
}
