# ADR-0009: Coordenação multi-personagem por atores + canais

- **Status:** Substituído por [ADR-0029](0029-multi-personagem-estado-compartilhado.md)
- **Data:** 2026-07-24
- **Relacionado:** design §9.2, §9.3 (Decisão A4.2/A4.3); ADR-0008 (execução), ADR-0010 (banco)
- **Implementação:** ⚠️ Divergiu. A coordenação existe, mas sem atores nem canais `mpsc`: os personagens dividem um `AccountState` atrás de um `tokio::sync::Mutex` (`brain/account.rs`, com closure síncrona para o lock nunca atravessar `.await`), o planejador de conquistas (`planner/`) distribui metas e há um quadro de pedidos (`brain/requests.rs`).

## Contexto

Na L3 os personagens precisam dividir trabalho de forma coordenada: um principal (combate) e outros de suporte (coleta/craft) que o alimentam. Duas perguntas: (1) *quem decide* a divisão de papéis; (2) *como* os personagens se comunicam.

## Decisão

- **Comunicação por troca de mensagens via canais** (`tokio::mpsc`) — **modelo de atores**: cada personagem é um ator com uma caixa de entrada; um **Coordenador** manda objetivos; os personagens reportam estado de volta. Sem estado mutável compartilhado.
- **Coordenação cresce em duas etapas:** **L3a** agentes independentes dividindo só o banco → **L3b** adiciona o Coordenador que atribui papéis.

## Alternativas consideradas

- **Estado compartilhado `Arc<Mutex<Mundo>>` / `RwLock`** — rejeitada: conceitualmente simples, mas contenção de lock, risco de deadlock, e briga com o borrow checker/runtime. O modelo de atores elimina data races *por construção*.
- **Agentes totalmente independentes, sem Coordenador (só L3a)** — não é rejeitada, é a **primeira etapa**. Mas sozinha não realiza "suporte alimenta o principal" de propósito; por isso o Coordenador é o norte (L3b).
- **Coordenador desde o início** — rejeitada como ponto de partida: viola a entrega incremental (ADR-0013); L3a já é útil e testável.

## Consequências

**Positivas:**
- Sem locks, sem data race por construção — a filosofia-bandeira de Rust ("compartilhe memória comunicando").
- Cada ator é isolado e testável; o Coordenador é uma peça substituível.
- Ensina ownership entre tasks e passagem de mensagens.

**Negativas / trade-offs:**
- Passagem de mensagens tem cerimônia (definir tipos de mensagem, canais). Aceitável e didático.
- Coordenação central pode virar gargalo de design se crescer demais — improvável com ~5 personagens.

**Notas — paralelos:**
- `Channel<T>` / Akka.NET (C#), `asyncio.Queue` (Python), `worker_threads`/`MessageChannel` (Node).
