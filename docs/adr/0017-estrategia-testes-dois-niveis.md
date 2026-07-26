# ADR-0017: Estratégia de testes em dois níveis — mocks de trait + `wiremock`

- **Status:** Aceito
- **Data:** 2026-07-26 (registrado retroativamente: prática consolidada ao longo das fatias L0–L1)
- **Relacionado:** ADR-0011 (Data/ActionClient), ADR-0006 (planejador puro), ADR-0003 (determinismo/testabilidade)
- **Implementação:** ✅ `client/mock.rs` (`MockGameClient`/`MockDataClient`, `#[cfg(test)]`); `tests/*.rs` (integração com `wiremock`).

## Contexto

O código tem duas naturezas bem diferentes a testar, e cada ação real custa cooldown + rede (não dá para testar contra a API de verdade num loop):

1. **Lógica de decisão/orquestração** — planejador, Utility, Executor, handlers do REPL. Depende do *comportamento* das traits `ActionClient`/`DataClient` (ADR-0011), não do protocolo HTTP. Precisa de testes **rápidos, determinísticos, muitos**.
2. **A borda HTTP em si** — o `HttpGameClient`: montar URL/headers, serializar corpo, desserializar resposta, e **mapear status → `GameError`** (`499`→`OnCooldown`, `490`→`AlreadyAtDestination`, etc.). Só se testa de verdade exercitando um servidor HTTP.

Um único estilo de teste serviria mal os dois: mock de trait não prova o parsing HTTP; servidor HTTP em todo teste de lógica é lento e ruidoso.

## Decisão

Testar em **dois níveis, com a fronteira nas traits de cliente**:

- **Testes unitários (dentro de `src/`, `#[cfg(test)]`):** dublês de trait **feitos à mão** — `MockGameClient`/`MockDataClient` — que implementam `ActionClient`/`DataClient` devolvendo respostas enfileiradas. São `pub(crate)`, visíveis só ao crate. Cobrem decisão/orquestração sem tocar a rede.
- **Testes de integração (em `tests/`):** **`wiremock`** sobe um `MockServer` HTTP real; o `HttpGameClient` aponta para ele. Cobrem a borda: parsing, headers, e o mapeamento de status→erro. (`tempfile` cobre o cache em disco do `world/`.)

## Alternativas consideradas

- **Só `wiremock` (tudo via HTTP)** — rejeitada: cada teste de lógica pagaria setup de servidor + I/O local, ficando lento; e testar regras de decisão através do protocolo HTTP acopla o teste a detalhes irrelevantes para aquela regra.
- **Só mocks de trait (sem `wiremock`)** — rejeitada: **nunca** exercitaria o `HttpGameClient` real — justamente onde moram os bugs de serialização e de mapeamento de código de erro (o `code`, não o status, conforme CLAUDE.md). Ficaria um ponto cego perigoso.
- **Crate de mock automático (`mockall`)** — rejeitada: gera mocks por macro, mas as traits são pequenas e os dublês à mão são triviais, legíveis e didáticos (mostram exatamente o contrato). Menos dependência e mágica; alinhado ao objetivo de aprendizado.

## Consequências

**Positivas:**
- Testes de lógica rápidos e determinísticos (ADR-0003); a borda HTTP tem cobertura real onde importa.
- A fronteira de teste coincide com a fronteira de arquitetura (as traits do ADR-0011) — cada nível testa o que aquele nível deve garantir.
- Mocks à mão documentam o contrato das traits melhor que macros.

**Negativas / trade-offs:**
- Dois estilos para manter, e os dublês à mão crescem com a superfície das traits (aceitável enquanto pequenas; reavaliar `mockall` se explodirem).
- `MockGameClient` ser `pub(crate)` impede reúso pelos testes de integração em `tests/` (que são um crate externo) — de propósito: aquele nível usa `wiremock`.

**Notas:**
- Regra prática: **se o teste se importa com "que decisão o código toma", use mock de trait; se com "o HTTP está certo", use `wiremock`.**
