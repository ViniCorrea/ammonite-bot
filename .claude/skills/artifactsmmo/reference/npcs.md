# NPCs

## Tipos

- Merchant — compra e vende por ouro
- Trader — troca itens por outros itens (`currency` é um código de item)

Alguns são fixos; outros só aparecem durante eventos.

## Interação

- `POST /my/{name}/action/npc/buy` — `{ "code": "...", "quantity": 1-100 }`
- `POST /my/{name}/action/npc/sell` — mesmos parâmetros
- Exige estar no mapa do NPC

## Consulta

- `GET /npcs/details` — NPCs, com filtros `name`, `type`, `currency`, `item`
- `GET /npcs/items` e `GET /npcs/items/{code}` — preços por item
