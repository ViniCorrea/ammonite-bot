# Architecture Decision Records (ADRs)

Registros das decisões de arquitetura do cérebro/automação do bot ArtifactsMMO. Cada ADR captura **uma decisão**, o **contexto** que a motivou, as **alternativas rejeitadas** (e por quê), e as **consequências**.

Formato inspirado no modelo de Michael Nygard. Estão em português por serem material de estudo do projeto.

Os documentos de design citados nos ADRs (`spec ...`, `design §...`) ficam em `docs/superpowers/`, que é local e não é versionado.

## Índice

| # | Decisão | Status | Implementação |
|---|---|---|---|
| [0001](0001-cerebro-hibrido-bdi.md) | Cérebro híbrido BDI (Utility + GOAP + Executor) como arquitetura de decisão | Aceito | ✅ |
| [0002](0002-goap-para-planejamento.md) | GOAP para o papel de planejamento | Aceito | ✅ |
| [0003](0003-sem-machine-learning.md) | Sem Machine Learning / Reinforcement Learning | Aceito | ♾️ |
| [0004](0004-filosofia-de-performance.md) | Filosofia de performance: I/O-bound, CPU livre, favorecer inteligência | Aceito | ♾️ |
| [0005](0005-estado-de-planejamento-struct-copy.md) | Estado de planejamento como struct `Copy` tipado | Aceito | ✅ |
| [0006](0006-acoes-como-trait-objects.md) | Ações GOAP como trait objects; planejamento síncrono, execução async | Aceito | ✅ |
| [0007](0007-planejador-astar-do-zero.md) | Planejador A\* do zero, busca pra frente | Aceito | ✅ |
| [0008](0008-concorrencia-sem-paralelismo.md) | Concorrência sem paralelismo: task async por personagem, runtime single-thread | Substituído por ADR-0028 | ⚠️ |
| [0009](0009-coordenacao-atores-canais.md) | Coordenação multi-personagem por atores + canais | Substituído por ADR-0029 | ⚠️ |
| [0010](0010-banco-sem-lock-servidor-autoritativo.md) | Banco compartilhado sem lock client-side (servidor autoritativo) | Aceito | 🟡 |
| [0011](0011-dataclient-actionclient-separados.md) | Separar `DataClient` e `ActionClient` | Aceito | ✅ |
| [0012](0012-dado-estatico-vs-dinamico.md) | Dado estático cacheado vs estado dinâmico relido (persistência em disco, sem DB) | Aceito (em parte substituído por ADR-0035) | 🟡 |
| [0013](0013-entrega-incremental-camadas.md) | Entrega incremental em camadas L0→L3 | Aceito | ✅ |
| [0014](0014-scoring-utility-l1.md) | Modelo de scoring da Utility (L1): rampas + argmax | Aceito | ✅ |
| [0015](0015-step-ir-executavel-lowering.md) | `Step` como IR executável e *lowering* `Action → Step` | Aceito | ✅ |
| [0016](0016-resiliencia-executor-retry.md) | Resiliência do Executor: classificação de erros + retry com backoff | Aceito | ✅ |
| [0017](0017-estrategia-testes-dois-niveis.md) | Estratégia de testes em dois níveis (mocks de trait + `wiremock`) | Aceito | ✅ |
| [0018](0018-politica-retry-rate-limit.md) | Política de retry para rate limit (429) na camada de transporte HTTP | Aceito | ✅ |
| [0019](0019-estimador-de-combate.md) | Estimador de combate (`estimate_fight`) e seleção por gate de vitória (`best_fightable`) | Aceito | ✅ |
| [0020](0020-bot-como-servidor-ui.md) | Bot como servidor da interface: crate `protocol`, snapshot + eventos por WebSocket, frontend pronto para web | Aceito | ✅ |
| [0021](0021-bot-como-servico-ocioso.md) | O bot é um serviço que sobe parado; Start/Stop pela interface | Aceito | ✅ |
| [0022](0022-efeitos-de-combate-com-autoconferencia.md) | Efeitos de combate (barreira, veneno) que o bot prova sozinho com uma luta real | Aceito | 🟡 |
| [0023](0023-gear-no-planejador.md) | O planejador precifica e busca o gear que vence um monstro | Aceito | 🟡 |
| [0024](0024-historico-de-decisoes.md) | O bot guarda o que pontuou e a interface desenha a decisão | Aceito | ✅ |
| [0025](0025-so-conquistas-alcancaveis.md) | Conquista com parte impossível não recebe trabalho direto; trocas só em ouro | Aceito | ✅ |
| [0026](0026-comida-no-lugar-do-descanso.md) | Comer no lugar de descansar; o banco abastece e um produtor cozinha | Aceito | ✅ |
| [0027](0027-registro-de-economia.md) | Registro de economia em arquivo, um por season, separado das decisões | Aceito (em parte substituído por ADR-0035) | ✅ |
| [0028](0028-runtime-multi-thread.md) | O runtime continua multi-thread | Aceito | ✅ |
| [0029](0029-multi-personagem-estado-compartilhado.md) | Multi-personagem por estado de conta compartilhado, papéis e quadro de pedidos | Aceito | ✅ |
| [0030](0030-planejador-de-conquistas.md) | O objetivo do bot são conquistas, ranqueadas por pontos por hora | Aceito | ✅ |
| [0031](0031-limites-de-gasto.md) | Gasto de ouro sem supervisão, com limites duros num guarda único | Aceito | ✅ |
| [0032](0032-resolvedor-de-cadeias-e-treino.md) | Cadeias profundas por um resolvedor sem estado, com treino de skill | Aceito | ✅ |
| [0033](0033-limitador-de-taxa-do-processo.md) | Um limitador de taxa por processo, a 79% dos limites | Aceito | ✅ |
| [0034](0034-logs-com-tracing.md) | Logs com `tracing`: texto para humanos e JSON para consulta | Aceito | ✅ |
| [0035](0035-historico-em-sqlite.md) | Histórico em SQLite, uma linha por ação, gravado por uma thread própria | Aceito | ✅ |
| [0036](0036-nome-ammonite.md) | O projeto passa a se chamar ammonite-bot | Aceito | 🟡 |
| [0037](0037-atualizacao-automatica-do-app.md) | O app Windows se atualiza por releases assinadas do GitHub | Aceito | ✅ |

## Status possíveis

Duas dimensões independentes: o **Status** é a validade *da decisão*; a **Implementação** é o quanto ela já virou código.

**Status** (validade da decisão):

- **Proposto** — em discussão
- **Aceito** — decidido e em vigor
- **Substituído por ADR-XXXX** — superado por decisão posterior
- **Descontinuado** — não se aplica mais

**Implementação** (realização em código):

- ✅ **Implementado** — a decisão está realizada no código
- 🟡 **Parcial** — parte feita; o ADR lista o que falta
- ⬜ **Pendente** — decidido, ainda não construído (tipicamente L3)
- ♾️ **Princípio** — decisão transversal/permanente, sem artefato único a "implementar"
- ⚠️ **Divergiu** — construído de outra forma; o ADR descreve a diferença
