# ADR-0008: Concorrência sem paralelismo — task async por personagem, runtime single-thread

- **Status:** Aceito
- **Data:** 2026-07-24
- **Relacionado:** design §9.1 (Decisão A4.1); ADR-0004 (I/O-bound), ADR-0006 (async isolado), ADR-0009 (coordenação)
- **Implementação:** ⬜ Pendente (L3) — só há 1 personagem, sem `tokio::spawn` por personagem. **Divergência a acertar na L3:** `main.rs` ainda usa `#[tokio::main]` *default* (multi-thread), não o `current_thread` decidido aqui. Inofensivo por ora (nenhum `spawn` cross-thread; loop single-task gated por cooldown, daí o `#[allow(async_fn_in_trait)]` sem `Send`), mas o flavor single-thread + task-por-personagem só entram com o multi-personagem.

## Contexto

Na L3, vários personagens (a conta tem até ~5) jogam ao mesmo tempo. Precisamos de um modelo de execução para rodá-los concorrentemente.

Observação central: cada personagem passa ~99% do tempo **esperando cooldown** (I/O-bound, ADR-0004). Eles esperam juntos; não *calculam* juntos.

## Decisão

- **Uma task async por personagem** (`tokio::spawn`), cada uma rodando seu laço de deliberação.
- **Runtime single-thread** (`#[tokio::main(flavor = "current_thread")]`).

Isto é **concorrência** (muitas tarefas no ar, revezando) **sem paralelismo** (não precisamos de várias CPUs calculando).

## Alternativas consideradas

- **Uma thread do SO por personagem** — funciona (são poucos), mas desperdiça recursos e some com a lição de async. Rejeitada.
- **Runtime multi-thread do tokio** (o padrão do `#[tokio::main]`) — rejeitada: introduz `Send` bounds em tudo (futures e trait objects `Action` precisariam ser `Send`, ressuscitando o `#[allow(async_fn_in_trait)]`) sem ganho — somos I/O-bound, paralelismo real não ajuda.
- **Processos separados por personagem** — rejeitada: overkill e sem memória compartilhada para coordenar (o Coordenador precisa falar com todos).

## Consequências

**Positivas:**
- N personagens concorrentes sem N threads — o coração do modelo async.
- Single-thread → tasks não migram entre threads → **`Send` não é exigido**; trait objects `Action` e futures ficam livres de `Send`, e o `#[allow(async_fn_in_trait)]` some de vez.
- Simplicidade: sem sincronização de memória entre threads.

**Negativas / trade-offs:**
- Nenhum paralelismo real de CPU. Irrelevante (ADR-0004). Se um dia fosse necessário (não é), o gatilho seria reintroduzir `Send` e trocar o flavor do runtime.

**Notas — paralelos:**
- Mesmo insight do event loop do Node (single-thread, milhares de conexões I/O) e do `asyncio` do Python. O tokio multi-thread (que evitamos) é mais parecido com `async/await` sobre thread pool do C#.
