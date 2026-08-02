# artifactsmmo-bot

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

Hoje o cérebro já subiu três camadas, e o repertório de verbos que elas decidem cresceu de **coletar** (+ descansar e depositar) para incluir também **combate**. O crafting, as tasks e a economia ainda não existem em nenhuma camada de decisão — o client já sabe *falar* essas ações, mas ninguém ainda *decide* usá-las.

### Eixo 1 — Camadas do cérebro

Arquitetura híbrida BDI (ver [ADR-0001](docs/adr/0001-cerebro-hibrido-bdi.md)). No *pipeline* de decisão, o fluxo é `L1 Utility → L2 Planner → L0 Executor`; a *ordem de construção* foi o inverso (o chão primeiro), conforme [ADR-0013](docs/adr/0013-entrega-incremental-camadas.md).

| Camada | Papel | Onde | Status |
|--------|-------|------|--------|
| **L0 — Executor** | Traduz cada `Step` (dado puro) em chamada async; respeita cooldown; resiliente a erro | `src/brain/executor.rs`, `src/brain/step.rs` | ✅ Feito |
| **L2 — Planner (GOAP)** | A\* do zero: deriva um `Vec<Step>` a partir de um objetivo | `src/brain/planner.rs`, `plan_state.rs`, `action.rs` | ✅ Feito |
| **L1 — Utility** | Pontua candidatos (Gather/Rest/Deposit) e escolhe *o que querer* por argmax | `src/brain/utility.rs` | ✅ Feito |
| **L3a — Multi-personagem** | Vários personagens independentes dividindo o banco | — | ⬜ Não iniciado |
| **L3b — Coordenador** | Atribui papéis à equipe | — | ⬜ Não iniciado |

### Eixo 2 — Cobertura de mecânicas do jogo

| Verbo / sistema | Ação de baixo nível | Modelado no `Knowledge` | Candidato na Utility | Status |
|-----------------|---------------------|-------------------------|----------------------|--------|
| **Mover** | `game::move_to` | tiles indexados | (implícito) | ✅ |
| **Coletar (gather)** | `game::gather` | recursos + tiles + `best_gatherable` | `Candidate::Gather` | ✅ |
| **Descansar (rest)** | `game::rest` | — | `Candidate::Rest` | ✅ |
| **Depositar no banco** | `game::deposit` | `nearest_bank` | `Candidate::Deposit` | ✅ |
| **Sacar do banco (withdraw)** | `game::withdraw` | ⬜ | ⬜ | 🟡 |
| **Combate (fight)** | `game::fight` | monstros + `best_fightable` ([ADR-0019](docs/adr/0019-estimador-de-combate.md)) | `Candidate::Fight` (L1) + `Fight` action (L2) | ✅ |
| **Crafting** | `game::craft` | ⬜ | ⬜ | 🟡 |
| **Reciclar (recycle)** | `game::recycle` | ⬜ | ⬜ | 🟡 |
| **Equipamento** | — | gear | — | ⬜ |
| **Tasks (Tasksmaster)** | — | quests | — | ⬜ |
| **Grand Exchange (economia)** | — | preços/ordens | — | ⬜ |

`🟡` = camada de client/`game` pronta (sabe falar com a API), mas ainda não modelada no `Knowledge` nem candidata na Utility.

Os catálogos estáticos `items`/`monsters`/`npcs`/`tasks` já são **buscáveis** via `DataClient` (implementado na Task 6 da fatia de largura de API), mas ainda não estão indexados no `Knowledge` — por isso não mudam nenhum ⬜ das colunas Utility/Knowledge acima.

---

## O que existe hoje, módulo a módulo

```
src/
├── main.rs           # boot: carrega .env, cria client, carrega Knowledge, sobe o REPL
├── lib.rs            # re-exports
├── models.rs         # DTOs de personagem/cooldown/resposta de ação (serde)
├── game.rs           # ações de alto nível: status, move_to, gather, rest, deposit,
│                     #   fight, craft, withdraw, recycle (+ wait_for_cooldown)
├── repl.rs           # REPL interativo: parse de comandos + handlers
├── client/           # camada de rede
│   ├── http.rs       #   HttpGameClient (reqwest) — implementa ActionClient
│   ├── mock.rs       #   MockGameClient — client determinístico p/ testes
│   ├── error.rs      #   GameError tipado (checa o campo `code`, não só o HTTP)
│   └── mod.rs        #   trait ActionClient e re-exports
├── world/            # conhecimento do mundo (dado estático cacheável)
│   ├── knowledge.rs  #   Knowledge: índices de recursos/monstros/tiles/bancos;
│   │                 #   best_gatherable, best_fightable, nearest_bank
│   ├── combat.rs     #   estimate_fight: estimador puro de combate (ADR-0019)
│   ├── loader.rs     #   carrega do cache em disco / da API
│   ├── cache.rs      #   persistência em disco (cache/world.json)
│   └── models.rs     #   Resource, MapTile, Monster, ...
└── brain/            # camadas de decisão (ver eixo 1)
    ├── executor.rs   #   L0
    ├── planner.rs, plan_state.rs, action.rs, step.rs   # L2 + primitivos
    └── utility.rs    #   L1
```

