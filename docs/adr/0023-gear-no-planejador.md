# ADR-0023: O planejador precifica e busca o gear que vence um monstro

- **Status:** Aceito
- **Data:** 2026-12-04
- **Relacionado:** spec `2026-12-02-gear-pricing-design`; ADR-0019 (estimador de combate)
- **Implementação:** 🟡 Parcial. Feito: `brain::loadout::gear_plan`, preço em `planner::cost`, execução em `brain::achieve`. Falta: obter ingredientes que só caem de monstros.

## Contexto

Conquistas travadas por "falta gear" ficavam sem preço e sem passo: nunca saíam do fim do ranking.

## Decisão

1. **Reusar o sistema de gear existente**, medindo o ganho só contra o monstro da conquista e repetindo até a régua normal de combate passar.
2. **Preço** = ações das cadeias (com treino) × segundos de coleta; sem preço = nada que o bot saiba obter vence.
3. **Execução:** a meta de gear vira passos de conquista (coletar, fabricar, sacar, treinar, comprar); cumprida quando o que se possui já vence.

## Consequências e limites medidos

- O resolvedor **não luta por ingredientes**. Em 2026-12-04, com o lutador no nível 18, o bot sabia obter 10 de 57 peças fabricáveis; com todas as 57, `wolf`, `highwayman` e `flying_snake` seriam vencidos, com as 10, nenhum. As cinco conquistas travadas por gear continuam sem preço até existir a obtenção de drops.
- Escolha gulosa, peça a peça: uma combinação que só rende junta pode escapar (peça só defensiva numa luta perdida não conta ganho).
