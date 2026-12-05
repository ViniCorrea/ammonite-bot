# ADR-0025: Conquista com uma parte impossível não recebe trabalho direto; trocas só em ouro

- **Status:** Aceito
- **Data:** 2026-12-05
- **Relacionado:** ADR-0023 (gear no planejador)
- **Implementação:** ✅ Implementado: `planner::rank` (distribuição) e `planner::cost` (`npc_buy`, `npc_sell`).

## Contexto

`tanners_exchange` pede duas compras no alfaiate, pagas com couro (não ouro). Uma delas era impossível (nada que o bot saiba obter vence `flying_snake`), e mesmo assim a outra metade era distribuída. O personagem nunca conseguia dar um passo, porque a L1 só compra com ouro; o log registrou a meta travada 49 vezes.

## Decisão

1. **Uma conquista com algum objetivo sem preço** só recebe o que serve para tudo: nivelar personagem e treinar skill. Nada de coleta, compra, luta, tarefa ou busca de gear para ela. Uma fixação manual do operador continua valendo.
2. **Compra e venda em NPC só têm preço em ouro.** Oferta só em outra moeda vira `Unsupported`.

## Alternativas consideradas

(Reconstruídas do contexto deste ADR; não houve spec.)

- **Continuar distribuindo a parte com preço:** era o comportamento anterior, e prendeu um personagem numa meta que ele não conseguia avançar.
- **Pagar trocas com itens:** o bot ainda não sabe; essas ofertas ficam sem preço.

## Consequências

- O progresso adiantado se perde como opção: se o bloqueio sumir, a parte começa do zero, com o mesmo custo de antes.
- Conquistas que pedem troca por itens ficam sem preço até o bot saber pagar com itens.
