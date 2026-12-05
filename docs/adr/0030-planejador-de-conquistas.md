# ADR-0030: O objetivo do bot são conquistas, ranqueadas por pontos por hora

- **Status:** Aceito
- **Data:** 2026-11-28 (registrado retroativamente em 2026-12-05)
- **Relacionado:** spec `2026-11-28-achievement-planner-design`; ADR-0014 (scoring), ADR-0023 (gear), ADR-0025 (alcançáveis), ADR-0029 (multi-personagem)
- **Implementação:** ✅ `planner/` (`cost`, `rank`, `feedback`), `brain/achieve.rs`, modo `plan`. Falta: o objetivo `favor` (altar).

## Contexto

O ranking da season é por pontos de conquista **da conta**. Até então o bot jogava bem (gear, treino, economia, pedidos), mas nada olhava as conquistas.

## Decisão

1. **Precificar em segundos** cada objetivo restante, ou marcá-lo como bloqueado, com o motivo.
2. **Ranquear por pontos por hora** de trabalho restante, creditando o trabalho que avança várias conquistas.
3. **Distribuir uma meta por personagem**, com no máximo 3 na mesma moagem e histerese de 20% para trocar. Refeito a cada 50 ticks da conta.
4. **A meta é só mais um candidato da L1** (score 0,585; 0,62 se fixada pelo operador). Rest/Deposit urgentes e EquipLoadout continuam acima.
5. **Bloqueio vira pré-requisito** (nivelar, treinar, obter gear) quando ele tem preço.
6. **Calibrar o custo** pelo progresso medido entre leituras (média móvel, multiplicador entre 0,25 e 4).

Tudo é lido da API: nada é específico de uma season.

## Alternativas consideradas

- **Lista de prioridades escrita à mão:** quebra a cada season.
- **Otimizador do calendário da season inteira:** fica para depois que as estimativas forem validadas.

## Consequências

- O ranking é guloso: não é um plano ótimo da season.
- A qualidade depende do modelo de custo, que não conta tudo (ver ADR-0023 e ADR-0025).
- O controle do operador (fixar, pular, pausar) age sobre estas metas.
