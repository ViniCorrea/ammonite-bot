# ADR-0002: GOAP para o papel de planejamento

- **Status:** Aceito
- **Data:** 2026-07-24
- **Relacionado:** design §3, §8.1; ADR-0001 (híbrido), ADR-0006 (ações), ADR-0007 (A\*)
- **Implementação:** ✅ `brain/planner.rs` (`plan` genérico + `plan_gather`). Hoje resolve só o objetivo "coletar N de um recurso"; a estrutura (ações pré-cond/efeito + A\*) já é geral e cresce com verbos novos.

## Contexto

No híbrido (ADR-0001), o papel de **planejamento** ("dado um objetivo, ache a sequência de ações que o realiza, respeitando pré-requisitos") pode ser preenchido por diferentes técnicas de planejamento. Precisamos escolher qual.

O jogo tem um **grafo de dependências** claro (receitas → materiais → coleta → localização), então o planejamento é central, não acessório.

## Decisão

Usar **GOAP** (Goal-Oriented Action Planning): ações declaram **pré-condições** e **efeitos**; um planejador faz busca (A\*) sobre estados do mundo até alcançar o objetivo. Ver ADR-0007 para o algoritmo.

## Alternativas consideradas

- **HTN (Hierarchical Task Network)** — alternativa forte, *não descartada para o futuro*. Em vez de buscar do zero, decompõe tarefas em subtarefas via "métodos" definidos pelo designer. É mais **controlável e previsível** e domina jogos comerciais recentes. Rejeitada *por ora* por dois motivos: (1) afinidade do usuário com o F.E.A.R., que popularizou o GOAP — motivação de aprendizado conta; (2) GOAP "descobre" planos que não prevemos (mais mágico), o que é didaticamente atraente. Registrada como exploração futura.
- **Behavior Tree com sequências à mão** — rejeitada: sem auto-planejamento; cadeias escritas manualmente (ver ADR-0001).
- **Planejadores clássicos PDDL / SAT** — rejeitados: acadêmicos e pesados; GOAP e HTN são os descendentes práticos para jogos.
- **Data-driven puro (ações/efeitos como dados interpretados)** — o "GOAP clássico" do F.E.A.R. é assim. Não adotado como forma *primária* de modelagem por ser menos type-safe em Rust; adotamos trait objects (ADR-0006), que dá boa parte da flexibilidade com checagem de tipos.

## Consequências

**Positivas:**
- Auto-derivação de cadeias de pré-requisito (ex.: craftar item → minerar → refinar → mover → craftar) sem código específico por objetivo.
- Casa com o modelo de ações pré-condição/efeito (ADR-0006).
- Alto valor de aprendizado (é o coração da inteligência do F.E.A.R.).

**Negativas / trade-offs:**
- Busca pode explodir se o estado for mal modelado — mitigado pelo estado enxuto (ADR-0005) e teto de nós (ADR-0007).
- Menos controle direto sobre *como* o objetivo é atingido que o HTN (o planejador pode achar caminhos inesperados). Aceitável e até desejável aqui.

**Notas:**
- "CPU é de graça" (ADR-0004) remove qualquer pressão de performance sobre o planejador — podemos até simular planos concorrentes (lookahead).
