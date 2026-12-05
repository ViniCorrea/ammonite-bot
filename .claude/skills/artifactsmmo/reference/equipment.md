# Equipamento

## Slots (16)

`weapon`, `shield`, `helmet`, `body_armor`, `leg_armor`, `boots`, `ring1`, `ring2`, `amulet`, `artifact1`, `artifact2`, `artifact3`, `utility1`, `utility2`, `bag`, `rune`

- Os 3 artefatos têm de ser diferentes entre si; as 2 utilities também.

## Equipar / desequipar

- `equip`: array de 1–20 entradas `{code, slot, quantity?}` (`quantity` só para utilities, 1–100)
- `unequip`: array de 1–20 entradas `{slot, quantity?}`
- 3s de cooldown por entrada
- Desequipar exige espaço no inventário e HP suficiente para sobreviver à perda de atributos

## Utilities

Consumíveis equipados que disparam sozinhos em combate (e são gastos):

- Restore: cura X HP quando o personagem perde 50% da vida
- Splash Restore: cura o aliado mais ferido (abaixo de 50%)
- Boost: bônus no início da luta
- Antipoison: remove X de dano de veneno no começo do turno

## Runas

Dão habilidades especiais de combate (Burn, Lifesteal, Healing, Healing Aura, Vampiric Strike, Frenzy, Shell, Guard, Greed, Enchanted Mirror).

## Cooldown de coleta e craft

Efeitos separados por skill e atividade: `<skill>_gathering` e `<skill>_crafting` (ex.: `mining_gathering`, `cooking_crafting`). O código nu (`mining`) **não** reduz mais nada desde a 9.0.0. `-20` = 20% de redução.

## Condições

Operadores: `eq`, `ne`, `gt`, `lt`, `cost`, `has_item`, `achievement_unlocked`. `code` pode ser qualquer atributo do personagem (ex.: `level gt 9`).

## Consumíveis (`use`)

Efeitos: curar (não passa do HP máximo), dar ouro, teleportar. Cooldown fixo de 3s qualquer que seja a quantidade.
