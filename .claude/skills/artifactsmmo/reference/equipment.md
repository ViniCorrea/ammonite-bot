# Equipamento

## Slots (16 total)

- Armas/defesa: weapon, shield
- Armadura: helmet, body_armor, leg_armor, boots
- Acessórios: 2× ring, amulet
- Especiais: 3× artifact (devem ser diferentes entre si), 2× utility (devem ser diferentes entre si)
- Outros: rune, bag

## Equipar / desequipar

- `POST /my/{name}/action/equip` — array de até 20 itens, cada um `{ "code": "...", "slot": "..." }`. 3s de cooldown por item.
- `POST /my/{name}/action/unequip` — especifica os slots a esvaziar. O personagem precisa ter espaço de inventário para os itens retornados.

## Utilities

Itens consumíveis equipados que ativam automaticamente em combate sob condição:
- Restore: cura X HP quando o personagem perde 50% da vida
- Boost: bônus inicial de HP/dano/resistência
- Antipoison: remove dano de veneno

## Restrições

Itens podem exigir condições pra equipar, usando operadores `gt`, `lt`, `eq` (ex.: `level > 9`).
