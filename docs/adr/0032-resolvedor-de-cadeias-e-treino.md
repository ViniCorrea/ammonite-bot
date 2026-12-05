# ADR-0032: Cadeias profundas por um resolvedor sem estado, com treino de skill

- **Status:** Aceito
- **Data:** 2026-11-15 (registrado retroativamente em 2026-12-05)
- **Relacionado:** spec `2026-11-15-deep-crafting-design`; refina o ADR-0002 (GOAP) e o ADR-0007 (A\*); ADR-0023 (gear)
- **Implementação:** ✅ `world/resolver.rs`, `world/skills.rs`, `brain/training.rs`, `brain/budget.rs`.

## Contexto

A maioria dos itens fabricáveis precisa de dois ou três níveis de receita, e o A\* do GOAP encadeava um só. Estender a busca criaria um espaço de estados enorme, com planos que quebram à primeira surpresa.

## Decisão

1. **Resolver a cada tick só a próxima necessidade** de "produzir N de X": coletar, fabricar, sacar, caçar, comprar ou "bloqueado por skill". Recursivo, puro, sobre inventário e banco.
2. **Esforço em ações esperadas** da cadeia inteira, com teto de 150 por meta de gear.
3. **Treino** quando só a skill bloqueia: a atividade de mais XP por ação. No desenho original era só para gear; o papel e as conquistas passaram a usá-lo depois.
4. **Orçamento de ações por meta:** um passo que dá certo sem progredir não prende o personagem.

O GOAP continua para o que já fazia (`plan`, `plan-fight`, `craft-chain`).

## Alternativas consideradas

- **Estender o GOAP/A\* para cadeias profundas:** rejeitada pelos motivos do contexto.
- **Planejar lotes inteiros com estoque no banco:** mais frágil; só o cuidado com a capacidade do inventário foi aproveitado.

## Consequências

- Corrige-se sozinho: o estado é relido a cada tick.
- Não há plano completo para inspecionar; a tela de Decisões desenha a árvore à parte (ADR-0024).
- Há dois mecanismos de planejamento no projeto.
