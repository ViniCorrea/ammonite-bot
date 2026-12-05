# Ações e cooldowns

Toda interação do personagem com o mundo é uma "ação" — requisição POST para `/my/{name}/action/...`. A resposta traz o resultado imediato e um objeto `cooldown`:

```json
{
  "cooldown": {
    "total_seconds": 5,
    "remaining_seconds": 5,
    "started_at": "2025-01-15T12:00:00Z",
    "expiration": "2025-01-15T12:00:05Z",
    "reason": "movement"
  }
}
```

## Regra de ouro

Nunca envie a próxima ação do personagem antes do fim do cooldown (`cooldown.expiration`). Se enviar, a API retorna erro 499. Espere pelo que a resposta informa, nunca um `sleep` de duração fixa. (Como o bot calcula a espera: `src/game.rs::wait_for_cooldown`.)

## Duração por tipo de ação

| Ação | Duração |
|------|---------|
| Movimento | 5s por tile |
| Transição (porta, escada, portal) | 5s |
| Combate (fight) | 2s por turno, reduzido por haste, mínimo 5s |
| Descanso (rest) | ver nota abaixo, mínimo 3s |
| Coleta (gathering) | 29s + max(1, floor(nível_recurso / 2)), reduzido por efeitos `<skill>_gathering` |
| Crafting | cerca de 5s por item, ajustado por skill acima do nível e efeitos `<skill>_crafting`; mínimo 1s por lote |
| Reciclagem | 3s por item |
| Banco (depósito/saque) | 3s por item diferente |
| Give item | 3s por item diferente |
| Equip / unequip | 3s por entrada do array |
| Usar consumível | 3s, qualquer que seja a quantidade |
| Padrão (outras ações) | 3s |

**Descanso — a doc oficial se contradiz:** a página de ações diz "1s a cada 5 HP"; a de descanso diz "1s por 1% de HP faltante (arredondado pra cima)". Use o `cooldown` da resposta; para estimar, confira contra capturas reais (`logs/api-capture.jsonl`).

## Categorias de ação

- Movimento: `move` (`x`/`y` ou `map_id`), `transition`
- Combate: `fight`, `rest`, `use`
- Recursos: `gathering`, `crafting`, `recycling`
- Itens: `equip`, `unequip`, `delete`, `claim_item/{id}`
- Banco: `bank/deposit/item|gold`, `bank/withdraw/item|gold`, `bank/buy_expansion`
- Comércio: `grandexchange/buy|create_sell_order|create_buy_order|fill|cancel`, `npc/buy|sell`
- Social: `give/item`, `give/gold`
- Tasks: `task/new|complete|cancel|trade|exchange`
- Season 9: `offering/accept`, `offering`
- Cosmético: `change_skin`, `rename`

Histórico das ações: `GET /my/logs` e `GET /my/logs/{name}`.
