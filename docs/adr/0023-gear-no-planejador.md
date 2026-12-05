# ADR-0023: O planejador precifica e busca o gear que vence um monstro

- **Status:** Aceito
- **Data:** 2026-12-04
- **Relacionado:** spec `2026-12-02-gear-pricing-design`; ADR-0019 (estimador de combate)
- **Implementação:** 🟡 Parcial. Feito: `brain::loadout::gear_plan`, preço em `planner::cost`, execução em `brain::achieve`, caça de materiais que só caem de monstros (ver a atualização abaixo). Falta ver contra o jogo real.

## Contexto

Conquistas travadas por "falta gear" ficavam sem preço e sem passo: nunca saíam do fim do ranking.

## Decisão

1. **Reusar o sistema de gear existente**, medindo o ganho só contra o monstro da conquista e repetindo até a régua normal de combate passar.
2. **Preço** = ações das cadeias (com treino) × segundos de coleta; sem preço = nada que o bot saiba obter vence.
3. **Execução:** a meta de gear vira passos de conquista (coletar, fabricar, sacar, treinar, comprar); cumprida quando o que se possui já vence.

## Atualização (2026-12-04): caça de materiais e margem de 15%

4. **O resolvedor caça.** Material que só cai de monstro sai de uma `HuntTable` (o mais barato entre os que o personagem vence com o que possui); vale também para o treino das skills de craft e para o gear comum.
5. **Progresso em luta perdida** (fração da vida do monstro removida) entra na escolha de loadout e de peça, para um conjunto que só vence junto se formar.
6. **Margem de vida das lutas: 30% → 15%** (decisão do operador), em todas as lutas. A vitória em 95% continua exigida.
7. Gear de conquista pode custar até o teto de treino do planejador (12 h); o comum continua em 150 ações.

## Alternativas consideradas

- **Um segundo planejador de gear:** rejeitada; o sistema existente foi reusado.
- **Manter a margem de 30%:** mesmo caçando, nenhum dos monstros medidos passava (venciam com 23–28% de vida).

## Consequências e limites medidos

- Antes da caça: 10 de 57 peças obteníveis (lutador nível 18). Com caça e margem 15%: `highway_patrol` (9,3 h) e `tanners_exchange` (11,3 h) ganham preço; `wolf` (carnivore, king_of_the_forest) e `skeleton` continuam sem.
- Escolha gulosa, peça a peça: pode não montar uma combinação que existe.
- Só simulação até aqui.
