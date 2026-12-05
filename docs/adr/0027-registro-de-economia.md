# ADR-0027: Registro de economia em arquivo, um por season, separado das decisões

- **Status:** Aceito; o "sem banco de dados" foi substituído pelo ADR-0035 (o registro de economia continua em arquivo)
- **Data:** 2026-12-05
- **Relacionado:** ADR-0012 (persistência em disco, sem DB), ADR-0020 (bot como servidor da UI)
- **Implementação:** ✅ Implementado: `brain::ledger`, `brain::ledger_view`, `brain::ledger_store`. 🟡 Ainda não observado no jogo real.

## Contexto

A aba Economia precisa mostrar o ouro ao longo do tempo, os negócios e o motivo de cada um. A API guarda os negócios por só 7 dias, não guarda o saldo ao longo do tempo e não sabe por que o bot negociou.

## Decisão

1. **O bot grava um registro só de acréscimo** (`economy-s{n}.jsonl`, uma linha JSON por registro: ouro, negócio, motivo, negócio com NPC) na pasta do `control.json`. Um arquivo por season: o jogo zera, o registro também.
2. **As últimas leituras ficam em `economy-last.json`**, para a tela abrir com o bot parado, marcada com a hora do dado.
3. **Dado de exibição não vira dado de decisão.** O histórico de preço lido só para a tela fica num mapa próprio (`EconomyStore`), fora do `AccountState`: se entrasse no histórico do mercado, mudaria compras e vendas.
4. **O bot calcula, a UI desenha.** Totais, alertas e somas por item saem prontos no protocolo (v8). A UI não chama a API do jogo e não conhece o token.
5. **Falha não derruba nada.** Leitura extra que falha mantém o valor anterior; linha ilegível é ignorada; erro de escrita é logado uma vez.

## Alternativas

- **Só o estado atual:** sem tendência e sem vendas.
- **Só o histórico do jogo:** negócios reais, mas somem em 7 dias e sem motivo.
- **Banco de dados:** dependência nova para poucos milhares de linhas por season.

## Consequências

- O gráfico de ouro, os motivos e os negócios com NPC começam quando a gravação começa; não há preenchimento retroativo.
- Cada refresh do mercado faz algumas leituras de dados a mais (histórico próprio, pendências, eventos, vagas do banco).
- O arquivo é lido inteiro no boot e fica em memória; o tamanho é limitado pela season.
