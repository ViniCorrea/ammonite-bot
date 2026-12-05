# Mapas e movimento

## Coordenadas e camadas

Grade 2D com coordenadas inteiras `(x, y)` dentro de uma camada (`layer`):

- `overworld` — superfície
- `underground` — minas e cavernas
- `interior` — casas e dungeons

Cada mapa tem um `map_id` único, ou é identificado por (camada, x, y).

## Conteúdo de um tile

Em `interactions.content.type`: `monster`, `resource`, `workshop`, `npc`, `bank`, `grand_exchange`, `tasks_master`, `raid`, `seasonal_altar`. Eventos trocam o conteúdo de um tile temporariamente.

## Movimento

- `move` com `x`/`y` (mesma camada) ou `map_id` (qualquer camada)
- Pathfinding A* automático, contornando mapas bloqueados
- 5s por tile

## Transições

Quando não há caminho, é preciso uma transição (porta, escada, barco, portal): `interactions.transition` no tile, ação `transition`, 5s. Pode ter condições.

## Acesso (`access.type`)

- `standard` — livre
- `blocked` — não caminhável
- `conditional` — exige todas as condições
- `restricted` — só se comunica com outros mapas restritos

Condições (em `access` e `transition`): `eq`, `ne`, `gt`, `lt`, `has_item` (não consome), `cost` (consome item ou ouro), `achievement_unlocked`.
