# ADR-0018: Política de retry para rate limit (429) na camada de transporte HTTP

- **Status:** Aceito
- **Data:** 2026-07-26
- **Relacionado:** ADR-0016 (resiliência do Executor — classificação de erros + retry), ADR-0004 (filosofia de performance: I/O-bound)
- **Implementação:** ✅ `client/http.rs` (`HttpGameClient::send_with_retry`); `GameError::RateLimited` em `client/error.rs`.

## Contexto

A API do ArtifactsMMO aplica rate limit por token: sob rajada de chamadas, alguma requisição HTTP recebe `429`. Isso é distinto do `499` (cooldown de personagem) e dos erros fatais de jogo (inventário cheio, recurso inexistente): `429` é o transporte sendo rejeitado *antes* de qualquer processamento de jogo — não tem relação com o estado do personagem, só com a taxa de chamadas.

O Executor (L0) já tem sua própria política de retry (ADR-0016), que classifica `GameError` decodificado em transitório × fatal e retenta os transitórios. Mas aquele retry acontece **depois** da resposta já ter sido decodificada em `GameError` — ou seja, depois de pelo menos uma viagem completa de rede + parse. Faz sentido amortecer 429 **antes** disso, na camada crua de HTTP: absorver rajadas curtas de rate limit sem nem chegar a gerar um `GameError` para o Executor ver.

## Decisão

Implementar o retry de 429 dentro de `HttpGameClient::send_with_retry`, um wrapper que recebe uma **closure** que reconstrói o `RequestBuilder` a cada tentativa (em vez de `try_clone()`, que devolve `None` para bodies não clonáveis — reconstruir é barato, cold path, e sempre funciona) e chama `.send()` internamente:

- **Escopo:** retry no nível de transporte HTTP cru, **antes** da decodificação da resposta (`handle_response`). É uma camada distinta e anterior ao retry do Executor (ADR-0016), que atua **depois** da resposta já ter virado `GameError` classificado. **As duas NÃO se compõem hoje**: quando este retry se esgota, `map_error_code` mapeia 429 sempre para `GameError::RateLimited` — e `is_transient` (Executor) **não** lista `RateLimited` entre os transitórios, então o erro sobe como **fatal** para a L0. Ou seja: um 429 que sobrevive às 3 tentativas rápidas daqui aborta o `Step` em vez de ser retentado de novo em nível mais alto. Essa é uma fronteira deliberada, não um bug de composição — ver a nota sobre o seam em `## Consequências`.
- **Tentativas:** `MAX_ATTEMPTS = 3`.
- **Backoff:** honra o header `Retry-After` (segundos) quando presente na resposta 429; senão, exponencial `BASE_BACKOFF_MS = 200` deslocado por tentativa (`200 << (attempt - 1)`) → 200ms, depois 400ms.
- **O que é retryable:** **somente HTTP 429**. Qualquer outro status — sucesso ou erro — retorna imediatamente para `handle_response` decodificar. Ao contrário do ADR-0016 (que também retenta `499`/erro de rede na camada de erro já decodificado), esta camada não sabe nada sobre códigos de erro de jogo; só enxerga o status HTTP bruto.
- **Ao esgotar:** devolve `GameError::RateLimited { message: "429 after 3 attempts" }`.
- **Por que retry em 429 é seguro para AÇÕES (não só leituras idempotentes):** 429 significa que o servidor **rejeitou** a requisição por rate limit **antes** de processá-la — a ação (mover, coletar, lutar, etc.) não chegou a acontecer. Reenviar não duplica efeito nenhum, diferente de retentar um `200` cuja resposta se perdeu na rede. Essa é a garantia que torna o retry aqui seguro mesmo para POSTs de ação, não só para GETs de dado estático.

## Alternativas consideradas

- **Não retentar (fail-fast) e deixar todo 429 borbulhar direto para o Executor** — rejeitada: uma única rajada de rate limit mataria o loop `live`/`auto` sem necessidade, quando um recuo de milissegundos já resolveria na maioria dos casos.
- **Só honrar `Retry-After`, sem fallback exponencial** — rejeitada: o header é opcional; sem um exponencial de reserva, uma resposta 429 sem o header ficaria sem backoff nenhum (retry imediato, o que agrava o rate limit).
- **Adicionar jitter ao backoff** — adiada por YAGNI: com só 3 tentativas e um único cliente HTTP por processo, a chance de sincronização de retries entre chamadas concorrentes é baixa hoje; trivial de adicionar se a API castigar.
- **Retentar também `5xx`/erro de rede aqui, na camada HTTP** — rejeitada/adiada: essa classificação (transitório vs. fatal para códigos de erro de jogo, incluindo rede) já é responsabilidade do Executor (ADR-0016). Duplicar a lógica aqui criaria dois retries independentes disputando o mesmo erro (double-retry), sem ganho — a fronteira escolhida é: HTTP-transporte retenta só o status bruto 429; classificação de erro de jogo decodificado é problema da L0.

## Consequências

**Positivas:**
- Rate limit transitório (rajadas curtas) se resolve sozinho na camada de transporte, sem nunca chegar a virar `GameError::RateLimited` visível para o Executor na maioria dos casos.
- Honrar `Retry-After` quando presente é bom cidadão de API — evita insistir contra o que o próprio servidor pediu para esperar.
- `tokio::time::sleep` no backoff é I/O puro (devolve a thread ao runtime, zero busy-wait) — coerente com a filosofia de performance do ADR-0004: o bot já é I/O-bound pelo cooldown, então esse custo é irrelevante.

**Negativas / trade-offs:**
- `MAX_ATTEMPTS`/`BASE_BACKOFF_MS` fixos podem ser sub/superdimensionados sob rate limit sustentado; como `RateLimited` **não** é transitório para o Executor (ver Notas), um rate limit que dure mais que as 3 tentativas rápidas daqui **não** ganha uma segunda rodada de retry — o `Step` é abortado e borbulha para cima. Aceitável como sinal honesto ("o servidor está me limitando de verdade, não é só um blip"), mas é preciso ter clareza de que não há rede de segurança dupla aqui.
- Duas camadas de retry para nomes parecidos (`Api { code: 429 }` no `is_transient`, `RateLimited` no client) convidam a achar, à primeira leitura, que elas se encaixam — não se encaixam hoje (ver Notas). Vale manter esta ADR como referência para não reintroduzir essa suposição por engano.

**Notas:**
- **Seam conhecido (não implementado):** `is_transient` (Executor, ADR-0016) lista `Api { code: 429, .. }` entre os transitórios — mas esse braço é **código morto**: `map_error_code` (`client/error.rs`) mapeia HTTP 429 sempre para `GameError::RateLimited`, nunca para `Api { code: 429 }`. Na prática, um 429 que esgota o retry desta ADR chega à L0 como fatal. Se no futuro quisermos que o Executor também retente um 429 esgotado aqui (ex.: para tolerar rate limit sustentado com o backoff maior do ADR-0016), a mudança necessária é: adicionar `RateLimited` ao `is_transient` e remover o braço morto `Api { code: 429 }`. Anotado aqui de propósito para não se perder — no mesmo espírito da nota do `461` em ADR-0016.
