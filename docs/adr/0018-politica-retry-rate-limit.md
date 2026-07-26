# ADR-0018: Política de retry para rate limit (429) na camada de transporte HTTP

- **Status:** Aceito
- **Data:** 2026-07-26
- **Relacionado:** ADR-0016 (resiliência do Executor — classificação de erros + retry), ADR-0004 (filosofia de performance: I/O-bound)
- **Implementação:** ✅ `client/http.rs` (`HttpGameClient::send_with_retry`); `GameError::RateLimited` em `client/error.rs`.

## Contexto

A API do ArtifactsMMO aplica rate limit por token: sob rajada de chamadas, alguma requisição HTTP recebe `429`. Isso é distinto do `499` (cooldown de personagem) e dos erros fatais de jogo (inventário cheio, recurso inexistente): `429` é o transporte sendo rejeitado *antes* de qualquer processamento de jogo — não tem relação com o estado do personagem, só com a taxa de chamadas.

Esse retry já existe conceitualmente no Executor (L0) via ADR-0016, que classifica `GameError` decodificado em transitório × fatal e retenta os transitórios (incluindo `Api { code: 429 }`, já mapeado como `GameError::RateLimited`). Mas aquele retry acontece **depois** da resposta já ter sido decodificada em `GameError` — ou seja, depois de pelo menos uma viagem completa de rede + parse. Faz sentido também amortecer 429 **antes** disso, na camada crua de HTTP, para que o Executor só veja `RateLimited` quando o rate limit realmente persistir além de algumas tentativas rápidas.

## Decisão

Implementar o retry de 429 dentro de `HttpGameClient::send_with_retry`, um wrapper que recebe uma **closure** que reconstrói o `RequestBuilder` a cada tentativa (em vez de `try_clone()`, que devolve `None` para bodies não clonáveis — reconstruir é barato, cold path, e sempre funciona) e chama `.send()` internamente:

- **Escopo:** retry no nível de transporte HTTP cru, **antes** da decodificação da resposta (`handle_response`). É uma camada distinta e anterior ao retry do Executor (ADR-0016), que atua **depois** da resposta já ter virado `GameError` classificado. As duas se compõem: se o retry aqui se esgota, o 429 vira `GameError::RateLimited`, que o Executor trata como transitório e pode retentar de novo em nível mais alto (com o backoff fixo de 2s do ADR-0016) — a mesma falha pode atravessar as duas camadas em sequência, cada uma com sua própria paciência.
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
- Duas camadas de retry para o mesmo tipo de erro (aqui e no Executor, ADR-0016) exigem manter a fronteira clara na cabeça: esta ADR só cobre o status HTTP 429 cru; a ADR-0016 cobre `GameError` já classificado (incluindo `RateLimited` remanescente). Um leitor apressado pode achar que é redundante — não é: são estágios diferentes do mesmo pipeline.
- `MAX_ATTEMPTS`/`BASE_BACKOFF_MS` fixos podem ser sub/superdimensionados sob rate limit sustentado; nesse caso o `RateLimited` esgotado sobe para o Executor, que tem sua própria paciência (ADR-0016) — não fica sem rede de segurança.

**Notas:**
- A costura entre as duas camadas é deliberada: um 429 que sobrevive às 3 tentativas rápidas daqui vira exatamente o mesmo `GameError::RateLimited` que o `is_transient` do Executor já sabia tratar antes desta ADR existir — nenhuma mudança de contrato foi necessária na L0 para isso funcionar.
