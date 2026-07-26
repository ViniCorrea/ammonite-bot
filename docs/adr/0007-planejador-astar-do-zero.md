# ADR-0007: Planejador A\* do zero, busca pra frente

- **Status:** Aceito
- **Data:** 2026-07-24
- **Relacionado:** design §8.1 (Decisão A3); ADR-0002 (GOAP), ADR-0005 (estado), ADR-0004 (performance)
- **Implementação:** ✅ `brain/planner.rs` — A\* pra frente escrito do zero: `Node` ordenado por f=g+h, `PlanState` (ADR-0005) como nó, heurística = (N−gathered)·custo, custo de aresta em cooldown-segundos, teto de nós como rede de segurança.

## Contexto

O GOAP (ADR-0002) precisa de um algoritmo de busca que, dado estado atual + objetivo + ações, ache a sequência. Mecanicamente é um **A\* sobre estados do mundo**:

- **nó** = `PlanState` (ADR-0005)
- **vizinhos** = para cada ação com `precondition` válida, `apply()` → sucessor; custo da aresta = `action.cost()`
- **objetivo** = predicado sobre o estado
- **heurística** = nº de condições do objetivo ainda não satisfeitas

Duas escolhas: (1) implementar vs. usar crate; (2) direção da busca.

## Decisão

- **Implementar A\* do zero** (~100 linhas).
- **Busca pra frente** (do estado atual em direção ao objetivo).
- **Heurística** = contagem de condições do objetivo não satisfeitas (barata, admissível-ish).
- **Custo da aresta = segundos de cooldown** da ação → o planejador minimiza tempo real de jogo.
- **Teto de nós/profundidade** como rede de segurança: sem plano → o cérebro escolhe outro objetivo.

## Alternativas consideradas

- **Usar o crate `pathfinding`** (A\* genérico pronto) — rejeitada como implementação primária: o A\* é o coração da inteligência e o ponto alto do aprendizado (é o que fazia o F.E.A.R. flanquear). Fica como referência para comparar depois.
- **Busca regressiva (do objetivo pra trás)** — a otimização que o F.E.A.R. usava: mais eficiente porque só considera ações *relevantes ao objetivo*. Rejeitada *por ora*: mais difícil de entender e implementar, e a ineficiência da busca pra frente **não custa nada aqui** (ADR-0004: CPU é de graça). Registrada como aprendizado futuro.
- **Sem heurística (Dijkstra) ou busca cega (BFS/DFS)** — rejeitada: a heurística de condições não satisfeitas é barata e melhora bastante a busca sem risco de perder otimalidade grosseiramente.

## Consequências

**Positivas:**
- Máximo aprendizado (busca informada implementada à mão).
- Custo = cooldown faz o planejador otimizar o que importa (tempo de jogo), não um custo abstrato.
- Teto de segurança evita loop infinito em objetivo impossível.

**Negativas / trade-offs:**
- Busca pra frente explora mais nós que a regressiva. Irrelevante (ADR-0004).
- Heurística por contagem pode não ser perfeitamente admissível em casos exóticos; aceitável — planos ótimos não são requisito, planos *bons* bastam.
