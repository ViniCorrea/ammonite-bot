# NPCs

## Tipos

- Merchant — compra/vende itens usando ouro
- Trader — troca itens por outros itens (sem ouro)

## Interação

- `POST /my/{name}/action/npc/buy` — `{ "code": "...", "quantity": 1-100 }`
- `POST /my/{name}/action/npc/sell` — mesmos parâmetros
- Requer estar num mapa com o NPC

## Consulta

`GET /npcs/details` — lista NPCs, filtrável por nome, tipo, moeda ou itens.
