![AMMOnite](docs/assets/logo.png)

# ammonite-bot

**Five characters, one shell. A bot for ArtifactsMMO.**

Cliente/bot em **Rust** para o jogo [ArtifactsMMO](https://artifactsmmo.com) — um MMO controlado 100% por API HTTP, onde personagens coletam, lutam, fabricam e negociam sob um cooldown obrigatório entre ações.

Este é, antes de tudo, um **projeto de aprendizado de Rust** com foco em design de software e performance. A automação do jogo é o pretexto; a meta real é construir um sistema não-trivial, camada por camada, tomando (e documentando) decisões de arquitetura de verdade.

> **Idioma:** documentação e comentários de código estão em português por serem material de estudo. Identificadores e mensagens de API seguem o inglês do domínio do jogo.

---

## Objetivo final

**Ganhar uma season futura do ArtifactsMMO** — explicitamente *não* a que está rodando agora, mas uma posterior, para a qual o bot está sendo construído.

A filosofia é deliberadamente incremental: começar simples e tornar o sistema **progressivamente mais inteligente, fatia por fatia**. Cada decisão de design é pensada como *"o chão do que isto vai virar"*, não a forma final. Sempre que uma fatia modela algo de forma crua (ex.: coleta determinística, objetivo único), isso é registrado como limitação conhecida a revisitar — preferindo costuras que uma camada mais esperta consiga estender **sem reescrever**.

---

## Arquitetura em duas dimensões

O status do projeto se lê em **dois eixos independentes**. É importante não confundi-los:

1. **Camadas do cérebro** (L0→L3) — *quão inteligente* é a tomada de decisão.
2. **Cobertura de mecânicas** (verbos do jogo) — *quantas coisas* o bot sabe fazer.

Hoje o bot joga até 5 personagens da mesma conta: um planejador de conquistas dá metas a cada um, a L1 decide a cada tick (coleta, combate, crafting, banco, tasks, equipamento, comida e mercado) e uma interface mostra a frota e permite guiá-la.

### Eixo 1 — Camadas do cérebro

Arquitetura híbrida BDI (ver [ADR-0001](docs/adr/0001-cerebro-hibrido-bdi.md)). No *pipeline* de decisão, o fluxo é `L1 Utility → L2 Planner → L0 Executor`; a *ordem de construção* foi o inverso (o chão primeiro), conforme [ADR-0013](docs/adr/0013-entrega-incremental-camadas.md).

| Camada | Papel | Onde | Status |
|--------|-------|------|--------|
| **L0 — Executor** | Traduz cada `Step` (dado puro) em chamada async; respeita cooldown; resiliente a erro | `src/brain/executor.rs`, `src/brain/step.rs` | ✅ Feito |
| **L2 — Planner (GOAP)** | A\* do zero: deriva um `Vec<Step>` a partir de um objetivo | `src/brain/planner.rs`, `plan_state.rs`, `action.rs` | ✅ Feito |
| **L1 — Utility** | Pontua candidatos e escolhe *o que querer* por argmax | `src/brain/utility.rs` | ✅ Feito |
| **L3a — Multi-personagem** | Uma task tokio por personagem, dividindo banco, ouro, ordens e limite de taxa | `src/supervisor.rs`, `src/brain/account.rs` | ✅ Feito |
| **L3b — Coordenação** | Planejador de conquistas distribui metas; quadro de pedidos liga quem precisa a quem produz | `src/planner/`, `src/brain/achieve.rs`, `src/brain/requests.rs` | ✅ Feito (por estado compartilhado, não por atores; ver [ADR-0029](docs/adr/0029-multi-personagem-estado-compartilhado.md)) |

### Eixo 2 — Cobertura de mecânicas do jogo

| Verbo / sistema | Ação de baixo nível | Modelado no `Knowledge` | Candidato na Utility | Status |
|-----------------|---------------------|-------------------------|----------------------|--------|
| **Mover** | `game::move_to` | tiles indexados | (implícito) | ✅ |
| **Coletar (gather)** | `game::gather` | recursos + tiles + `best_gatherable` | `Candidate::Gather` | ✅ |
| **Descansar (rest)** | `game::rest` | — | `Candidate::Rest` | ✅ |
| **Depositar no banco** | `game::deposit` (mantém o `tasks_coin` no inventário — tasks de item precisam dele na mão) | `nearest_bank` | `Candidate::Deposit` | ✅ |
| **Sacar do banco (withdraw)** | `game::withdraw`, `game::withdraw_many` | — (estado de conta, lido ao vivo) | `Candidate::Withdraw` | ✅ |
| **Combate (fight)** | `game::fight` | monstros + `best_fightable` ([ADR-0019](docs/adr/0019-estimador-de-combate.md)) | `Candidate::Fight` (L1) + `Fight` action (L2) | ✅ |
| **Crafting** | `game::craft` | itens/receitas + `recipe`, `tiles_for_item_drop`, `workshop_tiles` | `Candidate::Craft` (L1) + `plan_craft`/`craft-chain` (L2, encadeamento de 1 nível: coleta → craft intermediário → craft alvo) | ✅ |
| **Reciclar (recycle)** | `game::recycle` | receitas | `Candidate::Achieve` (só como passo de conquista) | 🟡 |
| **Usar item (use)** | `game::use_item` | itens | passo do `Rest` (comida) e `Candidate::Achieve`; `Candidate::FoodRestock` abastece | 🟨 |
| **Equipamento** | `game::equip`, `game::unequip` (com quantidade de utility) | **16 slots** + `Item.effects`/`conditions`; `build_pool` (vestido + inventário + banco), `best_loadout` guiado pelo **simulador de combate** (semente gulosa + hill-climb, histerese de 5% que também aceita a troca que cruza o limiar de vitória segura), `potential_target` (alvo pelo melhor gear possuído, com gate de Monte Carlo P(vitória) ≥ 0,95; monstros com `effects` não simulados ficam de fora), `best_gear_goal` (aquisição de gear por cadeias de craft de **qualquer profundidade** + treino de skill, custo em ações esperadas com teto de 150) | `Candidate::EquipLoadout` (aplica o loadout completo, sacando do banco se preciso; equip recusado → skip-list; troca exige espaço no inventário — 497 ao vivo) + `Candidate::GearGather`/`GearCraft`/`GearWithdraw`/`Train` (próximo passo do resolvedor, ver abaixo) + **feedback de luta perdida** (par monstro × assinatura do gear sai da escolha; quantidade de poção não conta) | ✅ (verificado ao vivo: troca de equip em slot ocupado, unequip, 497 com inventário cheio; **não** verificado: saque de gear do banco, utilities/poções, derrota real) |
| **Tasks (Tasksmaster)** | `game::task_new`, `game::task_complete` | mestres (`task_master_tile`) + `fight_target` | `Candidate::AcceptTask`/`CompleteTask` + luta mira o monstro da task (monstros e **itens**: viabilidade por skill, entrega em lotes, cancela inviável; perfil via `AMMONITE_TASK_TYPES`) | ✅ (itens: sem verificação ao vivo) |
| **Grand Exchange (economia)** | `game::ge_buy`/`ge_create_sell_order`/`ge_cancel`, `npc_buy`/`npc_sell`, ouro no banco | `world::market::Market` (book do GE sem as ordens da própria conta, histórico, tabela dos NPCs, tiles do GE/NPCs); `brain::economy` (refresh a cada 20 ticks, gasto do dia, skip-list) | `Candidate::BuyItem` (passo da meta de gear quando comprar sai mais barato que fabricar) + `SellSurplus` + `CancelStaleOrder` (ver "Economia" abaixo) | 🟨 (verificado ao vivo: compra no GE entra no inventário, cancelar devolve ao inventário, sem taxas, códigos 598/404/434/492/435/478/460, venda pelo bot no GE; **não** verificado: compra decidida pelo bot, cancelamento de ordem velha, venda ao NPC pelo bot) |

`🟡` = decidido só em parte dos casos. `🟨` = decidido, com verificação ao vivo incompleta.

`resources`, `maps`, `monsters` e `items` são cacheados em disco e indexados no `Knowledge`; NPCs, mercado, conquistas e eventos são lidos pela rede conforme o uso. Ainda não são modelados: raids, o altar de oferendas da season 9, `give` (itens/ouro entre personagens), resgate de itens pendentes, `transition` (portas/escadas) e ordens de compra decididas pelo bot.

---

## O que existe hoje, módulo a módulo

```
src/
├── main.rs           # boot: .env, modos (REPL / verify / plan / live), cliente, Knowledge
├── lib.rs            # declaração dos módulos
├── models.rs         # DTOs de personagem/cooldown/resposta de ação (serde)
├── game.rs           # ações de alto nível (mover, coletar, lutar, craftar, banco, equipar,
│                     #   tasks, GE, NPC, usar, reciclar) + wait_for_cooldown
├── gear.rs           # 16 slots, Loadout, GearStats, condições de uso, gear_signature
├── repl.rs           # REPL interativo e o laço `live`
├── logging/          # log com `tracing`: texto, JSON e feed da UI (ver "Logs")
├── history/          # histórico em SQLite: esquema e thread de gravação (ver "Histórico")
├── verify.rs         # modo `verify`: checagem de contrato somente-leitura
├── plan_report.rs    # modo `plan`: relatório somente-leitura do planejador de conquistas
├── supervisor.rs     # uma task por personagem, reinício com backoff
├── fleet.rs          # interruptor Start/Stop da frota
├── client/           # rede: traits ActionClient/DataClient, HttpGameClient, mocks,
│                     #   GameError tipado, limitador de taxa, captura das respostas
├── world/            # conhecimento do mundo e regras puras: Knowledge, cache e loader,
│                     #   combat (simulador), effects e judge, resolver de receitas,
│                     #   skills (XP), market (limites de gasto), scenery (cenas da UI)
├── planner/          # planejador de conquistas: custo, pontos por hora, distribuição
│                     #   e calibração pelo progresso medido
├── brain/            # decisão: utility (L1), executor (L0), planner/action/plan_state/step
│                     #   (L2), account (estado de conta), profile (papéis), loadout,
│                     #   training, economy, selling, requests, achieve, food, proof,
│                     #   budget, control, trace, ledger*
├── telemetry/        # estado e eventos publicados para a interface
└── server/           # HTTP + WebSocket da interface
protocol/             # tipos do fio (serde + ts-rs), versão do protocolo
ui/                   # interface React/TypeScript + app Windows (Tauri), ver ui/README.md
deploy/               # unit do systemd
```

**Resumo em uma frase:** o bot joga uma frota de até 5 personagens, cada um com um papel e uma meta de conquista, escolhendo a cada tick por utilidade entre coletar, lutar (só lutas que o simulador dá como vencíveis), fabricar, usar o banco, fazer tasks, trocar de equipamento, comer, comprar e vender; o A\* da L2 segue encadeando só **1 nível** de receita (cadeias profundas são do resolvedor usado pela L1).

### Planejador de conquistas (slice 6)

O objetivo do bot são os **pontos de conquista** da conta. A cada período, `planner::plan` estima o custo de cada objetivo, ranqueia as conquistas por pontos por hora e dá uma meta a cada personagem; a L1 a transforma em candidatos (`Candidate::Achieve`). Conquista com algum objetivo sem preço não recebe trabalho direto ([ADR-0025](docs/adr/0025-so-conquistas-alcancaveis.md)). `cargo run -- plan` imprime o plano sem executar nada (só `GET`s).

### Gear por cadeias profundas e treino de skill (slice 3)

A meta de gear (`best_gear_goal`) escolhe o item pelo ganho simulado ÷ esforço, **sem depender da posição** do personagem. A cada tick, a L1 pergunta ao resolvedor (`world::resolver::resolve_batched`, contra inventário + **banco inteiro**) qual é o *próximo* passo da cadeia e o transforma num candidato:

- coletar a matéria-prima → `GearGather` (fonte mais eficiente, tile mais perto);
- fabricar um intermediário ou o próprio gear → `GearCraft` (workshop da skill da receita);
- ingrediente/intermediário guardado no banco → `GearWithdraw` (saca em vez de recoletar; capado a 75% da mochila);
- receita (ou recurso) acima da skill → `Train{skill}`: a atividade de mais XP por ação para aquela skill (`brain::training::best_training`), coletando/fabricando os insumos do treino se preciso. O treino para sozinho: quando a skill chega ao nível, o resolvedor deixa de responder "bloqueado".

**Custo do treino:** o XP por coleta/craft **cai** conforme a skill sobe (copper_rocks dá 13/9/8/7 XP com mining 1/2/3/4), então o custo até o nível exigido soma, nível a nível, o XP que falta dividido pelo XP por ação **daquele** nível (`world::skills::actions_to_level_with`). Mining 1→5 custa ≈147 coletas, não ≈92. Uma meta cujo custo real passa do teto de esforço (150 ações) é recusada já no início, em vez de estourar o teto no meio do treino.

**Preempção de task fights:** a meta de gear tem dois regimes, decididos pela razão ganho ÷ esforço da meta do tick:

- **preempção** (ganho por ação ≥ 1/200 — toda meta de *destravar* um monstro dentro do teto de esforço se qualifica): os candidatos de gear valem ~0.59, **acima** da luta da task (0.58) e abaixo de aceitar task (0.6) e de equipar (0.65). Sem isso o gear nunca rodava enquanto houvesse uma task de monstro vencível;
- **escalado** (melhora de margem pequena ou cara): `base × min(1, ganho)`, abaixo da task, como antes.

Numa cadeia de **coleta** a razão é não-decrescente (o esforço cai, o ganho fica), então a meta não alterna com a task no meio do caminho. Com **treino por craft** ela pode oscilar: cada craft de treino consome os insumos da mochila e a estimativa de esforço volta a subir até a próxima coleta. Nos dois casos o custo é limitado pelo **orçamento de ações por meta** (`brain::budget::GoalBudget`): cada passo executado a serviço da meta (Move incluso) conta, e passando de 2 × o esforço estimado no início (mínimo 40 ações) a meta vai para o skip-list da sessão — cobre o passo que *dá certo* sem progredir (drop mal modelado, craft que não produz o esperado). O gasto é por item e vale pela sessão: trocar de meta e voltar não renova o orçamento; só obter o item zera. Quando o item é obtido, ou a meta vai para o skip-list (passo falhou ou orçamento estourou), o candidato de gear some e as lutas da task voltam no tick seguinte.

Ordem de prioridade da L1 (maior → menor):

| Candidato | Score |
|---|---|
| Rest urgente / Deposit com mochila cheia | rampas até 1.0 |
| TradeTask > TaskCraft > CancelTask | 0.9 > 0.85 > 0.8 |
| CompleteTask | 0.7 |
| EquipLoadout | 0.65 |
| FoodRestock (buscar comida no banco) | 0.63 |
| Meta de conquista fixada pelo operador | 0.62 |
| AcceptTask (−0.001 por posição no perfil) / Craft / Withdraw | 0.6 |
| **Gear em preempção:** GearWithdraw/GearStage > BuyItem > GearCraft > GearGather/GearHunt > Train | 0.5902 > 0.5901 > 0.5900 > 0.5898 > 0.5895 |
| FulfillRequest para um lutador | 0.586 |
| Meta de conquista (`Achieve`) | 0.585 |
| TaskFight / TaskGather | 0.58 |
| Rest para poder lutar | 0.55 |
| **Gear escalado:** GearWithdraw/GearStage > BuyItem > GearCraft > GearGather > Train | (0.545 > 0.542 > 0.54 > 0.53 > 0.52) × min(1, ganho) |
| FulfillRequest (demais pedidos) > treino do papel > coleta do papel | 0.509 > 0.508 > 0.505 |
| Fight / Gather comuns | 0.5 |
| SellSurplus ativa (mochila ≥ 60% ou venda ≥ 100 ouro) | 0.51 |
| SellSurplus (faxina) | 0.45 |
| CancelStaleOrder (cancelar ordem própria velha) | 0.44 |

**Staging de capacidade (sem livelock):** o resolvedor trabalha **em lote por craft** — assim que os ingredientes de 1 craft estão na mão, fabrica, em vez de coletar a cadeia inteira (60+ minérios não cabem na mochila). Com uma meta ativa (ou uma task de item em andamento), o `Deposit` vira `Step::DepositExcept`: poupa os itens da cadeia e os materiais da task de item — o produto e os insumos da receita (não desfaz o progresso); se só os itens da cadeia já passam de 80% da mochila, poupa apenas o que 1 craft de cada receita consome e manda o excedente ao banco (o resolvedor o saca de volta depois); em último caso deposita tudo. O resolvedor em lote também saca do banco só o **próximo craft**, e um saque que não cabe na mochila vira `GearStage`: ir ao banco e depositar tudo menos o próximo craft de cada receita da cadeia — assim o saque cabe no tick seguinte, em vez de a meta ceder ao farm (que sujava a mochila e reabria o mesmo estado para sempre). Um passo de gear/treino que falha tira a **meta** da escolha (recusa de regra → sessão inteira; erro de estado → janela de ticks), sem travar o loop. Um erro **transitório** do servidor (5xx, rede, rate limit) não tira a meta: o mesmo passo é repetido no tick seguinte (o circuit-breaker continua limitando uma pane longa).

### Economia: comprar e vender no mercado (slice 4)

O bot usa ouro para **economizar ações** na meta de gear e vende o que sobra. Tudo sem supervisão, então os limites são duros e ficam num lugar só (`world::market::may_spend`, usado pelo resolvedor e de novo na emissão do candidato).

**O que compra:** só itens da cadeia da meta de gear ativa (matéria-prima, intermediário ou o próprio gear), e só quando o resolvedor calcula que comprar custa menos ações que fabricar (esforço da compra = 1 ação + preço ÷ `GOLD_PER_ACTION`). Fonte: a ordem de venda mais barata do Grand Exchange **de outra conta** (as da própria conta nunca entram no book) ou um NPC que vende por ouro. O candidato `BuyItem` vai até o tile (GE ou NPC) e compra (`GeBuy`/`NpcBuy`). A quantidade é o menor entre o que a cadeia pede, o disponível na ordem, o espaço até 75% da mochila (a compra nunca faz o `Deposit` vencer no tick seguinte) e o que o ouro permite. Nunca compra o que já está no inventário/banco, nem a gear já possuída.

**O que vende:** o excedente do inventário — nunca a cadeia da meta de gear, os materiais da task de item, a cadeia do craft legado, gear vestida ou no pool, `tasks_coin`, nem algo comprado nos últimos 100 ticks (sem ciclo compra → revenda). Rota: NPC quando paga pelo menos o que o GE pagaria, senão uma ordem de venda no GE 1 ouro abaixo da concorrente mais barata (com piso de sanidade contra listagem-isca). No máximo 20 unidades / 400 ouro cotados por venda, e só vendas de ≥ 20 ouro. Ordens próprias velhas (60 ticks) ou furadas são canceladas (`CancelStaleOrder`) e o item volta a ser vendido no preço do momento. Só ordens criadas pelo bot nesta sessão são canceladas, e o código cancelado fica 200 ticks sem ser relistado nem recancelado. A venda é **faxina** (0.45, abaixo de lutar/coletar), exceto com a mochila ≥ 60% ou uma venda de ≥ 100 ouro, quando sobe para 0.51 (logo acima de lutar/coletar, abaixo de treino, gear e tasks). Venda e cancelamento nunca rodam com HP urgente ou mochila ≥ 80%. **Teto de preço no GE:** o anúncio nunca passa de 1,5 × a mediana das vendas dos últimos 7 dias, com **uma venda já bastando** (o teto de compra e o piso seguem exigindo 3); sem nenhuma venda registrada, vale só a concorrente mais barata. Item listado por outros cujo histórico ainda não foi lido não é vendido (nem ao NPC) até a leitura, feita já no tick em que ele aparece na mochila.

**Limites (constantes em `world::market`):**

| Constante | Valor | Para quê |
|---|---|---|
| `GOLD_RESERVE` | 300 | piso da riqueza TOTAL (ouro na mão + ouro do banco) que nunca é gasto |
| `DAILY_SPEND_CAP` | 200 (subir depois de revisar as primeiras compras decididas pelo bot; constante única) | teto de gasto por dia UTC (zera na virada do dia; relógio voltando não zera) |
| `PRICE_CAP_FACTOR` | 1,5 | nunca pagar mais que 1,5 × a mediana recente (com ≥ 3 vendas no histórico) |
| `MARKET_REFRESH_TICKS` | 20 | o book do GE e as ordens próprias são lidos a cada 20 ticks (nunca por tick); itens de NPC uma vez; histórico só da cadeia/inventário listados, até 10 por leitura |
| `STALE_ORDER_TICKS` | 60 | idade em que uma ordem própria é cancelada e repostada |
| `MAX_ACTIVE_ORDERS` | 100 | com 100 ordens ativas na conta, só vende ao NPC |

**Falhas:** passos de mercado **não são retentados** em erro de rede (a resposta pode ter se perdido com a compra feita); depois de qualquer falha o personagem é relido, uma queda de ouro entra no gasto do dia e o book é relido. Uma compra cujo item não aparece no inventário bloqueia nova compra do código até ele chegar (ou 100 ticks). Snapshot sem leitura bem-sucedida há 60 ticks é descartado (economia parada). Uma ação de mercado recusada pela API (tile errado, ouro insuficiente, ordem sumida/esgotada, item ausente...) põe a ordem/o item no skip-list **da sessão**, sem contar falha no circuit-breaker; uma compra cuja ordem sumiu força reler o book no tick seguinte. Recusa não paga cooldown: 3 recusas no mesmo tick pausam a economia por 20 ticks (freio contra girar sem pausa). O limite de ordens ativas (433) tira a chave só por 20 ticks, sem strike; os demais erros tiram a chave por 20 ticks e seguem o caminho normal de falha. Leitura do mercado que falha mantém o snapshot anterior (loga uma vez). Sem conta conhecida no personagem, ou sem GE/NPC no mapa, a economia fica desligada e a L1 é exatamente a da slice 3.

**Ouro do banco:** verificado ao vivo, o ouro de uma ordem de venda preenchida por outro jogador cai no **ouro do banco**, não no personagem. Por isso o bot lê `GET /my/bank` a cada refresh do mercado (+1 leitura) e trata a riqueza como **mão + banco**: a reserva de 300 e o `may_spend` valem sobre esse total. O saldo lido só pode estar **abaixo** do real (vendas só aumentam o banco), o que é seguro. Quando a compra escolhida custa mais que o ouro na mão, o bot vai ao banco e saca **exatamente a falta** (`Step::WithdrawGold`; o saldo novo vem da própria resposta), depois vai ao GE/NPC e compra. Saque recusado (460, banco sem ouro) → saldo relido e aquela compra fora por 20 ticks, sem strike. Saque e compra **não são retentados** em erro de rede. O bot **nunca deposita ouro** sozinho (sem vai-e-vem). Ouro que aparece no banco sem ação do bot é logado (`economia: vendas creditaram X ouro no banco`) e somado em `vendas_creditadas_sessão` no resumo final, base para re-medir `GOLD_PER_ACTION` (1,17 ouro/ação medido ao vivo só com lutas; as vendas ainda não entram). Compra máxima de 100 unidades por transação, e um item comprado na sessão nunca é vendido abaixo do maior preço pago por ele.

**Ainda não verificado ao vivo:** compra decidida pelo próprio bot (reserva e teto diário sob uma compra real), saque de ouro feito pelo bot, cancelamento de ordem velha, venda ao NPC pelo bot, 497 numa compra com inventário cheio, códigos 433/436/437/438, ordens de compra (`fill`/`create_buy_order`) e itens pendentes (o bot só compra direto de ordens de venda, que entregam no inventário).

### Papéis de personagem (slice 5)

Com `AMMONITE_CHARACTERS` o bot roda vários personagens da mesma conta, cada um com um **papel**. O papel só **enviesa** a L1 (não proíbe nada): todo personagem ainda descansa, deposita, equipa, aceita tasks e persegue gear. O viés mora numa faixa de score própria, **acima** de lutar/coletar (0.5) e **abaixo** de tudo que precisa de prioridade — venda ativa (0.51), `Train`/gear (≥ 0.52), `RestToFight` (0.55), tasks, `Craft`/`Withdraw`, `EquipLoadout` (0.65) e as rampas urgentes de `Rest`/`Deposit`.

| Papel | Skills principais | Tasks aceitas (ordem) | Viés na L1 |
|---|---|---|---|
| `fighter` | — | `monsters` | nenhum (idêntico à slice 4) |
| `miner` | mining | `items` | coleta do papel 0.505 + treino do papel 0.508 |
| `woodcutter` | woodcutting | `items` | coleta do papel 0.505 + treino do papel 0.508 |
| `crafter` | weaponcrafting, gearcrafting, jewelrycrafting | `items` | treino do papel 0.508 (sem viés de coleta crua) |
| `generalist` | — | `monsters` | nenhum (padrão; é o papel do modo de um personagem) |

- **Tasks:** os papéis de profissão só aceitam tasks de **item**. Se aceitassem tasks de monstros, um minerador novo (0 `tasks_coin`, logo sem task de item) pegaria uma task de monstros, e a luta da task (0.58) roubaria o tempo da coleta por horas. Sem coin, eles simplesmente ficam sem task.
- **Coleta do papel** (`ROLE_GATHER_SCORE` 0.505): um `Gather` de recurso de uma skill principal que a **skill** já alcança. O recurso escolhido é o de **maior nível que a skill alcança** (empate → menor código), independente da posição; a posição só escolhe o tile mais perto.
- **Treino do papel** (`ROLE_TRAIN_SCORE` 0.508, `Candidate::RoleTrain`): "subir a minha skill principal". A skill é a principal de **menor nível** (empate → nome) e o alvo é o **próximo nível** (`ROLE_TRAIN_STEP` = 1), reavaliado a cada tick. A atividade vem do mesmo `best_training` da slice 3, que agora conta o estoque do **banco** como o do inventário (barras no banco tornam um craft treinável sem minerar; o treino de gear da slice 3 também ganha isso, e com o banco vazio nada muda). Se não há plano, ou se o custo até o alvo passa de `ROLE_MAX_EFFORT_ACTIONS` (500 ações; o teto de 150 da meta de gear continua para o gear), não há treino e o papel só coleta, fabrica ou luta normalmente. O passo segue o fluxo do `Train`: ir ao recurso ou workshop, coletar ou fabricar, sacar os insumos do banco (capado a 75% da mochila) ou fazer staging. Ele usa o mesmo `GoalBudget` com a chave `role-train:<skill>`, com orçamento de min(2× esforço, 300) ações (piso 40). Ao chegar no alvo do início, a entrada é esquecida e a próxima rodada ganha orçamento novo. Uma falha põe a chave no skip-list (recusa de regra → sessão; erro de estado → janela) e a próxima skill principal assume. Esta é uma fonte **extra** de treino: o `Train` da slice 3 (só a serviço da meta de gear) continua igual.
- **Produtos do treino são lixo:** o `DepositExcept` poupa os **insumos** do treino, não o produto. A política de venda trata o produto atual como excedente, mesmo que ele esteja no pool de gear ou na cadeia do craft legado. Só a meta de gear, a task de item ou o slot vestido ainda o protegem. Os produtos de rodadas **anteriores** da sessão também são lixo, mas o pool de gear ainda os protege.
- `AMMONITE_TASK_TYPES` vale **só** no modo de um personagem. No modo multi-personagem ela é ignorada, com um aviso de uma linha no log, e cada personagem usa as tasks do seu papel.

Formato (até 5 personagens; papel sem distinção de maiúsculas; sem papel = `generalist`):

```
AMMONITE_CHARACTERS=Vangorime:fighter,Vang_Miner:miner,Vang_Wood:woodcutter,Vang_Smith:crafter,Vang_Blade:fighter
```

No `live`, cada personagem roda com `CharacterProfile::for_role(papel)` sob o supervisor; REPL e `verify` usam só o primeiro. Não há mais trava para vários personagens (a antiga `ARTIFACTSMMO_ALLOW_UNSAFE_MULTI` saiu): o estado de conta é compartilhado (teto/reserva de ouro, banco, ordens, quadro de pedidos).

Para os 5 personagens, compile em modo release — o modo debug do resolvedor/estimador por tick pesa com 5 laços e o limitador de taxa:

```
cargo build --release
AMMONITE_CHARACTERS=Vangorime:fighter,Vang_Miner:miner,Vang_Wood:woodcutter,Vang_Smith:crafter,Vang_Blade:fighter ./target/release/ammonite-bot live
```

O supervisor nunca desiste de vez de um personagem: depois de 5 reinícios numa hora ele dorme 30 min e tenta de novo; idle esgotado reinicia depois de 10 min; só um personagem que não existe na conta (498) para de vez. A cada 30 min o log traz uma linha `frota:` com o estado e o último tick de cada um.

**Ainda não verificado ao vivo:** nada dos papéis rodou contra a API real.

---

### Gear no planejador de conquistas

Uma conquista travada por falta de equipamento ganha preço quando o bot sabe obter peças que vencem o monstro; o personagem designado as busca e veste. Materiais que só caem de monstros são caçados (só os que o personagem vence), e as lutas exigem 95% de vitória e 15% de vida ao fim ([ADR-0023](docs/adr/0023-gear-no-planejador.md)).

### Comida

Descansar custa ~70 s a um lutador; usar um consumível custa 3 s. Quando a escolha é `Rest` e há comida na mochila, o personagem come. O `Fighter` ferido saca um lote do banco (`FoodRestock`) e, com o estoque baixo, pede no quadro que um produtor cozinhe os crus do banco. Ver [ADR-0026](docs/adr/0026-comida-no-lugar-do-descanso.md).

### Efeitos de combate

O simulador modela `barrier` e `poison` (do monstro) e `antipoison` (poção equipada). Cada um começa **não provado**: o monstro continua recusado até o bot conferir a regra numa luta real, que ele faz sozinho quando algum personagem passa na régua normal de combate ([ADR-0022](docs/adr/0022-efeitos-de-combate-com-autoconferencia.md)).

- Estado em `effects.json` (ignorado pelo git): `unproven`, `trusted` ou `refused`.
- Luta que divergiu ou não pôde ser julgada: gravada em `logs/effects/`, com uma linha no log (e na tela Atividade).
- Para tentar de novo depois de corrigir uma regra, suba `RULES_VERSION` em `src/world/effects.rs`; apagar `effects.json` também zera tudo.

---

## Como rodar

Pré-requisitos: Rust (edição 2024; versão fixada em `rust-toolchain.toml`) e um token da API do ArtifactsMMO.

```bash
cp .env.example .env      # e preencha o token + nome do personagem
cargo run                 # sobe o REPL interativo
cargo run -- verify       # checagem de contrato SOMENTE-LEITURA: compara o JSON real dos catálogos/personagem com os modelos
cargo run -- plan         # relatório SOMENTE-LEITURA do planejador de conquistas
cargo run -- live         # joga sozinho (ver "Interface" para --ui e --idle)
cargo test                # roda a suíte (usa MockGameClient + wiremock, sem tocar a API real)
```

Variáveis de ambiente (em `.env`, nunca commitado):

- `AMMONITE_TOKEN` — token Bearer da API.
- `AMMONITE_CHARACTER` — nome do personagem a controlar (modo de um personagem, papel `generalist`).
- `AMMONITE_CHARACTERS` — (opcional, tem precedência) lista `Nome:papel,...` do modo multi-personagem; ver [Papéis de personagem](#papéis-de-personagem-slice-5).
- `AMMONITE_TASK_TYPES` — (opcional, só no modo de um personagem) tipos de task que o personagem aceita, em ordem de preferência: `monsters` (padrão) ou `items,monsters`. Tasks de item só são aceitas com ≥ 1 `tasks_coin` de reserva — use `items,monsters` para ganhar o 1º coin. No modo multi-personagem é ignorada (vale o papel).

### Comandos do REPL

| Comando | O que faz |
|---------|-----------|
| `status` | mostra o status do personagem |
| `move <x> <y>` | move para as coordenadas |
| `gather` | coleta uma vez no tile atual |
| `gather <code> <n>` | planeja (L2) e coleta `n` unidades de um recurso |
| `plan <code> <n>` | dry-run: mostra o plano de coleta sem executar |
| `plan-fight <code> <n>` | dry-run: mostra o plano (L2) para derrotar `n` monstros `<code>` |
| `auto [n]` | roda o plano fixo `n` vezes (ou pra sempre) |
| `live [n]` | **L1**: decide e age sozinho por `n` ticks (ou até idle/erro) |
| `fight` | luta uma vez contra o monstro no tile atual |
| `rest` | descansa uma vez (recupera HP) |
| `equip <code> [slot]` | equipa um item do inventário no slot dado (padrão `weapon`; ex.: `shield`, `ring1`, `utility1`) — slot ocupado é trocado, o item antigo volta ao inventário |
| `unequip <slot> [n]` | desequipa um slot (`n` = pilha da utility, padrão 1); exige espaço no inventário (497 se cheio) |
| `task-trade <code> <n>` / `task-cancel` | entrega itens da task / cancela a task ativa (1 `tasks_coin`) |
| `task-new` / `task-complete` | aceita / entrega uma task (precisa estar no Tasks Master do tipo certo) |
| `craft <code> <n>` | fabrica `n` unidades do item `<code>` |
| `craft-chain <code> <n>` | planeja (coleta + craft intermediário + craft) e executa `n` unidades do alvo `<code>` |
| `withdraw <code> <n>` | saca `n` unidades do item `<code>` do banco |
| `recycle <code> <n>` | recicla `n` unidades do item `<code>` |
| `use <code> <qty>` | consome `qty` unidades de um item do inventário |
| `ge-orders <code>` | mostra as ordens do Grand Exchange e as vendas recentes de um item |
| `ge-buy <order_id> <n>` | compra `n` unidades de uma ordem de venda (no tile do GE) |
| `ge-sell <code> <n> <preco>` | cria uma ordem de venda (no tile do GE) |
| `ge-cancel <order_id>` | cancela uma ordem sua |
| `npc-buy <code> <n>` / `npc-sell <code> <n>` | compra do / vende ao NPC do tile atual |
| `gold-deposit <n>` / `gold-withdraw <n>` | deposita / saca ouro (no tile do banco) |
| `where <code>` | mostra os tiles conhecidos de um recurso |
| `help` | mostra a ajuda |
| `quit` / `exit` | sai do REPL |

`verify` e `plan` não são comandos do REPL: são modos de boot (`cargo run -- verify`, `cargo run -- plan`) que só leem a API real, sem executar ações. `verify` aponta campos não modelados; `plan` imprime o ranking de conquistas e as metas.

---

## Interface (UI)

`live --ui` sobe, junto do bot, um servidor HTTP + WebSocket com o estado dos personagens, os eventos recentes, o plano e a saúde (uso do limitador, erros, latência), além dos comandos de controle descritos abaixo. Sem a flag (e sem `AMMONITE_UI_ADDR`) o bot roda como antes; se o servidor não subir, o log traz `ui: desligada — <motivo>` e o bot segue sem ele.

```bash
cargo run -- live --ui                  # escuta em 127.0.0.1:7878
cargo run -- live --ui=127.0.0.1:9000   # outro endereço (IP:porta, não nome de host)
cargo run -- live 50 --ui               # 50 ticks com a UI (`--ui 50` também; `--ui 9000` é erro de boot)
```

Argumento desconhecido depois de `live` é erro de boot (linha em `logs/diario/atual.log`), não é ignorado.

### Aba Economia (tecla 5)

Mostra o ouro total (banco + personagens), vendas e compras de 7 dias, gasto do dia, valor anunciado contra o preço típico, vagas do banco, o ouro ao longo do tempo, as ordens abertas (com alertas), os negócios e o motivo de cada um, totais por item, recompensas não resgatadas e mercadores presentes. É só leitura: a aba não compra, vende, cancela nem resgata, e abri-la não gera chamadas à API do jogo.

O bot grava `economy-s{n}.jsonl` (um por season) e `economy-last.json` ao lado do `control.json`. Gráfico de ouro, motivos e negócios com NPC começam quando a gravação começa; os negócios do GE vêm semeados com os 7 dias que a API guarda. Com o bot parado, a tela mostra o último dado lido, com a hora ([ADR-0027](docs/adr/0027-registro-de-economia.md)).

### Iniciar e parar pela interface

Com a UI no ar, a frota pode ser parada e iniciada pelo botão do título (ou `Ctrl+K`) sem matar o processo. `live --ui` começa jogando; `live --ui --idle` sobe **parado** e só joga depois do Start (`--idle` sem interface é erro de boot). Parar é limpo: cada personagem termina o passo em curso. Quando a frota acaba sozinha, o processo continua no ar, parado; só SIGINT/SIGTERM o encerram. A cada Start o estado de conta é refeito do zero, exceto o controle do operador (fixações, pulos, pausas), o gasto do dia, os preços e ordens de mercado próprios e a calibração do planejador ([ADR-0021](docs/adr/0021-bot-como-servico-ocioso.md)).

### Rodar como serviço (WSL)

```bash
cargo build --release
mkdir -p ~/.config/systemd/user
cp deploy/ammonite-bot.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now ammonite-bot
```

O serviço assume o projeto em `~/ammonite` e sobe parado: o bot **nunca começa a jogar sozinho**, nem depois de uma queda ou reinício.

```bash
systemctl --user status ammonite-bot     # está no ar?
journalctl --user -u ammonite-bot -f     # saída do processo (a mesma de logs/diario/atual.log)
systemctl --user restart ammonite-bot    # depois de um `cargo build --release`
```

- Com o serviço no ar, **não** rode `live` à mão: os dois jogariam com os mesmos personagens.
- Mantenha uma janela do WSL aberta. Segundo a [documentação da Microsoft](https://learn.microsoft.com/windows/wsl/systemd), serviços do systemd não mantêm a instância do WSL viva.

Com o bot numa VM, mantenha o bind em loopback e abra um túnel SSH da sua máquina:

```bash
ssh -L 7878:localhost:7878 vm
```

Variáveis de ambiente (opcionais):

- `AMMONITE_UI_ADDR` — liga a UI neste `IP:porta` sem a flag (a flag vence).
- `AMMONITE_UI_TOKEN` — token exigido em `/api/snapshot`, `/api/decisions` e `/api/history` (`Authorization: Bearer`), `/api/ws` (`?token=`) e `/api/control/*` (`Authorization: Bearer`); obrigatório fora de loopback. `/api/health` não exige. **Recomendado mesmo em loopback**: sem token, qualquer processo local ou página numa origem permitida consegue comandar o bot.
- `AMMONITE_UI_ORIGINS` — origens extras aceitas, separadas por vírgula (as do Vite e do Tauri locais já entram).

### Logs

O bot loga com `tracing` em `logs/diario/`, um arquivo por dia, guardando 14 dias:

| Arquivo | Conteúdo |
|---|---|
| `live.AAAA-MM-DD.log` (`atual.log` aponta para o de hoje) | `[hora] [Personagem] mensagem`; `WARN`/`ERRO` marcados. Também vai para a saída padrão |
| `events.AAAA-MM-DD.jsonl` (`atual.jsonl`) | um JSON por evento, com `level`, `event`, `character` e os campos do evento |

```bash
tail -F logs/diario/atual.log

# ações que falharam hoje
jq -c 'select(.event=="action" and .ok==false) | {character, action, error_code, error}' logs/diario/atual.jsonl

# ações por personagem e quantas falharam
jq -s 'map(select(.event=="action")) | group_by(.character)
  | map({character: .[0].character, total: length, falhas: map(select(.ok|not)) | length})' logs/diario/atual.jsonl
```

- Cada ação gera um registro `event="action"`, só no JSON. `duration_ms` vai do envio ao resultado final e **inclui o cooldown** e os retries: não é a latência da API.
- `RUST_LOG` ajusta o nível do bot (ex.: `RUST_LOG=warn`). As dependências nunca passam de `WARN`, para não registrar URLs com token.
- O `logs/live.log` antigo não é mais escrito; pode ser guardado ou apagado.

### Controles do planejador

Rotas `POST`, sempre com corpo JSON (`Content-Type: application/json`) e, com `AMMONITE_UI_TOKEN` definido, `Authorization: Bearer <token>`:

| Rota | Corpo | Efeito |
|------|-------|--------|
| `/api/control/pin` | `{"character", "achievement", "objective"}` (`objective` pode ser `null`: o bot escolhe) | fixa o personagem num objetivo (o bot valida e pode recusar); remove o pulo do mesmo alvo |
| `/api/control/unpin` | `{"character"}` | remove a fixação |
| `/api/control/skip` | `{"character", "achievement", "objective", "duration": "one_hour" \| "session"}` | pula o objetivo; se era o fixado, desfaz a fixação |
| `/api/control/unskip` | `{"character", "achievement", "objective"}` | remove o pulo |
| `/api/control/pause` | `{"character"}` | pausa o personagem |
| `/api/control/resume` | `{"character"}` | retoma |
| `/api/control/auto` | `{"character"}` | remove a fixação e os pulos do personagem (a pausa fica) |
| `/api/control/replan` | `{}` | replaneja imediatamente |
| `/api/control/start` | `{}` | inicia a frota (recusa: `already_running`, `stopping`, `shutting_down`) |
| `/api/control/stop` | `{}` | parada limpa da frota (recusa: `not_running`, `stopping`) |

A resposta é `{"ok", "error": {"code", "message"} | null, "control": {"pins", "skips", "paused"}}`; uma recusa por regra vem como HTTP 200 com `ok: false`.

Fixações, pausas e pulos de 1 h são gravados em `control.json` (ignorado pelo git), no diretório de onde o bot roda, e carregados no `live` mesmo sem a UI. Pulos de sessão não são gravados. Arquivo ausente ou corrompido resulta em estado vazio, com uma linha no log.

`GET /api/decisions?character=NOME` (mesma autenticação do snapshot) devolve as últimas 100 decisões do personagem, da mais antiga à mais nova: o que foi pontuado, a cadeia de objetivos e o resultado. Ficam só em memória.

`GET /api/history?range=24h|7d|season&character=NOME&tz=MINUTOS` (mesma autenticação do snapshot) devolve o histórico já somado: XP e erros por intervalo (hora; dia local na season), mudanças de nível, reinícios e disparos, drops com a taxa por ação e o estado da gravação. `character` e `tz` (minutos a leste de UTC) são opcionais.

A versão atual do protocolo é a **9** (`PROTOCOL_VERSION` em `protocol/src/lib.rs`): bot e interface precisam usar a mesma.

O aplicativo da interface (React + TypeScript + Vite) vive em `ui/` e exibe a frota em tempo real (indicadores, cartões com cooldown e linha do tempo da última hora), em português brasileiro por padrão com troca para inglês. Veja [`ui/README.md`](ui/README.md) para rodar localmente, usar o modo demo, testar e regenerar os tipos do protocolo.

---

## Histórico

No `live` (com ou sem `--ui`) o bot grava cada ação em SQLite, em `history-s{n}.db` no diretório de onde roda, um arquivo por season (ignorado pelo git; [ADR-0035](docs/adr/0035-historico-em-sqlite.md)). Gravar nunca atrasa o jogo, e um banco que não abre não impede o bot de jogar.

| Tabela | Conteúdo |
|---|---|
| `action` | uma linha por ação: `at_ms`, `character`, `kind`, `target`, `ok`, `error_code`, `xp`, `gold`, `duration_ms` |
| `item` | itens recebidos pela ação (`action_id`, `code`, `quantity`) |
| `level` | cada mudança de nível; `skill` vazio = nível do personagem |
| `event` | `restart` e `breaker_trip`, com o motivo em `detail` |

`GET /api/health` traz o campo `history`: `ok`, `degraded` (uma gravação falhou ou algo foi descartado) ou `unavailable` (o banco não abriu). A aba **Histórico** do app (tecla `6`) mostra XP, ouro, níveis, erros e drops por período e personagem; o "Precisa de atenção" avisa quando a gravação falha. O ouro vem do registro de economia e não é filtrado por personagem. Para perguntas que a tela não responde, consulte o arquivo, por exemplo a taxa de drop do frango:

```bash
sqlite3 -readonly history-s9.db "
  SELECT i.code, SUM(i.quantity) AS total,
         ROUND(1.0 * SUM(i.quantity) / (SELECT COUNT(*) FROM action
           WHERE kind='fight' AND target='chicken' AND ok=1), 3) AS por_luta
  FROM action a JOIN item i ON i.action_id = a.id
  WHERE a.kind='fight' AND a.target='chicken' GROUP BY i.code"
```

---

## CI

O GitHub Actions (`.github/workflows/ci.yml`) roda a cada push no `master`, em cada pull
request e sob demanda. Para reproduzir localmente:

```bash
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cd ui && npm ci && npm run typecheck && npm run lint && npm test && npm run build
```

A versão do Rust é fixada em `rust-toolchain.toml`. O app Windows (`ui/src-tauri`) é compilado num runner Windows (sem gerar
instalador). Não há checagem de `rustfmt`.
Uma tag `v*` publica o app assinado (`.github/workflows/release.yml`). Segurança do repositório, releases e atualização automática: [`docs/seguranca-e-releases.md`](docs/seguranca-e-releases.md).

## Invariantes da API (resumo)

- Base URL: `https://api.artifactsmmo.com`; auth via header `Authorization: Bearer <token>`.
- **Cooldown é mandatório**: toda resposta de ação traz `cooldown.expiration` (ISO). Enviar a próxima ação antes desse instante → erro **499**.
- Erros vêm como `{"error": {"code", "message"}}`. Sempre checar `code`, não só o status HTTP.

Mais detalhes em [`CLAUDE.md`](CLAUDE.md) e na skill `artifactsmmo` (`.claude/skills/artifactsmmo/SKILL.md`).

---

## Decisões de arquitetura (ADRs)

As decisões de design estão registradas em [`docs/adr/`](docs/adr/) (formato Nygard, em português). Destaques:

- [ADR-0001](docs/adr/0001-cerebro-hibrido-bdi.md) — cérebro híbrido BDI (Utility + GOAP + Executor).
- [ADR-0004](docs/adr/0004-filosofia-de-performance.md) — filosofia de performance: o cooldown torna o bot I/O-bound, então **CPU entre ações é efetivamente grátis** → favorecer inteligência, não economia de CPU.
- [ADR-0007](docs/adr/0007-planejador-astar-do-zero.md) — planejador A\* escrito do zero.
- [ADR-0013](docs/adr/0013-entrega-incremental-camadas.md) — a decisão de *processo* que emoldura as demais: entrega em camadas L0→L3.
- [ADR-0019](docs/adr/0019-estimador-de-combate.md) — estimador de combate (`estimate_fight`) e seleção por gate de vitória (`best_fightable`).
- [ADR-0021](docs/adr/0021-bot-como-servico-ocioso.md) — o bot como serviço que sobe parado; Start/Stop pela interface.
- [ADR-0025](docs/adr/0025-so-conquistas-alcancaveis.md) — só trabalhar em conquistas alcançáveis.
- [ADR-0029](docs/adr/0029-multi-personagem-estado-compartilhado.md) — como os 5 personagens dividem a conta.
- [ADR-0030](docs/adr/0030-planejador-de-conquistas.md) — conquistas como objetivo do bot.

Índice completo: [`docs/adr/README.md`](docs/adr/README.md).

---

## Próximos passos (candidatos)

- **Destravar progressão:** equipamento, níveis e skills são o que hoje mais deixa conquistas sem preço.
- **Modernização:** `tracing` para os logs, depois SQLite e tipos gerados do OpenAPI. O CI já está pronto.
- **Mecânicas ainda não modeladas** (ver o fim do eixo 2), incluindo o altar da season 9.
- **Verificação ao vivo** dos itens marcados como não verificados neste documento.

Follow-ups antigos da L1: histerese anti-churn Gather↔Deposit↔Fight; override *life-first*; idle gracioso com inventário cheio e sem banco no mapa; calibrar o simulador de combate contra mais lutas reais.

---

## Licença

[MIT](LICENSE).
