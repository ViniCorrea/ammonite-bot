# ADR-0006: Ações GOAP como trait objects; planejamento síncrono, execução async

- **Status:** Aceito
- **Data:** 2026-07-24
- **Relacionado:** design §7.2 (Decisão A2); ADR-0002 (GOAP), ADR-0005 (estado), ADR-0011 (clients)
- **Implementação:** ✅ com refinamento — trait `Action` object-safe (`precondition`/`apply`/`cost`/`name`) em `brain/action.rs`; o planejador opera sobre `&[Box<dyn Action>]` gerados do `Knowledge`. **Refinamento não previsto aqui:** em vez de `execute` na própria `Action`, adotou-se `Action::lower() -> Step` (dado puro) + um Executor à parte que faz o `async` — uma etapa de *lowering* estilo compilador. Refinamento detalhado no [ADR-0015](0015-step-ir-executavel-lowering.md).

## Contexto

Cada ação do GOAP precisa expor quatro aspectos:

| Aspecto | Ideia de assinatura | Uso |
|---|---|---|
| pré-condição | `fn precondition(&self, s: &PlanState) -> bool` | planejador testa aplicabilidade |
| efeito | `fn apply(&self, s: PlanState) -> PlanState` | planejador **simula** (sem I/O) |
| custo | `fn cost(&self) -> u32` | A\* minimiza total (custo = segundos de cooldown) |
| execução | `async fn execute(&self, client…) -> Result<…>` | Executor faz a chamada **real** |

As ações são **numerosas e parametrizadas** (uma `mover_até` por local, uma `craftar` por receita, uma `lutar` por monstro), muitas deriváveis dos dados do jogo. Precisamos de uma representação Rust.

Complicador: `async fn` numa trait usada como `dyn` esbarra em *object safety*.

## Decisão

1. **Trait `Action` + trait objects (`Box<dyn Action>`)**, com as ações concretas **geradas a partir dos dados do jogo no startup**.
2. **Separar planejamento de execução:** os métodos de planejamento (`precondition`/`apply`/`cost`) são **síncronos e object-safe** — o planejador **nunca faz I/O, só simula**. O `async` (execução real) vive em outra camada (o Executor).

## Alternativas consideradas

- **Enum `Action { Move{..}, Gather{..}, Craft{..} }` + `match`** — rejeitada como forma primária: ação nova = mexer em todos os `match`; e ações parametrizadas/derivadas de dados incham o enum. Vantagem perdida: exaustividade e zero vtable. (Dispatch estático não se justifica aqui — ver abaixo.)
- **Data-driven puro (pré-cond/efeitos como listas de fatos interpretadas)** — o GOAP clássico. Rejeitada como primária por ser menos type-safe; trait objects dão flexibilidade parecida com checagem de tipos.
- **`async fn` nativo na trait mantendo trait objects** — inviável: quebra object safety. Alternativa seria o crate `async-trait` (faz `Box<dyn Future>`, aloca no heap por chamada) — desnecessário: separando planejamento (sync) de execução (async) o problema some.
- **Dispatch estático (genéricos), como no `GameClient`** — rejeitada *aqui*: o planejador itera sobre uma **lista heterogênea** de ações de tipos diferentes, desconhecidos até runtime → dispatch dinâmico é a escolha correta. (Contraponto consciente ao ADR-0011, onde estático vence porque só há um tipo real.)

## Consequências

**Positivas:**
- Escala para ações parametrizadas/geradas de dados.
- O planejador puro e síncrono testa-se exaustivamente **sem mock de rede** — grande vitória de testabilidade.
- Ensina *quando `dyn` é apropriado* (vs. o `GameClient` estático).
- **Elimina o `#[allow(async_fn_in_trait)]`** que incomodava: o planejador é síncrono; o async fica isolado no Executor.

**Negativas / trade-offs:**
- Trait objects usam vtable (dispatch dinâmico) — custo irrelevante aqui (ADR-0004) e o planejamento é in-memory.
- Gerar ações dos dados do jogo no startup exige um passo de construção. Aceitável.
