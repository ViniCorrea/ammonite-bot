# Combate e estatísticas

## Sistema elemental

Quatro elementos: fogo, água, terra, ar. Personagem e monstro têm ataque e resistência independentes por elemento.

## Cálculo de dano (por elemento, cada um em separado)

1. `ataque = round(ataque_base × (1 + (dmg_global + dmg_elemento) / 100))`
2. `dano = round(ataque × (1 − resistência / 100))`
3. Crítico: `round(dano × 1.5)`

`.5` sempre arredonda para cima.

## Atributos

| Atributo | Efeito |
|----------|--------|
| HP | Pool de vida |
| Ataque elemental | Dano base por elemento |
| Dano (`dmg`, `dmg_<elemento>`) | Bônus % sobre o ataque |
| Resistência | Redução % do dano recebido por elemento |
| Crítico | 1 ponto = 1% de chance de dano ×1.5 |
| Iniciativa | Ordem de turno (empate: maior HP; depois sorteio) |
| Ameaça (threat) | Quem o monstro ataca em grupo |
| Haste | 1 ponto = 1% de redução no cooldown da luta |
| Sabedoria | +0,1% de XP por ponto |
| Prospecção | +0,1% de chance de drop por ponto |

## Dinâmica

- Por turnos, máximo 100; passar disso é derrota (exceto raids).
- Derrota: o personagem volta ao spawn (0,0) com 1 HP.
- Luta normal exige **1 slot livre no inventário** (497).
- Cooldown: `turnos × 2 × (1 − haste/100)`, mínimo 5s.
- Subir de nível dá +5 de HP máximo e +2 de capacidade no inventário.
- Grupos de até 3 personagens próprios só contra `boss` e `raid_boss` (`participants` no corpo do fight). O monstro ataca a maior ameaça 90% das vezes e o de menor HP 10%.

## XP

`XP = round(((nível_monstro / nível_jogador) × 20 + HP_monstro × 0,04) × penalidade × multiplicador × sabedoria)`

- Penalidade: 1,0 até o nível do monstro; 0,7 com 5+ níveis acima; 0 com 10+.
- Multiplicador: normal ×1, elite ×1,4, boss e raid_boss ×2.

## Efeitos de monstro

Burn, Lifesteal, Healing, Reconstitution, Poison, Corrupted, Frenzy, Berserker Rage, Void Drain, Barrier, Sun Shield, Greed, Enchanted Mirror, Protective Bubble. O texto de cada um está em https://docs.artifactsmmo.com/concepts/stats_and_fights/ e em `GET /effects`. O bot só simula `barrier`, `poison` e `antipoison` (ADR-0022).

## Simulação

`POST /simulation/fight` exige conta paga (membro); o bot não usa.
