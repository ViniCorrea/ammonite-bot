# ADR-0035: Histórico em SQLite, uma linha por ação

- **Status:** Aceito
- **Data:** 2026-12-05
- **Relacionado:** ADR-0012 e ADR-0027 (substitui o "sem banco de dados" dos dois), ADR-0004 (bot I/O-bound), ADR-0034 (logs)
- **Implementação:** ✅ Completa: gravação e `history` em `/api/health` (`history/`), consulta em `/api/history` (`history/query.rs`), aba Histórico e aviso na interface. A gravação foi conferida no jogo real; a tela ainda não foi observada com dados reais.

## Contexto

Queremos níveis, ouro, drops e erros ao longo do tempo, e poder fazer perguntas que não foram previstas (ex.: taxa de drop por monstro). O XP e os itens que a API devolve eram descartados, a evolução de níveis não era guardada e os erros somem com a rotação de 14 dias do log. O passado não se recupera.

## Decisão

1. **SQLite só para o histórico** (`rusqlite` com `bundled`). Estado atual e caches continuam em JSON.
2. **Uma linha por ação** (`action`, `item`), mais mudanças de nível (`level`) e reinícios e disparos do circuit-breaker (`event`).
3. **Um arquivo por season** (`history-s{n}.db`, ao lado do `control.json`). Nada é apagado, e um arquivo que não abre fica como está.
4. **O jogo nunca espera o disco:** uma thread própria grava (o SQLite é síncrono), alimentada por um canal limitado com envio sem bloqueio.
5. **Falha de escrita retém o lote** e o grava com o próximo. Só o que se perde de fato conta como descarte.
6. **A saúde vem do resultado real da gravação** (`ok`, `degraded`, `unavailable`), não de um `SELECT 1`, que passaria com o disco cheio. `/api/health` segue sempre 200.
7. WAL com `synchronous=NORMAL`; versão do esquema em `PRAGMA user_version`.

## Alternativas

- **Tudo em SQLite:** um mecanismo só, mas reescreve o que funciona e perde o JSON editável à mão.
- **Resumos por hora em JSON:** sem dependência, mas cada pergunta nova exige código e o detalhe somado se perde.
- **Turso:** ainda em beta. **DuckDB:** feito para análise, não para muitas escritas pequenas. **redb:** sem SQL.
- **PostgreSQL/TimescaleDB:** exigem um servidor para operar.
- **`sqlx`:** a thread e o canal explícitos pedem menos configuração e deixam visível onde o disco é tocado.
- **CQRS ou barramento de eventos:** um processo, um escritor e um leitor; chamadas diretas bastam.

## Consequências

- `rusqlite` com `bundled` compila o SQLite em C: o primeiro build fica mais lento e precisa de um compilador C.
- O arquivo cresce: cerca de 150 MB em 90 dias (estimativa grosseira, ~17 mil ações por dia).
- Uma saída forçada (segundo sinal) ou queda de energia perde os últimos registros.
- Um lote retido só é tentado de novo com o próximo registro ou no fechamento: com o bot parado, o estado fica `degraded` até lá.
