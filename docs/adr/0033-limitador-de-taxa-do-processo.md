# ADR-0033: Um limitador de taxa por processo, a 79% dos limites

- **Status:** Aceito
- **Data:** 2026-11-27 (registrado retroativamente em 2026-12-05)
- **Relacionado:** spec `2026-11-27-multichar-design`; ADR-0018 (retry de 429), ADR-0029 (multi-personagem)
- **Implementação:** ✅ `client/limiter.rs` (`RateBudget`), ligado ao `HttpGameClient`.

## Contexto

Os limites da API são por IP: cinco personagens e as leituras de mercado dividem o mesmo orçamento. Só reagir ao 429 (ADR-0018) deixaria uma rajada de um lado atrasar todos.

## Decisão

1. **Um `RateBudget` para o processo inteiro**; cada request pega uma ficha antes de sair.
2. **Uso sustentado abaixo de 80%** de cada limite (ação e dados).
3. **Token bucket** para o ritmo e **janelas deslizantes** como teto duro.
4. **Fila FIFO por balde:** um personagem não fura a fila de outro.
5. Um `Retry-After` recebido bloqueia o balde, com teto de 60 s.

## Alternativas consideradas

- **Só o retry de 429 (ADR-0018):** reativo; continua como segunda linha.
- **Só token bucket:** permite capacidade mais recarga dentro de uma mesma janela e pode estourar o limite do servidor.

## Consequências

- Vale por processo: o modo `plan` tem limitador próprio, e rodá-lo junto do bot divide o limite do IP sem coordenação.
- O balde de conta tem só o limite por segundo (7/s), sem guarda dos 300/hora da doc, e **toda** request também o consome. A doc atual restringe esse balde aos endpoints de conta; o bot quase não os chama.
- Os números são constantes: se a API mudar os limites, é preciso atualizá-los (`GET /` os informa).