**Resumo em uma frase:** o bot é hoje um *coletor e lutador reativo* competente — sabe decidir entre coletar, descansar, depositar e lutar por utilidade (com um estimador que só aceita lutas vencíveis), planejar a rota até um recurso ou monstro com A\*, e executar respeitando o cooldown; o client e o REPL já sabem *falar* fabricar/sacar/reciclar com a API, mas nenhuma camada de cérebro ainda *decide* fazer isso — ainda não há tasks nem negociação em lugar nenhum.

---

## Como rodar

Pré-requisitos: Rust (edição 2024) e um token da API do ArtifactsMMO.

```bash
cp .env.example .env      # e preencha o token + nome do personagem
cargo run                 # sobe o REPL interativo
cargo test                # roda a suíte (usa MockGameClient + wiremock, sem tocar a API real)
```

Variáveis de ambiente (em `.env`, nunca commitado):

- `ARTIFACTSMMO_TOKEN` — token Bearer da API.
- `ARTIFACTSMMO_CHARACTER` — nome do personagem a controlar.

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
| `live [n]` | **L1**: decide e age sozinho por `n` ticks — já considera lutar (ou até idle/erro) |
| `fight` | luta uma vez contra o monstro no tile atual |
| `craft <code> <n>` | fabrica `n` unidades do item `<code>` |
| `withdraw <code> <n>` | saca `n` unidades do item `<code>` do banco |
| `recycle <code> <n>` | recicla `n` unidades do item `<code>` |
| `where <code>` | mostra os tiles conhecidos de um recurso |
| `help` | mostra a ajuda |
| `quit` / `exit` | sai do REPL |

---

## Invariantes da API (resumo)

- Base URL: `https://api.artifactsmmo.com`; auth via header `Authorization: Bearer <token>`.
- **Cooldown é mandatório**: toda resposta de ação traz `cooldown.expiration` (ISO). Enviar a próxima ação antes desse instante → erro **499**.
- Erros vêm como `{"error": {"code", "message"}}`. Sempre checar `code`, não só o status HTTP.

Detalhes completos em [`CLAUDE.md`](CLAUDE.md) e na skill `artifactsmmo` (`.claude/skills/artifactsmmo/SKILL.md`).

---

## Decisões de arquitetura (ADRs)

As decisões de design estão registradas em [`docs/adr/`](docs/adr/) (formato Nygard, em português). Destaques:

- [ADR-0001](docs/adr/0001-cerebro-hibrido-bdi.md) — cérebro híbrido BDI (Utility + GOAP + Executor).
- [ADR-0004](docs/adr/0004-filosofia-de-performance.md) — filosofia de performance: o cooldown torna o bot I/O-bound, então **CPU entre ações é efetivamente grátis** → favorecer inteligência, não economia de CPU.
- [ADR-0007](docs/adr/0007-planejador-astar-do-zero.md) — planejador A\* escrito do zero.
- [ADR-0013](docs/adr/0013-entrega-incremental-camadas.md) — a decisão de *processo* que emoldura as demais: entrega em camadas L0→L3.
- [ADR-0019](docs/adr/0019-estimador-de-combate.md) — estimador de combate (`estimate_fight`) e seleção por gate de vitória (`best_fightable`).

Índice completo: [`docs/adr/README.md`](docs/adr/README.md).

---

## Próximos passos (candidatos)

Rumo ao objetivo de season, a maior alavanca é **abrir mecânicas novas** (eixo 2) — um bot que só coleta e luta ainda não fecha o loop de progressão. Ordem sugerida, cada fatia destravando a seguinte:

1. ~~**Combate**~~ — ✅ feito: `Step::Fight` + `Candidate::Fight` (com gate de HP) na L1, `Fight` action + `plan_fight`/`plan-fight` na L2 (ver [ADR-0019](docs/adr/0019-estimador-de-combate.md)). Falta calibrar a fórmula `dmg` de `estimate_fight` contra um `FightData` real e rodar a verificação ao vivo contra a API.
2. **Crafting + withdraw** — transformar recursos em gear/valor.
3. **Tasks (Tasksmaster)** — o loop de progressão que o jogo premia.

Follow-ups menores de consolidação do L1 (parkados): histerese anti-churn Gather↔Deposit↔Fight; override *life-first* (Rest sempre vence quando HP muito baixo); idle gracioso quando inventário cheio + sem banco no mapa; integrar o A\* (L2) dentro do modo reativo da L1; modelar níveis/XP **por skill** (hoje a Utility só olha o `level` geral); calibrar `estimate_fight` contra combate real.
