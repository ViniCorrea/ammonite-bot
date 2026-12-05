# ADR-0019: Estimador de combate (`estimate_fight`) e seleção por gate de vitória (`best_fightable`)

- **Status:** Aceito
- **Data:** 2026-07-26 (registrado retroativamente: decisão tomada ao implementar o slice de combate)
- **Relacionado:** spec `2026-07-26-combate-cerebro-l1-l2-design`; ADR-0001 (papel Utility/planner), ADR-0004 (CPU livre), ADR-0013 (camadas incrementais), ADR-0014 (scoring da Utility — o gate de HP do `Candidate::Fight` estende o mesmo modelo de argmax)
- **Implementação:** ✅ `world/combat.rs` (`estimate_fight`), `world/knowledge.rs` (`best_fightable`). Evoluiu depois: o mesmo módulo tem um simulador com crítico sorteado e `win_probability` (Monte Carlo semeado), o que supera o "sem RNG, ignora crítico" abaixo; efeitos de combate no ADR-0022.

## Contexto

Combate é a primeira mecânica com **risco real**: diferente de coletar, uma luta pode ser **perdida**, e a API resolve o combate inteiro server-side numa única chamada (turnos, elementos, cap de 100 turnos) — não há como "abortar no meio". Isso significa que a inteligência do bot precisa morar **antes** da ação, na escolha de *qual* monstro atacar, não durante a luta. Sem um estimador, o cérebro só teria duas opções ruins: nunca lutar (desperdiça a mecânica) ou lutar às cegas (risco de derrota e possivelmente HP crítico).

A fórmula exata de redução de dano por resistência não está documentada com precisão pela API (a skill `combat.md` é qualitativa: "redução percentual pela resistência"). Era preciso decidir: (1) que **modelo** de combate usar para prever vitória sem gastar uma chamada de rede; (2) como tratar a incerteza da fórmula de dano; (3) como esse estimador **seleciona** o alvo entre vários monstros conhecidos.

## Decisão

1. **Estimador determinístico turno-a-turno, sem RNG** (`estimate_fight`, função pura sobre `CombatStats` + `Monster`):
   - Dano por turno em cada direção = soma element-wise `dmg(attack[e], res[e])` sobre os 4 elementos (fire/earth/water/air).
   - `dmg(attack, res) = round(attack * (1 - res/100)).max(0)` — fórmula linear v1, explicitamente marcada como **calibrável** contra o `FightData` de uma luta real (turns/final_hp como *ground-truth*), não como verdade final.
   - `turns_to_kill = ceil(mob.hp / dano_meu)`, `turns_to_die = ceil(me.hp / dano_dele)` (aritmética inteira, `(a + b - 1) / b`).
   - **Vitória** = `turns_to_kill <= turns_to_die && turns_to_kill <= 100` (respeita o cap de turnos da própria API).
   - **Guard de divisão por zero:** `dano_meu == 0` → derrota garantida (`turns_to_kill` seria infinito); `dano_dele == 0` → nunca morro (`turns_to_die = i32::MAX`). Sem o guard, `dano_meu == 0` faria `ceil(hp/0)` panicar.
   - `hp_final = me.hp - dano_dele * (turns_to_kill - 1)` na vitória: assume que **eu ataco primeiro**, então apanho `turns_to_kill - 1` vezes (não `turns_to_kill`) antes do golpe fatal no monstro — aproximação de iniciativa, documentada como limitação.
   - **Conservador de propósito:** ignora crítico e haste. Isso subestima meu próprio dano, então o estimador erra **para o lado seguro** (só considera vencível o que vence com folga real).

2. **`best_fightable` seleciona por gate de vitória, não por level cru:** espelha `best_gatherable`, mas troca o filtro `level <= cap` por `estimate_fight(me, mob).win`. Entre os monstros vencíveis, rankeia por **maior `mob.level`** (proxy de "mais XP"), desempate por tile mais perto. Um monstro mais perto porém invencível é **descartado**, nunca escolhido — o gate de vitória tem prioridade sobre distância.

