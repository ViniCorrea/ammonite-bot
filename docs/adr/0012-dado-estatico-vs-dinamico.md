# ADR-0012: Dado estático cacheado vs estado dinâmico relido (persistência em disco, sem DB)

- **Status:** Aceito; o "sem banco de dados" foi substituído pelo ADR-0035 (histórico em SQLite)
- **Data:** 2026-07-24
- **Relacionado:** design §5, §10 (Tier B-5, B-7); ADR-0010 (servidor autoritativo), ADR-0011 (clients)
- **Implementação:** 🟡 Parcial — `resources`, `maps`, `monsters` e `items` são cacheados em disco (`world/loader.rs` + `world/cache.rs`), invalidados pela versão do servidor; se a consulta de versão falhar no boot, o cache existente é usado. Estado do personagem sempre re-buscado. **Falta:** o **overlay dinâmico** como crença-com-`expiration` (o mercado é relido periodicamente e os eventos só alimentam a aba Economia).

## Contexto

O cérebro precisa de informação do jogo, e a tentação é dividir em "estático × dinâmico" com a fronteira **mundo × personagem**. **Investigar a doc oficial ao vivo mostrou que essa fronteira está errada** (ver seção "Descoberta"). A divisão correta é por **volatilidade**, em três categorias:

- **Definições estáticas do jogo** — receitas, stats de monstro, definições de item, geografia dos mapas e o conteúdo *padrão* de cada tile. Mudam só em **update / virada de season** (~4 meses). O planejador consulta muitas vezes por decisão.
- **Overlay dinâmico do mundo** — **eventos ativos** (`/events/active`), **preços/ordens do Grand Exchange**, **raids**. Mudam ao longo do dia, com validade explícita (`expiration`).
- **Estado dinâmico do personagem** — HP, posição, inventário, cooldown, níveis, task atual. Muda **a cada ação**; decisões críticas dependem dele estar fresco.

## Descoberta — o mundo NÃO é totalmente estático

Consulta ao servidor (`GET /events/active`) confirmou que **eventos sobrescrevem o conteúdo de tiles por tempo limitado**. Exemplo real capturado:

```
Corrupted Ogre  [monster:corrupted_ogre] em (8,-2)  substitui monster:ogre  dur 60min
```

O tile (8,-2), normalmente `ogre`, vira o monstro **exclusivo de evento** `corrupted_ogre` por 60min. Recursos exclusivos (`strange_rocks`) aparecem em tiles antes vazios. Logo: **"o que está no tile (x,y) agora" é uma camada dinâmica sobreposta ao mapa estático.** Além disso: GE tem preços movidos por jogadores, tasks são aleatórias, raids são agendadas, e seasons (~4 meses) resetam progresso e adicionam conteúdo.

## Decisão

- **Definições estáticas:** buscadas uma vez e **cacheadas em disco (JSON)**; carregadas no boot (do cache se existir, senão da API → grava o cache). Vivem num módulo de conhecimento do mundo (`world/`). **Invalidação por versão/season:** guardar a versão do jogo junto ao cache e regenerar quando o servidor reportar outra.
- **Overlay do mundo:** **re-buscado a cada ciclo de deliberação**, modelado como **crença com validade** (`expiration`). Alimenta o Utility (eventos = oportunidades com prazo).
- **Estado do personagem:** **sempre re-buscado** da API; nunca cacheado para decisão (o servidor é a verdade — ADR-0010).
- **Sem banco de dados.** Opcional futuro: persistir papéis/objetivos do Coordenador para retomar após restart.

## Alternativas consideradas

- **Fronteira "mundo estático × personagem dinâmico" (2 categorias)** — **rejeitada por evidência**: presumir o mundo imutável faria o cérebro planejar contra um estado já mudado (ir ao tile do `ogre` que virou `corrupted_ogre`, ou ignorar drops exclusivos de evento). Foi exatamente a premissa que a investigação derrubou.
- **Buscar tudo sempre da API (sem cache de definições)** — rejeitada: I/O redundante absurdo (o planejador consultaria receitas/recursos na rede várias vezes por decisão).
- **Cachear também estado do personagem / overlay do mundo** — rejeitada: arriscaria decidir sobre estado velho; contraria "servidor é a verdade". O `499` existe justamente porque o cliente não é a autoridade.
- **Banco de dados (SQLite/etc.)** — rejeitada (YAGNI): o volume é pequeno e o acesso é chave→valor simples; JSON em disco basta. Reconsiderar só se surgir necessidade concreta (consultas complexas, histórico).

## Consequências

**Positivas:**
- Evita I/O redundante (a alavanca real num sistema I/O-bound, ADR-0004) **sem** arriscar decisões sobre dados velhos — o cache cobre só o que de fato é imutável entre boots.
- Modelar eventos como crenças-com-validade **habilita inteligência emergente**: o Utility pode largar a rotina para aproveitar um evento antes que expire (o oposto de um `if` fixo).
- Boot rápido após o primeiro; as definições funcionam offline.
- Separação clara de responsabilidades no código (`world/` definições × overlay dinâmico × `models/` personagem).

**Negativas / trade-offs:**
- Três categorias em vez de duas: mais código de modelagem (o overlay precisa de tipos com `expiration` e re-fetch por ciclo). Justificado — a alternativa é um cérebro que erra.
- O cache estático fica desatualizado numa virada de season — por isso a invalidação por versão deixa de ser "nota de rodapé" e vira mecanismo previsto.
