# ADR-0015: `Step` como IR executável e *lowering* `Action → Step`

- **Status:** Aceito
- **Data:** 2026-07-26 (registrado retroativamente: decisão tomada ao implementar a execução do GOAP)
- **Relacionado:** spec `2026-07-26-goap-execution-design`; **refina o ADR-0006** (ações), ADR-0008 (async isolado), ADR-0016 (executor)
- **Implementação:** ✅ `brain/step.rs` (enum), `brain/action.rs` (`Action::lower`), `brain/executor.rs`.

## Contexto

O ADR-0006 decidiu ações GOAP como `Box<dyn Action>` com planejamento síncrono e execução async, e **antecipou** um método `async fn execute(&self, client…)` na própria `Action`. Ao implementar a execução, apareceu uma tensão que o ADR-0006 não resolveu:

- Pôr o `async execute` na trait `Action` **ressuscita** o problema que o ADR-0006 queria evitar (`async fn` em trait usada como `dyn` → object-safety / `#[allow(async_fn_in_trait)]`), e acopla a *ação de planejamento* (dado in-memory, comparável, testável sem rede) ao *cliente de rede*.
- Além disso, a L1 (Utility) e o comando `live` precisam produzir ações executáveis **sem** passar pelo planejador GOAP — ou seja, o "o que executar" precisa existir independente de `Action`.

## Decisão

Introduzir um **primitivo executável separado**, o enum de dados puro **`Step`** (`Move`/`Gather`/`Rest`/`Deposit`), e uma etapa de **lowering**:

```
Utility (L1) ─┐
              ├─► Step (dado puro, sync) ─► Executor (async, faz I/O)
GOAP  (L2) ───┘   via Action::lower()
```

- `Action::lower(&self) -> Step` — cada ação de planejamento "abaixa" para o `Step` executável 1:1 (ponte L2→L0). **Não** há `execute` na `Action`.
- `Step` é inerte: sem async, sem rede. Todo o `async` vive no Executor (ADR-0016), que faz `match` sobre o `Step`.
- Ambos os produtores (o plano do GOAP e o `decide` da Utility) convergem para `Vec<Step>` / `Step`, a única linguagem que o Executor entende.

É a mesma separação **front-end → IR → back-end** de um compilador: `Action`/`Candidate` são o front-end (semântica de decisão), `Step` é a IR estável, o Executor é o back-end (efeitos colaterais).

## Alternativas consideradas

- **`async fn execute` na trait `Action`** (o esboço do ADR-0006) — rejeitada: reintroduz `async_fn_in_trait` em contexto `dyn`, acopla ação↔cliente, e não serviria à L1 (que não tem `Action`). O lowering para dado puro contorna tudo isso.
- **A Utility produzir `Box<dyn Action>` direto** (reusar o tipo do GOAP) — rejeitada: obrigaria a L1 a depender do vocabulário do planejador e a alocar no heap para ações triviais (Rest/Deposit) que nem passam por busca. `Step` é o denominador comum mais simples.
- **Executor casando sobre `Candidate`/`Action` em vez de `Step`** — rejeitada: amarraria o back-end a *dois* front-ends distintos; o `Step` os desacopla (adicionar um produtor novo não toca o Executor, e vice-versa).

## Consequências

**Positivas:**
- O planejador e a Utility permanecem **puros e síncronos**, testáveis sem mock de rede; o `async` fica num único lugar (Executor).
- Um só ponto de execução para *duas* origens de decisão (L1 e L2) — menos superfície, sem duplicar cooldown/retry.
- `Step` é `Clone + PartialEq`: planos viram `Vec<Step>` fáceis de comparar/asserir em teste e de imprimir no `plan` (dry-run).
- Ensina o padrão IR/lowering — um conceito de arquitetura concreto.

**Negativas / trade-offs:**
- Um tipo a mais (`Step`) e uma tradução `Action→Step`. Trivial (1:1 hoje) e o desacoplamento paga.
- O 1:1 atual entre `Action` e `Step` pode parecer redundante; a folga aparece quando uma `Action` de planejamento não mapear exatamente um `Step` (ex.: macro-ações), e quando produtores não-GOAP crescem.

**Notas:**
- Este ADR **não substitui** o ADR-0006; refina a parte "execução" dele. O ADR-0006 continua válido quanto a *ações de planejamento como trait objects*.
