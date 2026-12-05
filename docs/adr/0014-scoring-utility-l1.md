# ADR-0014: Modelo de scoring da Utility (L1)

- **Status:** Aceito
- **Data:** 2026-07-26 (registrado retroativamente: decisão tomada ao implementar a L1)
- **Relacionado:** spec `2026-07-26-l1-utility-design`; ADR-0001 (papel Utility), ADR-0004 (CPU livre), ADR-0013 (camada L1)
- **Implementação:** ✅ `brain/utility.rs`. O modelo de score com argmax continua; o conjunto de candidatos e a ordem dos scores cresceram muito desde esta decisão (ver o README principal).

## Contexto

O papel de Utility do híbrido (ADR-0001) responde "o que eu quero agora?". Na L1, o repertório é pequeno — **Gather**, **Rest**, **Deposit** — mas já é preciso um mecanismo de escolha que **não** seja um encadeado de `if` e que sirva de *chão* para uma valoração mais rica (mais candidatos, histerese, valor dirigido a objetivo) sem reescrita.

Decisões concretas a tomar: (1) que **forma de função** dá a pontuação de cada candidato; (2) como **combinar/escolher** entre pontuações; (3) como **gerar** o pool de candidatos; (4) que **thresholds** usar.

## Decisão

1. **Score em [0,1] por candidato**, com o `0.5` como *baseline* ("tanto faz"):
   - `Gather` = **constante `0.5`** (baseline puro): sem objetivo modelado ainda, coletar é o "trabalho padrão" que perde de qualquer urgência real.
   - `Rest` = **rampa linear crescente** conforme o HP cai, cruzando `0.5` em `REST_HP = 0.35` (`ramp_below`).
   - `Deposit` = **rampa linear crescente** conforme o inventário enche, cruzando `0.5` em `DEPOSIT_FULL = 0.80` (`ramp_above`).
2. **Escolha por argmax** com desempate determinístico: `max_by` usando `f64::total_cmp` (à prova de `NaN`) e, em empate exato, uma **prioridade de tie-break** `Rest (3) > Deposit (2) > Gather (1)`. Scores `≤ 0` são descartados; sem candidato viável → `None` (idle).
3. **Candidatos gerados como `Iterator`** (sem `Vec`): `Rest` sempre; `Deposit` só se há banco conhecido; `Gather` só se há recurso coletável no nível. A ordem de emissão (Rest→Deposit→Gather) casa com o tie-break.
4. **Thresholds como `const`** nomeadas (`REST_HP`, `DEPOSIT_FULL`, `GATHER_SCORE`), fáceis de achar e ajustar.

## Alternativas consideradas

- **Encadeado de `if` (HP baixo? descansa; cheio? deposita; senão coleta)** — rejeitada: é o "amontoado de `if`" que o ADR-0001 recusa; não compõe nem rankeia, e cada regra nova é cirurgia. A rampa+argmax dá o *mesmo* comportamento hoje, mas extensível (é só somar candidatos).
- **Curva sigmoide/logística** em vez de rampa linear — rejeitada *por ora*: mais "bonita" (transição suave nas pontas), mas adiciona parâmetro (inclinação) e opacidade sem ganho observável nesta escala. A rampa linear com `clamp` é legível e suficiente; trocável depois sem mexer no resto.
- **Escolha estocástica (softmax / weighted-random)** — rejeitada: introduz não-determinismo que briga com testabilidade (ADR-0003 valoriza inspecionável/determinístico). Argmax é reproduzível.
- **Valor dirigido a objetivo para o Gather** (pontuar coletar pelo quanto aproxima de uma meta) — desejável no futuro, fora de escopo da L1: exige a meta existir. Registrado como evolução; o baseline constante é o marcador desse débito.
- **Dead-band / histerese** para amortecer churn Gather↔Deposit perto do threshold — adiada: real, mas é polimento; entra numa fatia própria.

## Consequências

**Positivas:**
- Comportamento emergente de 3 regras compostas, não scriptado; adicionar candidato = adicionar um braço do `Iterator` + um `score`.
- Determinístico e testável (a suíte fixa os cruzamentos em 0.35/0.80 e o tie-break).
- `total_cmp` elimina a classe de bug de ordenar `f64` com `NaN`.

**Negativas / trade-offs:**
- O baseline constante do Gather é *míope* (não sabe o que vale a pena coletar) — aceitável como chão, explicitamente marcado para evoluir.
- Thresholds mágicos hardcoded; viram config se a variedade de personagens exigir.

**Notas:**
- CPU é de graça aqui (ADR-0004): a escolha de `Iterator` sobre `Vec` é por elegância/menos-alocação didática, não por necessidade — anotado com `// PERF:` no código.
