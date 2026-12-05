// O ÚNICO lugar que desenha o personagem: trocar por um sprite com quadros de verdade mexe só aqui.
export function CharacterSprite({ src, onError }: { src: string; onError(): void }) {
  return <img data-role="character" src={src} alt="" draggable={false} onError={onError} />;
}
