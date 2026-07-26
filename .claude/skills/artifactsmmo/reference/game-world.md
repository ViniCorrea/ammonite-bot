# Mapas e movimento

## Coordenadas e camadas

O mundo é uma grade 2D endereçada por coordenadas inteiras `(x, y)` dentro de uma camada (`layer`):

- `overworld` — superfície principal
- `underground` — minas e cavernas
- `interior` — casas e dungeons

Cada mapa tem um `map_id` único, ou é identificado pela tupla (camada, x, y).

## Movimento

- POST para mover o personagem, informando `x`/`y` de destino (ou `map_id`)
- Pathfinding A* automático — o jogo calcula o caminho, contornando mapas bloqueados
- Cooldown: 5s por tile percorrido

## Transições

Quando o movimento direto não é possível, uma transição (porta, escada, portal) é necessária para mudar de mapa/camada. Cooldown: 5s.

## Acessibilidade de mapa

- `standard` — livremente acessível
- `blocked` — não caminhável
- `conditional` — requer condição específica
- `restricted` — só acessível a partir de outros mapas restritos
