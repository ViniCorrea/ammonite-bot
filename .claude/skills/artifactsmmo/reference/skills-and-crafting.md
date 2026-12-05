# Skills e crafting

## As 8 skills (nível máximo 50)

| Skill (código) | Tipo |
|---|---|
| `woodcutting` | coleta e craft (tábuas) |
| `mining` | coleta e craft (barras) |
| `alchemy` | coleta e craft (poções) |
| `fishing` | coleta |
| `weaponcrafting` | craft (armas) |
| `gearcrafting` | craft (armaduras) |
| `jewelrycrafting` | craft (joias) |
| `cooking` | craft (comida) |

A tabela de XP por nível vale para skills e combate; cada resposta de ação e o personagem trazem `xp`/`max_xp`.

## Coleta

Exige estar no mapa do recurso.

`XP = round((XP_base + (nível_recurso / nível_skill) × 8) × penalidade × sabedoria)`

| Nível do recurso | <10 | 10–19 | 20–29 | 30–34 | 35–39 | 40–44 | 45+ |
|---|---|---|---|---|---|---|---|
| XP_base | 5 | 10 | 13 | 16 | 20 | 28 | 36 |

Penalidade: 1,0 até 10 níveis acima do recurso; **0** com mais de 10.

## Crafting

Exige o workshop da skill e os materiais no inventário. Corpo: `{code, quantity?}`.

`XP = round((base + (nível_item / nível_skill) × coef) × multiplicador × penalidade × sabedoria)`, arredondado por craft.

| Nível do item | <5 | 5–9 | 10–14 | 15–19 | 20–24 | 25–29 | 30–34 | 35–39 | 40–44 | 45+ |
|---|---|---|---|---|---|---|---|---|---|---|
| base | 50 | 100 | 200 | 325 | 450 | 550 | 650 | 750 | 850 | 1000 |
| coef | 25 | 30 | 35 | 40 | 45 | 50 | 55 | 60 | 65 | 70 |

- Multiplicador: `clamp(0.2832 + 0.2171 × √materiais, 0.50, 1.55)`, onde `materiais` é a quantidade total consumida por craft.
- Refino de `mining` e `woodcutting`: multiplicador fixo 0,1.
- Penalidade: igual à da coleta.

O bot implementa estas fórmulas em `src/world/skills.rs`.

## Reciclagem

- Só itens com receita de `weaponcrafting`, `gearcrafting` ou `jewelrycrafting`, no workshop da skill
- Devolve `floor((total de materiais − 1) / 5) + 1` materiais sorteados da receita, por item
- `enhanced: true` devolve 30% a mais, pagando ouro por material (5 até nível 20, 10 até 30, 15 até 40, 20 até 45, 25 acima)
