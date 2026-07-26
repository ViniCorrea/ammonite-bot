# ADR-0013: Entrega incremental em camadas L0→L3

- **Status:** Aceito
- **Data:** 2026-07-24
- **Relacionado:** design §4; ADR-0001 (híbrido), ADR-0009 (coordenação)
- **Implementação:** 🟡 Em andamento — **L0, L2-plan e L1 entregues** (2026-07-25/26); **L3a/L3b pendentes**. Ver a coluna Status na tabela abaixo.

## Contexto

A visão completa (cérebro híbrido inteligente + multi-personagem coordenado) é um *sistema*, não uma feature. O usuário optou por **arquitetar tudo primeiro** (este conjunto de ADRs + o design doc) para treinar design de software, e só então implementar. Resta decidir **em que ordem construir**.

## Decisão

Construir em **camadas incrementais que acrescentam, sem reescrever** a anterior:

| Fatia | Constrói | Resultado | Status |
|---|---|---|---|
| **L0** | só o Executor, objetivo e plano fixos | roda plano fixo, espera cooldown, resiliente | ✅ Feito |
| **L2-plan** | + GOAP (plano derivado de objetivo fixo) | descobre o caminho sozinho | ✅ Feito |
| **L1** | + Utility (objetivo escolhido dinamicamente) | escolhe o que fazer | ✅ Feito |
| **L3a** | vários personagens independentes, dividindo o banco | equipe emergente | ⬜ Pendente |
| **L3b** | + Coordenador (atribui papéis) | equipe coordenada | ⬜ Pendente |

A ordem de *implementação* (Executor → GOAP → Utility) **não** segue a do *pipeline* (Utility → GOAP → Executor): constrói-se o chão primeiro. Cada fatia terá seu próprio spec + plano derivado deste norte.

## Alternativas consideradas

- **Big bang (implementar o sistema completo de uma vez)** — rejeitada: sem nada testável até o fim, risco alto, e some com o valor de aprendizado incremental.
- **Seguir a ordem do pipeline (Utility primeiro)** — rejeitada: o Utility escolhe entre objetivos que ainda não sabemos executar; construir o topo antes do chão dá nada rodando. O Executor (chão) é o que produz resultado imediato.
- **Multi-personagem primeiro (L3)** — rejeitada: coordenar personagens sem um cérebro que funcione para *um* é o telhado antes das paredes, e não há como testar a inteligência isolada.

## Consequências

**Positivas:**
- Cada fatia é entregável, testável e demonstrável isoladamente.
- Cada camada ensina um conceito de arquitetura distinto (laço de execução → busca → scoring → concorrência).
- O design pensado para "acrescentar sem reescrever" reduz retrabalho.

**Negativas / trade-offs:**
- Arquitetar tudo antes de codar tem o risco teórico de um design que a realidade desmente. Mitigado: é projeto de aprendizado sem prazo, e as fatias validam o design cedo (a L0 já exercita clientes, cooldown e erros reais).

**Notas:**
- Esta é a decisão de *processo* que emoldura todas as outras: os ADRs 0001–0012 descrevem o *quê*; este descreve a *ordem*.
