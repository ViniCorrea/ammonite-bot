# Seasons, conquistas, eventos e raids

## Seasons

- Cerca de 4 meses cada; zeram o progresso e trazem conteúdo novo
- `GET /` traz a season atual e a trilha de recompensas (por pontos de conquista); `GET /season_rewards`

## Conquistas

- Progresso por **conta** (os personagens somam)
- Tipos de objetivo: `combat_kill`, `combat_drop`, `combat_level`, `gathering`, `crafting`, `recycling`, `task`, `use`, `npc_buy`, `npc_sell`, `favor` (season 9)
- Recompensas vão para pending items
- `GET /achievements`, `GET /accounts/{account}/achievements`

## Eventos

- Fazem surgir monstros, recursos ou NPCs exclusivos por tempo limitado, trocando o conteúdo de um tile
- `GET /events` (todos), `GET /events/active` (com `expiration`, `map`, `previous_map`)

## Raids

- Chefe com HP compartilhado entre todos os jogadores, em dias e horas UTC fixos
- Ir a um mapa `raid` com a raid ativa e usar `fight` (até 3 personagens próprios)
- A luta é vencida sobrevivendo aos 100 turnos ou matando o chefe; só luta vencida desconta HP
- Recompensas vão para pending items; `GET /raids`

## Altar e oferendas (só season 9)

- Um mapa `seasonal_altar`; ofertas diárias por categoria (combate + 2 skills), rotação às 00:00 UTC
- Aceitar dá +50% de XP (e de quantidade de drop em monstro/recurso) no alvo exato até o reset
- Completar consome os itens pedidos e dá 25% do XP do nível atual
- Uma por categoria por dia; `GET /my/{name}/offerings`, ações `offering/accept` e `offering`
- O bot **ainda não usa** o altar
