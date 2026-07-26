# Ações e cooldowns

Toda interação do personagem com o mundo é uma "ação" — requisição POST para `/my/{name}/action/...`. A resposta traz o resultado imediato e um objeto `cooldown`:

```json
{
  "cooldown": {
    "total_seconds": 26,
    "remaining_seconds": 26,
    "expiration": "2026-07-20T21:00:00.000Z",
    "reason": "gathering"
  }
}
```

## Regra de ouro

Nunca envie a próxima ação do personagem antes de `cooldown.expiration`. Se enviar, a API retorna erro 499. Use esse timestamp para agendar a próxima chamada (ex.: aguardar até `expiration`), não um `sleep` de duração fixa.

## Duração por tipo de ação

| Ação | Duração |
|------|---------|
| Movimento | 5s por tile |
| Combate (fight) | 2s por turno |
| Descanso (rest) | 1s a cada 5 HP recuperado |
| Coleta (gathering) | 30s + nível_recurso/2 |
| Crafting | 5s por item |
| Reciclagem | 3s por item |
| Banco (depósito/saque) | 3s por item diferente |
| Padrão (outras ações) | 3s |

## Categorias de ação

- Movimento: move, transition
- Combate: fight, rest
- Recursos: gathering, crafting, recycling
- Equipamento: equip, unequip, delete item
- Banco: depósito, saque, expansão
- Comércio: Grand Exchange (buy/sell), NPC (buy/sell)
- Social: dar itens/ouro
- Tarefas: aceitar, completar, cancelar, trocar
