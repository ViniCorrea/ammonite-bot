# ADR-0018: Política de retry para rate limit (429) na camada de transporte HTTP

- **Status:** Aceito
- **Data:** 2026-07-26
- **Relacionado:** ADR-0016 (resiliência do Executor — classificação de erros + retry), ADR-0004 (filosofia de performance: I/O-bound)
- **Implementação:** ✅ `client/http.rs` (`HttpGameClient::send_with_retry`); `GameError::RateLimited` em `client/error.rs`; composição com o retry da L0 via `RateLimited` no `is_transient` (`brain/executor.rs`).

## Contexto

A API do ArtifactsMMO aplica rate limit por IP nestas chamadas (ver ADR-0033, que limita o ritmo antes de chegar ao 429): sob rajada de chamadas, alguma requisição HTTP recebe `429`. Isso é distinto do `499` (cooldown de personagem) e dos erros fatais de jogo (inventário cheio, recurso inexistente): `429` é o transporte sendo rejeitado *antes* de qualquer processamento de jogo — não tem relação com o estado do personagem, só com a taxa de chamadas.

O Executor (L0) já tem sua própria política de retry (ADR-0016), que classifica `GameError` decodificado em transitório × fatal e retenta os transitórios. Mas aquele retry acontece **depois** da resposta já ter sido decodificada em `GameError` — ou seja, depois de pelo menos uma viagem completa de rede + parse. Faz sentido amortecer 429 **antes** disso, na camada crua de HTTP: absorver rajadas curtas de rate limit sem nem chegar a gerar um `GameError` para o Executor ver.

## Decisão

Implementar o retry de 429 dentro de `HttpGameClient::send_with_retry`, um wrapper que recebe uma **closure** que reconstrói o `RequestBuilder` a cada tentativa (em vez de `try_clone()`, que devolve `None` para bodies não clonáveis — reconstruir é barato, cold path, e sempre funciona) e chama `.send()` internamente:

- **Escopo:** retry no nível de transporte HTTP cru, **antes** da decodificação da resposta (`handle_response`). É uma camada distinta e anterior ao retry do Executor (ADR-0016), que atua **depois** da resposta já ter virado `GameError` classificado. **As duas COMPÕEM:** quando este retry se esgota, `map_error_code` mapeia 429 sempre para `GameError::RateLimited`, e `is_transient` (Executor) **lista** `RateLimited` entre os transitórios — então um 429 que sobrevive às 3 tentativas rápidas daqui ganha uma **segunda rodada** de retry na L0, mais lenta (`MAX_RETRIES × BACKOFF` de 2s), como escalada para rate limit sustentado. Divisão de trabalho: a camada HTTP absorve a **rajada curta** (200/400ms); a L0 tolera o **limite prolongado**. (Ver a nota do seam em `## Consequências` — essa composição foi habilitada fechando um braço de código morto.)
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
- `MAX_ATTEMPTS`/`BASE_BACKOFF_MS` fixos podem ser sub/superdimensionados sob rate limit sustentado; como `RateLimited` **é** transitório para o Executor (ver Notas), um rate limit que dure mais que as 3 tentativas rápidas daqui **ganha** uma segunda rodada na L0 (`MAX_RETRIES × BACKOFF`, ~10s extras). O trade-off inverteu-se em relação à versão original desta ADR: agora há rede de segurança dupla, ao custo de insistir por mais tempo contra um servidor que já sinalizou limite. Se isso se mostrar mau cidadão sob limite prolongado, o ajuste é um `MAX_RETRIES` menor específico para `RateLimited`.
- As duas camadas de retry agora se encaixam de propósito (`RateLimited` no client, `RateLimited` no `is_transient`). O braço morto `Api { code: 429 }` foi removido do `is_transient` — ele sugeria um segundo caminho de 429 que `map_error_code` nunca produz.

**Notas:**
- **Seam fechado (2026-07-26):** originalmente `is_transient` (Executor, ADR-0016) listava `Api { code: 429, .. }` entre os transitórios — braço **morto**, porque `map_error_code` (`client/error.rs`) mapeia HTTP 429 sempre para `GameError::RateLimited`, nunca `Api { code: 429 }`. Enquanto esse braço existiu, um 429 que esgotava o retry desta ADR chegava à L0 como **fatal**. O seam foi fechado pela **Opção A**: trocou-se `Api { code: 429 }` por `RateLimited` no `is_transient`, então as duas camadas agora **compõem** — o Executor retenta um 429 sustentado com o backoff maior de 2s. Teste de regressão: `retries_rate_limited_then_succeeds` (`brain/executor.rs`). A **Opção B** considerada (manter `RateLimited` fatal como "sinal honesto", só removendo o braço morto) foi descartada: um loop `live` autônomo não deveria morrer por rate limit transitório.
