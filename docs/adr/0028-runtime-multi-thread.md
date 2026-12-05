# ADR-0028: O runtime continua multi-thread

- **Status:** Aceito (substitui o [ADR-0008](0008-concorrencia-sem-paralelismo.md))
- **Data:** 2026-12-05
- **Relacionado:** ADR-0004 (I/O-bound), ADR-0029 (multi-personagem)
- **Implementação:** ✅ `#[tokio::main]` em `main.rs`; uma task por personagem em `supervisor.rs`.

## Contexto

O ADR-0008 decidiu uma task async por personagem num runtime `current_thread`, para não exigir `Send`. O multi-personagem foi construído com a task por personagem, mas sobre o runtime multi-thread padrão, e funciona assim.

## Decisão

Manter o runtime multi-thread (decisão do operador). A parte do ADR-0008 sobre uma task async por personagem continua valendo.

## Alternativas consideradas

- **Voltar para `current_thread`, como no ADR-0008:** mudança de código sem problema observado que ela resolva.

## Consequências

- Tudo o que cruza `tokio::spawn` precisa ser `Send`. Os clients continuam genéricos com `async fn` nativo: o `spawn` conhece o tipo concreto, e o compilador verifica o Future real.
- Estado compartilhado precisa ser `Send + Sync` (`Arc`, `tokio::sync::Mutex`).
- Cálculo de um personagem (resolvedor, simulador) pode rodar em paralelo com o de outro. O sistema continua I/O-bound (ADR-0004); isso não é o motivo da escolha.
