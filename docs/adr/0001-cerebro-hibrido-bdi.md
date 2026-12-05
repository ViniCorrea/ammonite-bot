# ADR-0001: Cérebro híbrido BDI (Utility + GOAP + Executor)

- **Status:** Aceito
- **Data:** 2026-07-24
- **Relacionado:** design §3; ADR-0002 (GOAP), ADR-0003 (sem ML)
- **Implementação:** ✅ Os três papéis existem e compõem o pipeline: Executor (L0, `brain/executor.rs`), Planejador GOAP (L2, `brain/planner.rs`) e Utility (L1, `brain/utility.rs`). Os verbos (combate, craft, tasks, equipamento, mercado) e o multi-personagem entraram depois. A maioria das cadeias novas é derivada pelo resolvedor (`world/resolver.rs`), não pelo GOAP.

## Contexto

Queremos um cérebro que jogue sozinho e "pareça inteligente" — explicitamente **não** um amontoado de `if`. O jogo impõe dois tipos de problema bem diferentes ao mesmo tempo:

1. **Escolher o que fazer** entre vários objetivos que valem a pena (subir mineração? craftar gear? fazer uma task? depositar excedente?). É um problema de **valoração / trade-off**.
2. **Descobrir como fazer** um objetivo com cadeia de pré-requisitos (craftar espada → precisa de barras → precisa de minério → precisa minerar). É um problema de **busca / planejamento**.

Além disso, alguém precisa **executar** as ações respeitando o cooldown obrigatório.

Nenhum paradigma isolado resolve bem os três. Usar um só força "fingir" os papéis que ele não faz naturalmente — e é aí que o amontoado de `if` volta.

## Decisão

Adotar um **híbrido em três papéis que compõem um pipeline** (um BDI — Belief–Desire–Intention — pragmático):

| Papel | Paradigma | Pergunta que responde |
|---|---|---|
| Escolha de objetivo | **Utility AI** | "o que eu quero agora?" (Desejo) |
| Planejamento | **GOAP** | "como chego lá?" (Intenção) |
| Execução | laço simples | "faça, resiliente" |

Os três **não competem** (não há um juiz escolhendo entre eles); cada um atua num **estágio diferente**, e a saída de um alimenta o próximo. Um laço de deliberação relê as crenças e re-decide a cada ciclo — é aí que mora a inteligência (comportamento emergente, não scriptado).

## Alternativas consideradas

- **FSM / HFSM (máquina de estados)** — rejeitada como espinha dorsal: é o "amontoado de `if`" organizado; explode em transições (N estados → ~N²) e vira spaghetti ao crescer.
- **Só Behavior Tree** — rejeitada: excelente para *execução*, mas cadeias de craft têm que ser montadas à mão (não auto-derivadas) e cada item novo = cirurgia manual na árvore. Perde a mágica de auto-planejamento.
- **Só Utility AI** — rejeitada: é gulosa/míope (escolhe a melhor ação *agora*); não enxerga cadeias multi-passo onde os passos do meio têm utilidade imediata baixa (minerar minério só "compensa" ao craftar depois).
- **Só GOAP** — rejeitada: planeja *como*, mas não decide *o quê*; precisaria de um seletor de objetivo à parte, que reinventaria o Utility mal feito. Também é fraco com objetivos difusos de otimização.
- **BDI acadêmico formal** (frameworks JADE/Jason) — não adotado como framework: pesado e fora do ecossistema Rust. Adotamos o *modelo mental* BDI, implementado à mão.
- **Machine Learning / RL** — ver ADR-0003.

## Consequências

**Positivas:**
- Cada papel tem responsabilidade única, testável isoladamente (o planejador é puro; ver ADR-0006).
- Mapeia diretamente nas camadas incrementais L0→L3 (ver ADR-0013).
- Comportamento emergente e inteligente sem lógica scriptada.
- Ensina três conceitos de arquitetura distintos (scoring, busca, laço de execução).

**Negativas / trade-offs:**
- Mais peças que uma FSM simples. Mitigado pela entrega incremental: o Utility só entra quando a escolha de objetivo fica de fato interessante (YAGNI).

**Notas:**
- O nome formal do que montamos é BDI: Crenças (mundo via API) → Desejo (Utility) → Intenção (plano do GOAP) → ação (Executor).