## Alternativas consideradas

- **Simular a luta turno-a-turno com RNG** (crítico, variância de dano) — rejeitada: exigiria múltiplas simulações (Monte Carlo) para virar uma probabilidade, gastando CPU e complexidade sem necessidade — o bot é I/O-bound pelo cooldown (ADR-0004), mas a *complexidade cognitiva* de um estimador probabilístico não paga seu custo nesta fatia. Um estimador fechado (sem loop) é mais fácil de testar e de calibrar.
- **Rankear por level cru do monstro sem gate de vitória** (como `best_gatherable` faz com recursos) — rejeitada: coletar não tem risco de derrota; lutar tem. Ranquear sem checar `win` primeiro escolheria monstros inalcançáveis e devolveria derrotas ao personagem. O gate é o que torna `best_fightable` seguro por construção.
- **Chamar a API para "testar" a luta antes de decidir** — rejeitada: não existe endpoint de simulação; a única forma de saber o resultado é lutar de verdade (e pagar o cooldown/risco). O estimador puro existe exatamente para evitar essa viagem.
- **Fórmula de dano exponencial ou com breakpoints** (em vez de linear) — adiada: a skill do jogo não especifica a curva exata; sem dado real para calibrar contra, a forma mais simples (linear) é o ponto de partida honesto — trocável depois sem mexer no resto do estimador.
- **Ranking por loot-value/XP-por-turno** em vez de `mob.level` — desejável, fora de escopo: exigiria modelar `Monster.drops` e o `xp` do `FightData`, que já existem nos dados mas não são consumidos ainda. Registrado como evolução; `level` é o marcador desse débito.

## Consequências

**Positivas:**
- `estimate_fight` é uma função pura (sem rede, sem estado) — testável isolada com casos de vitória clara, derrota clara, borda exata (`turns_to_kill == turns_to_die`), e os dois ramos assimétricos do guard de divisão por zero.
- O erro sistemático do estimador (ignorar crítico/haste) empurra para o lado seguro: o bot pode recusar uma luta vencível de verdade, mas nunca é empurrado para uma derrota que o estimador não previu.
- `best_fightable` reaproveita exatamente o mesmo molde de `best_gatherable` (mesmo tie-break, mesma forma de retorno `Option<(String, (i32,i32))>`) — quem já entende um, entende o outro.
- L1 (`Candidate::Fight`) e L2 (`Fight` action/GOAP) consomem o mesmo estimador/índice — a lógica de "posso vencer?" não está duplicada em nenhuma camada de decisão.

**Negativas / trade-offs:**
- A fórmula `dmg` é uma hipótese não validada contra dado real — precisa de calibração manual pós-merge comparando `estimate_fight` contra o log (`turns`/`final_hp`) de uma luta ao vivo. Enquanto isso não roda, o coeficiente é uma aposta educada, não um fato medido.
- Ignorar crítico/haste é uma simplificação que pode fazer o bot **recusar** lutas que na prática venceria com folga (falso negativo) — aceitável como chão, pois o custo de um falso positivo (derrota real) é maior.
- `best_fightable` ranqueia por `level`, que mistura "vale a pena" com "dá XP" sem considerar tempo/risco/loot — proxy grosseiro, mesmo espírito do proxy já aceito em `best_gatherable`.
- Bônus de dano de equipamento (gear) não é modelado à parte — vem embutido nos `attack_e`/`res_e` que a API já reporta no `Character`, então é coberto "de graça", mas o estimador não sabe *decidir* trocar de gear (fora de escopo desta fatia).

**Notas:**
- O gate de HP do `Candidate::Fight` (`FIGHT_HP_FLOOR`, `brain/utility.rs`) é uma camada de segurança **adicional** e independente deste ADR: mesmo com `best_fightable` já garantindo `win == true` pelo HP atual, a L1 recusa **iniciar** uma luta se o HP já estiver abaixo do piso — pertence ao modelo de scoring de ADR-0014, não ao estimador em si.
