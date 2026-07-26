# ADR-0011: Separar `DataClient` e `ActionClient`

- **Status:** Aceito
- **Data:** 2026-07-24
- **Relacionado:** design §6 (Tier B-6); ADR-0006 (ações), ADR-0012 (estado)
- **Implementação:** ✅ `ActionClient` e `DataClient` separados em `client/mod.rs`; ambos implementados por `HttpGameClient` (`client/http.rs`) e por mocks distintos (`MockGameClient`/`MockDataClient`). Nota consciente registrada no código: `get_character` ficou no `ActionClient` (estado volátil do personagem), não no `DataClient` (catálogo estático do mundo).

## Contexto

Hoje existe uma trait única `GameClient` com os três métodos iniciais (`get_character`, `move`, `gather`). Conforme o cérebro cresce, a superfície da API se expande muito: GETs de dados do mundo (itens, mapas, recursos, monstros, receitas) e POSTs de ação do personagem (mover, coletar, lutar, descansar, craftar, banco, equipar…).

Deixar tudo numa trait só a tornaria enorme e acoplaria consumidores a métodos que não usam.

## Decisão

Quebrar por responsabilidade em duas traits:

- **`DataClient`** — GETs do mundo (dados estáticos e consultas).
- **`ActionClient`** — POSTs de ação do personagem (cada um retorna resultado + `cooldown`).

`HttpGameClient` implementa ambas; os mocks de teste também. Mantém-se o padrão de **genéricos / dispatch estático** já em uso.

## Alternativas consideradas

- **Manter uma trait única `GameClient`** — rejeitada: violaria a segregação de interface; o planejador/carregador de conhecimento (que só lê dados) dependeria de métodos de ação, e o Executor (que só age) de métodos de dados. Trait gigante é difícil de mockar por partes.
- **Uma trait por endpoint** (granularidade máxima) — rejeitada: cerimônia excessiva sem ganho; duas traits por *tipo de responsabilidade* é o ponto certo.
- **Trocar para `dyn` clients** — rejeitada: só há um tipo real (`HttpGameClient`) + mocks; dispatch estático (genéricos) continua sendo a escolha certa aqui — contraste consciente com as ações (ADR-0006), onde `dyn` se justifica pela heterogeneidade.

## Consequências

**Positivas:**
- Segregação de interface: cada consumidor depende só do que usa (planejamento → `DataClient`; execução → `ActionClient`).
- Testes mais simples: mocka-se só a trait relevante.
- Mantém a otimização de I/O que importa: um `reqwest::Client` reusado (keep-alive).

**Negativas / trade-offs:**
- Duas traits para implementar em vez de uma. Trivial, e o `HttpGameClient` centraliza a implementação.
