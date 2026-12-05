# ADR-0024: O bot guarda o que pontuou e a interface desenha a decisão

- **Status:** Aceito
- **Data:** 2026-12-04
- **Relacionado:** spec `2026-12-04-decision-view-design`; ADR-0020 (servidor da interface)
- **Implementação:** ✅ Implementado: `brain::trace`, `Telemetry::decision`, `GET /api/decisions`, tela de Decisões em `ui/`. Falta ver contra o jogo real.

## Contexto

A cada tick a L1 pontua todas as opções, escolhe a maior e joga os scores fora. O log diz o que foi feito, não o que perdeu nem a que objetivo a ação servia.

## Decisão

1. **Gravar no momento da decisão.** `decide_traced` usa a mesma lista e a mesma escolha de `decide`; nada é recalculado depois. Com a telemetria desligada, nada é computado.
2. **Cadeia separada da disputa.** `brain::trace::chain` monta o objetivo que a ação serve (conquista, gear, tarefa, papel, pedido) e a árvore de receitas.
3. **Histórico só em memória**: 100 decisões por personagem, mantido entre Stop e Start, perdido ao reiniciar o serviço.
4. **Fora do snapshot.** A interface pede por HTTP ao abrir a tela; as novas chegam por evento (`DecisionMade`, `DecisionFinished`). Protocolo 6.

## Alternativas consideradas

- **Só a decisão ao vivo:** menor, mas uma decisão estranha some no instante seguinte.
- **Desenhar a partir do log:** o log nunca registra as opções que perderam.

## Consequências

- Os scores são quase todos degraus fixos de prioridade; a tela explica cada tipo em texto. Mudar a ordem dos scores exige rever os textos (`ui/src/i18n/messages.ts`, `decisions.kind`).
- A cadeia é um desenho: conta o estoque como está e não reparte um ingrediente entre ramos, diferente do resolvedor.
- Opções que a L1 não gerou (ex.: luta barrada pelo HP) não aparecem.
- Os eventos de decisão vão a todo cliente conectado, para todos os personagens (poucos KB por cooldown).
