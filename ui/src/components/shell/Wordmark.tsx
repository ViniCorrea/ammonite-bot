/**
 * O nome em cores: "A" no verde do site do jogo (Artifacts), "MMO" no destaque e "nite" apagado.
 * `role="img"` faz o leitor de tela dizer o nome inteiro, não três pedaços.
 */
export function Wordmark() {
  return (
    <span role="img" aria-label="AMMOnite" className="font-semibold tracking-[-0.01em]">
      <span aria-hidden className="text-[#009f70]">
        A
      </span>
      <span aria-hidden className="text-primary">
        MMO
      </span>
      <span aria-hidden className="text-muted-foreground">
        nite
      </span>
    </span>
  );
}
