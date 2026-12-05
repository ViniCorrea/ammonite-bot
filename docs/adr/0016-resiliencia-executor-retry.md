# ADR-0016: Resiliência do Executor — classificação de erros + retry com backoff

- **Status:** Aceito
- **Data:** 2026-07-26 (registrado retroativamente: decisão tomada ao implementar o Executor)
- **Relacionado:** spec `2026-07-26-goap-execution-design`; ADR-0010 (servidor autoritativo / 461), ADR-0015 (Step), ADR-0004 (I/O-bound)
- **Implementação:** ✅ `brain/executor.rs` (`is_transient`, `execute_step_resilient`); erros em `client/error.rs`.

## Contexto

O Executor (L0) é a camada que **realmente faz a chamada** e espera o cooldown. É "burro" de propósito (não sabe re-planejar), mas roda contra uma rede real e uma API com erros esperados: cooldown (`499`), rate limit (`429`), blips de rede, e casos de borda como "já estou no destino" (`490`). Precisa de uma política clara de **o que retentar** e **o que deixar borbulhar** — senão ou ele morre à toa em erro transitório, ou insiste em erro fatal (inventário cheio, recurso inexistente) num laço inútil.

## Decisão

**Classificar cada `GameError` em transitório × fatal** e retentar só os transitórios, com backoff limitado:

- **Transitórios** (`is_transient`): `Network(_)`, `OnCooldown` (`499` — clock skew/corrida), `RateLimited` (rate limit `429` que sobreviveu ao retry da camada de transporte HTTP — ver ADR-0018). → espera `BACKOFF = 2s` e retenta, até `MAX_RETRIES = 5`; depois borbulha.
- **Caso especial de sucesso disfarçado:** `AlreadyAtDestination` (`490`) durante um `Move` é **sucesso**, não erro — o Executor relê o personagem (`get_character`) e segue.
- **Fatais** (todo o resto: inventário cheio, `404`, `Api` genérico): borbulham imediatamente. A L0 não sabe se recuperar; quem decide o próximo passo é a camada de cima (Utility/Planner).

Constantes nomeadas (`MAX_RETRIES`, `BACKOFF`) para achar/ajustar fácil.

## Atualização: passos não idempotentes

Um erro de **rede** pode chegar depois de o servidor já ter executado a ação (a resposta se perdeu). Repetir compraria, venderia ou consumiria de novo. Por isso `retryable` (`brain/executor.rs`) trata à parte os passos de mercado (compra, venda, cancelamento de ordem), o saque de ouro, o uso de consumível e a reciclagem: eles **só** são repetidos quando o servidor rejeitou antes de processar (`429` ou `499`), nunca após erro de rede. Os demais passos seguem `is_transient`.

## Alternativas consideradas

- **Fail-fast (não retentar nada)** — rejeitada: um `499` por corrida de relógio ou um blip de TCP mataria o loop `live`/`auto` sem motivo. Esses erros *somem* ao repetir.
- **Retry universal (retentar qualquer erro)** — rejeitada: transforma erros fatais (inventário cheio, recurso inexistente) em busy-loop que nunca converge e mascara bugs de decisão da camada de cima.
- **Backoff exponencial + jitter** — rejeitada *por ora* (YAGNI): a maioria dos transitórios aqui é cooldown, cuja espera correta já vem do `game::wait_for_cooldown`; 2s fixo é suficiente e legível. Trivial de trocar se a API castigar.
- **Tratar `461` (transação de banco) como transitório agora** — adiada: só ocorre com múltiplos personagens (ADR-0010), que ainda não existem. É a extensão *óbvia* do `is_transient` quando a L3 chegar — anotada aqui de propósito para não se perder.

## Consequências

**Positivas:**
- O loop reativo sobrevive aos erros esperados de uma API com cooldown sem código ad-hoc por chamador.
- A fronteira transitório/fatal deixa explícito o contrato: a L0 lida com ruído de rede; *decisão* é problema da camada de cima.
- `tokio::time::sleep` no backoff é I/O puro (não ocupa CPU) — coerente com ADR-0004.

**Negativas / trade-offs:**
- `MAX_RETRIES`/`BACKOFF` fixos podem ser sub/superdimensionados sob condições extremas; aceitável e ajustável.
- A lista de transitórios é manual — um código transitório novo da API exige lembrar de adicioná-lo (o `461` é o primeiro previsto).

**Notas:**
- Casa com "o servidor é a fonte da verdade" (ADR-0010): `499`/`429`/`461` são o servidor recusando; a resposta certa do cliente é esperar e reperguntar, não divergir.
