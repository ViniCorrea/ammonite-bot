# ADR-0004: Filosofia de performance — I/O-bound, CPU livre, favorecer inteligência

- **Status:** Aceito
- **Data:** 2026-07-24
- **Relacionado:** design §2.1; ADR-0005 (estado), ADR-0008 (concorrência); memória `project-cpu-budget-cooldown`, `feedback-perf-annotations`
- **Implementação:** ♾️ Princípio transversal em vigor — anotações `// PERF:` com o *porquê* presentes no código (ex.: `brain/utility.rs`, `brain/action.rs`, `main.rs`); `reqwest::Client` reusado (keep-alive), a única otimização de I/O que de fato importa.

## Contexto

Toda ação do jogo força um cooldown antes da próxima (5s/tile de movimento, ~30s de coleta, 2s/turno de combate, etc.). Consequência: o bot passa quase todo o tempo de relógio **esperando**, não **calculando**.

Ao mesmo tempo, o projeto tem objetivo didático de performance — treinar o olho para otimização.

Há uma tensão aparente: otimizar CPU vs. gastar CPU para ser mais esperto.

## Decisão

Estabelecer como **princípio transversal**:

1. O sistema é **I/O-bound de ponta a ponta**; **tempo de CPU entre ações é efetivamente de graça**.
2. Na dúvida entre *mais esperto porém mais caro* e *mais rápido porém mais burro*, **escolher o esperto**.
3. Otimização de CPU neste projeto é **pedagógica** (anotações `// PERF:` para treinar o olho), **não** uma necessidade — e **nunca** se troca inteligência ou clareza por velocidade de CPU que não precisamos.

## Alternativas consideradas

- **Tratar performance de CPU como objetivo real** (otimizar alocações/cópias no caminho de decisão) — rejeitada: um planejador que expande milhares de nós em dezenas de ms é invisível diante de um cooldown de 5–30s. Otimizar essa latência não compra nada.
- **Ignorar performance completamente** — rejeitada: contraria o objetivo de aprendizado. Continuamos anotando os pontos otimizáveis com o *porquê*, só não sacrificando design por eles.

## Consequências

**Positivas:**
- Libera decisões de arquitetura na direção de *mais inteligência*: horizontes de busca profundos, lookahead simulando planos concorrentes, simulação de combate antes de engajar, re-planejamento frequente.
- Simplifica a concorrência: single-thread basta (ADR-0008).
- Corrige a justificativa de decisões como ADR-0005 (o estado enxuto é por *correção/tratabilidade*, não latência).

**Negativas / trade-offs:**
- É preciso disciplina para não "otimizar por reflexo". As anotações `// PERF:` explicitam que a otimização é pedagógica.

**Notas:**
- A única otimização de I/O que *de fato* importa está aplicada: reúso do `reqwest::Client` (keep-alive TCP+TLS).
