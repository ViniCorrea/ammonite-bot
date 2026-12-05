use std::time::Duration;

use crate::{client::{ActionClient, GameError}, models::{Character, Cooldown, GatherData, FightData, CraftData, WithdrawData, RecycleData, ItemStack,
    GeTransactionData, GeOrderCreatedData, NpcTransactionData, BankGoldData, UseData}, world::models::GeOrder};
use tokio::time::Instant;

// Quanto esperar por um cooldown. Fonte da verdade da DURAÇÃO: `total_seconds` do
// SERVIDOR — NÃO derivamos de `expiration - Utc::now()`, porque isso amarraria a
// espera à sincronia do relógio de PAREDE local. Em WSL2 o relógio da VM atrasa
// depois que o host suspende (drift); um relógio atrasado inflava `remaining` → o
// bot super-esperava pelo tanto do skew (bug observado: ~10s a mais num cooldown de
// 30s). Usando total_seconds, a espera fica imune a skew nos dois sentidos.
//
// PORÉM total_seconds sozinho super-espera ~UMA perna de rede: o servidor INICIOU o
// cooldown quando processou a ação (perna de SUBIDA atrás), mas só começamos a
// contar quando a RESPOSTA chega. Esse tempo já foi "gasto" esperando o round-trip.
// Descontamos ~rtt/2 (metade do round-trip) do sono para acordar mais perto do fim
// real do cooldown.
//
// Por que rtt/2 e não `expiration - now`? Porque o rtt é medido com `Instant`
// (relógio MONOTÔNICO — imune a skew por construção), não com o relógio de parede.
// E erra pro lado SEGURO: a perna de DESCIDA real (a resposta, corpo maior) tende a
// ser >= rtt/2, então subtrair rtt/2 ainda super-espera um tiquinho — nunca acorda
// mais que ~rtt/2 cedo → risco de 499 mínimo. (O clamp `min(expiration-now, total)`
// reintroduziria o relógio de parede E poderia acordar cedo sob relógio adiantado,
// pagando um backoff de 2s no 499 — prejuízo líquido. Por isso rtt/2 monotônico.)
//
// PERF: função pura (não dorme, não faz I/O) — só aritmética de Duration. Por ser
// pura, dá pra testar a duração diretamente passando um `rtt` fixo, sem tempo real.
fn cooldown_duration(cooldown: &Cooldown, rtt: Duration) -> Duration {
    // .max(0): total_seconds é i64; um valor negativo (não deveria ocorrer) viraria
    // um u64 gigante no cast e dormiria "para sempre". O clamp barra isso.
    let base = Duration::from_secs(cooldown.total_seconds.max(0) as u64);
    // saturating_sub: se rtt/2 >= base, o resultado satura em ZERO (Duration não tem
    // negativo). Nunca "estoura" pra baixo.
    base.saturating_sub(rtt / 2)
}

pub async fn wait_for_cooldown(cooldown: &Cooldown, rtt: Duration) {
    // UI: a espera acontece DENTRO da chamada da ação, então este é o único ponto de onde a
    // contagem regressiva pode partir. Fora de um escopo de telemetria (REPL), nada.
    // PERF: as Strings da vista só são clonadas com a telemetria ligada.
    crate::telemetry::current(|t, name| {
        if t.is_enabled() {
            let view = protocol::CooldownView {
                expires_at: cooldown.expiration.clone(),
                total_seconds: u32::try_from(cooldown.total_seconds.max(0)).unwrap_or(u32::MAX),
                reason: cooldown.reason.clone(),
            };
            t.cooldown(name, view, u32::try_from(rtt.as_millis()).unwrap_or(u32::MAX));
        }
    });
    let dur = cooldown_duration(cooldown, rtt);
    if !dur.is_zero() {
        // PERF: tokio::time::sleep registra um timer e devolve a thread ao runtime —
        // I/O puro, zero busy-wait (o bot é I/O-bound pelo cooldown de qualquer forma).
        tokio::time::sleep(dur).await;
    }
}

// UI: o personagem que a resposta da ação acabou de trazer, publicado ANTES da espera do
// cooldown — senão, durante uma ação longa, a UI mostraria HP/posição/ouro de antes até o
// próximo tick. A vista vai com o nome do ESCOPO (o nome da spec, o mesmo com que a telemetria
// conhece o personagem), não com o `c.name` da API. Fora de um escopo de telemetria ligada, nada.
// PERF: a vista (skills, equipamento) só é montada com a telemetria ligada; o `c.name` clonado
// por `character_view` é descartado na troca pelo nome do escopo (1 String por ação, irrelevante).
fn publish_character(c: &Character) {
    crate::telemetry::current(|t, name| {
        if t.is_enabled() {
            let mut view = crate::telemetry::convert::character_view(c);
            view.name = name.to_string();
            t.character(view);
        }
    });
}

pub async fn status<C: ActionClient>(client: &C, name: &str) -> Result<Character, GameError> {
    client.get_character(name).await
}

pub async fn move_to<C: ActionClient>(client: &C, name: &str, x: i32, y: i32) -> Result<Character, GameError> {
    // Marca ANTES da chamada; `sent.elapsed()` DEPOIS é o round-trip (rtt). Instant
    // é monotônico (não é afetado por ajuste de relógio). Sob testes com
    // start_paused o relógio virtual não avança durante I/O real → rtt ≈ 0 → sem
    // desconto (não há latência real a compensar); em produção, rtt é o real.
    let sent = Instant::now();
    let move_data = client.move_character(name, x, y).await?;
    let rtt = sent.elapsed();
    publish_character(&move_data.character);
    wait_for_cooldown(&move_data.cooldown, rtt).await;
    Ok(move_data.character)
}

pub async fn gather<C: ActionClient>(client: &C, name: &str) -> Result<GatherData, GameError> {
    let sent = Instant::now();
    let gather_data = client.gather(name).await?;
    let rtt = sent.elapsed();
    publish_character(&gather_data.character);
    wait_for_cooldown(&gather_data.cooldown, rtt).await;
    Ok(gather_data)
}

pub async fn rest<C: ActionClient>(client: &C, name: &str) -> Result<Character, GameError> {
    // Mesmo protocolo de cooldown de move_to/gather: marca antes, mede o rtt
    // monotônico depois, espera o cooldown descontando rtt/2. Não duplicamos a
    // lógica — reusamos wait_for_cooldown.
    let sent = Instant::now();
    let rest_data = client.rest(name).await?;
    let rtt = sent.elapsed();
    publish_character(&rest_data.character);
    wait_for_cooldown(&rest_data.cooldown, rtt).await;
    Ok(rest_data.character)
}

// Deposita TODO o inventário no banco (exceto tasks_coin, ver abaixo). Lê o personagem uma vez (para saber o que
// tem), então deposita cada slot não-vazio — uma chamada + cooldown por slot —
// e devolve o personagem final (inventário zerado).
//
// PERF: 1 get_character extra por episódio de depósito (para ler o inventário).
// Aceitável: depósito é raro, e mantém execute_step com assinatura uniforme
// (client, name, step) sem passar o Character adiante. Alternativa (threa­dar o
// Character pelo executor) evitaria a releitura mas invadiria run_plan/gather_loop.
// O laço é O(slots não-vazios); cada volta é I/O-bound pelo cooldown de qualquer forma.
pub async fn deposit<C: ActionClient>(client: &C, name: &str) -> Result<Character, GameError> {
    deposit_keeping(client, name, &[]).await
}

// Igual a `deposit`, mas poupa até `keep` unidades de cada código listado (staging da slice 3:
// ingredientes/intermediários da cadeia de gear ativa não vão ao banco, senão a L1 os
// recoletaria/sacaria logo depois). A reserva de tasks_coin vale igual. `keep` vazio = `deposit`.
// PERF: busca linear em `keep` por slot — O(slots × keep), ambos ~dezenas; cold path.
pub async fn deposit_keeping<C: ActionClient>(client: &C, name: &str, keep: &[(String, i32)]) -> Result<Character, GameError> {
    deposit_keeping_report(client, name, keep).await.map(|(c, _, _)| c)
}

// Igual a `deposit_keeping`, devolvendo também os códigos que NÃO couberam (462, banco cheio).
// Banco cheio só recusa código NOVO (sem slot livre); o que já tem pilha no banco empilha. Então um
// 462 pula AQUELE código e a varredura segue com os outros — parar no 1º erro deixava o resto na
// mochila e o Deposit (score de mochila cheia) repetia o mesmo erro até o circuit-breaker
// (review final da slice 5, C1). Nada coube = Ok com tudo no relatório (não é erro do laço).
// Terceiro valor: quantas unidades foram de fato depositadas (0 = varredura vazia: nenhuma ação com
// cooldown — o live_loop não a conta como tick bem-sucedido).
pub async fn deposit_keeping_report<C: ActionClient>(client: &C, name: &str, keep: &[(String, i32)]) -> Result<(Character, Vec<String>, i32), GameError> {
    let mut character = client.get_character(name).await?;
    // Orçamento por código, consumido slot a slot (o mesmo código pode, em tese, ocupar 2 slots).
    let mut budget: Vec<(&str, i32)> = keep.iter().map(|(c, q)| (c.as_str(), *q)).collect();
    // Coletamos (code, qty) ANTES do laço: o borrow de `character.inventory` não
    // pode coexistir com a reatribuição de `character` dentro do laço. Clonar os
    // poucos codes é mais simples que dançar com o borrow-checker aqui.
    // PERF: aloca um Vec pequeno (<= slots) + clona os codes não-vazios. Cold path.
    // tasks_coin FICA no inventário: a L1 conta coins só no inventário (aceitar/cancelar
    // task de item exige coin na mão) — visto ao vivo: o depósito levou o único coin.
    // Só uma reserva (TASKS_COIN_RESERVE) fica; o excedente vai ao banco, senão os coins
    // encheriam o inventário e o Deposit repetiria sem depositar nada (livelock).
    // Com reserva 2, o inventário só com a reserva nunca atinge DEPOSIT_FULL (salvo inv_max <= ~2).
    let to_deposit: Vec<(String, i32)> = character.inventory.iter()
        .map(|s| {
            let mut keep = if s.code == crate::models::TASKS_COIN { crate::models::TASKS_COIN_RESERVE } else { 0 };
            if let Some(b) = budget.iter_mut().find(|(c, _)| *c == s.code) {
                let spared = b.1.clamp(0, (s.quantity - keep).max(0));
                b.1 -= spared;
                keep += spared;
            }
            (s.code.clone(), s.quantity - keep)
        })
        .filter(|(_, q)| *q > 0)
        .collect();
    let mut not_fit = Vec::new();
    let mut deposited = 0;
    for (code, quantity) in to_deposit {
        let sent = Instant::now();
        let data = match client.deposit_item(name, &code, quantity).await {
            Ok(d) => d,
            // PERF: o 462 volta antes de qualquer cooldown (a ação não aconteceu): sem espera.
            Err(GameError::BankFull { .. }) => { not_fit.push(code); continue; }
            Err(e) => return Err(e),
        };
        let rtt = sent.elapsed();
        publish_character(&data.character);
        wait_for_cooldown(&data.cooldown, rtt).await;
        character = data.character;
        deposited += quantity;
    }
    Ok((character, not_fit, deposited))
}

// PERF: fight devolve FightData (contém Vec<Character> + logs) em vez de só
// Character — é 1 struct por ação (cold path, I/O-bound pelo cooldown), custo
// irrelevante; anotado por ser o ponto otimizável conforme aprendizado.
pub async fn fight<C: ActionClient>(client: &C, name: &str) -> Result<FightData, GameError> {
    let sent = Instant::now();
    let data = client.fight(name).await?;
    let rtt = sent.elapsed();
    // A resposta traz a party inteira: só ESTE personagem é deste escopo.
    if let Some(c) = data.characters.iter().find(|c| c.name.eq_ignore_ascii_case(name)) {
        publish_character(c);
    }
    wait_for_cooldown(&data.cooldown, rtt).await;
    Ok(data)
}

pub async fn craft<C: ActionClient>(client: &C, name: &str, code: &str, quantity: i32) -> Result<CraftData, GameError> {
    let sent = Instant::now();
    let data = client.craft(name, code, quantity).await?;
    let rtt = sent.elapsed();
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, rtt).await;
    Ok(data)
}

pub async fn withdraw<C: ActionClient>(client: &C, name: &str, code: &str, quantity: i32) -> Result<WithdrawData, GameError> {
    let sent = Instant::now();
    let data = client.withdraw(name, code, quantity).await?;
    let rtt = sent.elapsed();
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, rtt).await;
    Ok(data)
}

// Mesmo padrão de deposit(): um loop de chamadas sequenciais, uma por
// material, cada uma pagando seu próprio cooldown. Sem "sweep automático"
// (ao contrário de deposit, que varre TODO o inventário) — a lista já vem
// resolvida pela L1 (Candidate::Withdraw carrega exatamente o deficit).
pub async fn withdraw_many<C: ActionClient>(
    client: &C, name: &str, items: &[(String, i32)],
) -> Result<Character, GameError> {
    if items.is_empty() {
        return client.get_character(name).await;
    }
    let mut character = None;
    for (code, quantity) in items {
        let sent = Instant::now();
        let data = client.withdraw(name, code, *quantity).await?;
        let rtt = sent.elapsed();
        publish_character(&data.character);
        wait_for_cooldown(&data.cooldown, rtt).await;
        character = Some(data.character);
    }
    Ok(character.expect("items is non-empty, loop runs at least once"))
}

pub async fn recycle<C: ActionClient>(client: &C, name: &str, code: &str, quantity: i32) -> Result<RecycleData, GameError> {
    let sent = Instant::now();
    let data = client.recycle(name, code, quantity).await?;
    let rtt = sent.elapsed();
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, rtt).await;
    Ok(data)
}

// Consome um item (comida, poção...) e paga o cooldown. Como as demais ações não idempotentes,
// sem retry próprio: repetir poderia consumir duas vezes.
pub async fn use_item<C: ActionClient>(client: &C, name: &str, code: &str, quantity: i32) -> Result<UseData, GameError> {
    let sent = Instant::now();
    let data = client.use_item(name, code, quantity).await?;
    let rtt = sent.elapsed();
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, rtt).await;
    Ok(data)
}

// Equipa um item no slot. Paga o cooldown (3s) e devolve o Character já com o slot novo.
pub async fn equip<C: ActionClient>(client: &C, name: &str, code: &str, slot: &str, quantity: i32) -> Result<Character, GameError> {
    let sent = Instant::now();
    let data = client.equip(name, code, slot, quantity).await?;
    let rtt = sent.elapsed();
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, rtt).await;
    Ok(data.character)
}

// Desequipa o slot. Paga o cooldown e devolve o Character já sem o item.
pub async fn unequip<C: ActionClient>(client: &C, name: &str, slot: &str, quantity: i32) -> Result<Character, GameError> {
    let sent = Instant::now();
    let data = client.unequip(name, slot, quantity).await?;
    let rtt = sent.elapsed();
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, rtt).await;
    Ok(data.character)
}

// Tasks Master: ambas exigem estar no tile do mestre; cada uma paga seu cooldown.
pub async fn task_new<C: ActionClient>(client: &C, name: &str) -> Result<Character, GameError> {
    let sent = Instant::now();
    let data = client.task_new(name).await?;
    let rtt = sent.elapsed();
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, rtt).await;
    Ok(data.character)
}

pub async fn task_complete<C: ActionClient>(client: &C, name: &str) -> Result<Character, GameError> {
    let sent = Instant::now();
    let data = client.task_complete(name).await?;
    let rtt = sent.elapsed();
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, rtt).await;
    Ok(data.character)
}

pub async fn task_trade<C: ActionClient>(client: &C, name: &str, code: &str, quantity: i32) -> Result<Character, GameError> {
    let sent = Instant::now();
    let data = client.task_trade(name, code, quantity).await?;
    let rtt = sent.elapsed();
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, rtt).await;
    Ok(data.character)
}

pub async fn task_cancel<C: ActionClient>(client: &C, name: &str) -> Result<Character, GameError> {
    let sent = Instant::now();
    let data = client.task_cancel(name).await?;
    let rtt = sent.elapsed();
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, rtt).await;
    Ok(data.character)
}

// Leitura pura do banco (sem cooldown — espelha `status`, não `move_to`/`gather`/etc.).
// `item_code` vazio = banco inteiro.
pub async fn bank_items<C: ActionClient>(client: &C, item_code: &str) -> Result<Vec<ItemStack>, GameError> {
    client.get_bank_items(item_code).await
}

// ---- Mercado (slice 4) ----
// Mesmo protocolo de cooldown de craft/withdraw: marca antes, mede o rtt monotônico, espera
// `total_seconds - rtt/2`. Devolvem o `…Data` inteiro (não só o Character): quem chama precisa
// do payload — id da ordem criada (para cancelar depois), total pago/recebido (contabilidade
// de gasto diário), saldo do banco. Depósito/saque de ouro também pagam o cooldown que a
// resposta trouxer (o schema sempre traz `cooldown`; se vier 0, wait_for_cooldown não dorme).
// PERF: as 9 funções repetem as mesmas 4 linhas; um helper genérico sobre um closure async
// pouparia código, mas exigiria um bound `Fn() -> impl Future` mais difícil de ler — mantido
// explícito como o resto do arquivo (zero custo em runtime: tudo monomorfizado).

pub async fn ge_buy<C: ActionClient>(client: &C, name: &str, id: &str, quantity: i32) -> Result<GeTransactionData, GameError> {
    let sent = Instant::now();
    let data = client.ge_buy(name, id, quantity).await?;
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, sent.elapsed()).await;
    Ok(data)
}

pub async fn ge_create_sell_order<C: ActionClient>(client: &C, name: &str, code: &str, quantity: i32, price: i32) -> Result<GeOrderCreatedData, GameError> {
    let sent = Instant::now();
    let data = client.ge_create_sell_order(name, code, quantity, price).await?;
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, sent.elapsed()).await;
    Ok(data)
}

pub async fn ge_create_buy_order<C: ActionClient>(client: &C, name: &str, code: &str, quantity: i32, price: i32) -> Result<GeOrderCreatedData, GameError> {
    let sent = Instant::now();
    let data = client.ge_create_buy_order(name, code, quantity, price).await?;
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, sent.elapsed()).await;
    Ok(data)
}

pub async fn ge_cancel<C: ActionClient>(client: &C, name: &str, id: &str) -> Result<GeTransactionData, GameError> {
    let sent = Instant::now();
    let data = client.ge_cancel(name, id).await?;
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, sent.elapsed()).await;
    Ok(data)
}

pub async fn ge_fill<C: ActionClient>(client: &C, name: &str, id: &str, quantity: i32) -> Result<GeTransactionData, GameError> {
    let sent = Instant::now();
    let data = client.ge_fill(name, id, quantity).await?;
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, sent.elapsed()).await;
    Ok(data)
}

pub async fn npc_buy<C: ActionClient>(client: &C, name: &str, code: &str, quantity: i32) -> Result<NpcTransactionData, GameError> {
    let sent = Instant::now();
    let data = client.npc_buy(name, code, quantity).await?;
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, sent.elapsed()).await;
    Ok(data)
}

pub async fn npc_sell<C: ActionClient>(client: &C, name: &str, code: &str, quantity: i32) -> Result<NpcTransactionData, GameError> {
    let sent = Instant::now();
    let data = client.npc_sell(name, code, quantity).await?;
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, sent.elapsed()).await;
    Ok(data)
}

pub async fn deposit_gold<C: ActionClient>(client: &C, name: &str, quantity: i32) -> Result<BankGoldData, GameError> {
    let sent = Instant::now();
    let data = client.deposit_gold(name, quantity).await?;
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, sent.elapsed()).await;
    Ok(data)
}

pub async fn withdraw_gold<C: ActionClient>(client: &C, name: &str, quantity: i32) -> Result<BankGoldData, GameError> {
    let sent = Instant::now();
    let data = client.withdraw_gold(name, quantity).await?;
    publish_character(&data.character);
    wait_for_cooldown(&data.cooldown, sent.elapsed()).await;
    Ok(data)
}

// Leitura pura das ordens ativas da conta (sem cooldown — espelha bank_items).
pub async fn my_ge_orders<C: ActionClient>(client: &C) -> Result<Vec<GeOrder>, GameError> {
    client.get_my_ge_orders().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{character_at, MockGameClient};
    use crate::models::Cooldown;
    use std::time::Duration;

    // Cooldown com um `expiration` propositalmente absurdo: se a duração dependesse
    // do relógio local, esse timestamp mudaria o resultado. Como passamos a usar
    // total_seconds, ele é ignorado — é exatamente essa a prova de imunidade a skew.
    fn cd(total: i64, expiration: &str) -> Cooldown {
        Cooldown {
            total_seconds: total,
            remaining_seconds: total,
            expiration: expiration.to_string(),
            reason: "gathering".to_string(),
        }
    }

    // Nos testes de skew abaixo passamos rtt = ZERO de propósito: isola o
    // comportamento de imunidade a relógio do desconto de rtt (com ZERO, a duração
    // é exatamente total_seconds). O desconto tem seus próprios testes logo depois.

    #[test]
    fn duracao_ignora_expiration_no_passado() {
        // Relógio local "adiantado": expiration já passou. O código antigo daria
        // remaining < 0 → não esperava nada. Agora respeitamos total_seconds.
        assert_eq!(cooldown_duration(&cd(30, "2000-01-01T00:00:00Z"), Duration::ZERO), Duration::from_secs(30));
    }

    #[test]
    fn duracao_ignora_expiration_no_futuro_distante() {
        // O BUG reportado: relógio local ATRASADO → expiration parece muito à
        // frente → o código antigo super-esperava (30 + skew). Agora: total_seconds.
        assert_eq!(cooldown_duration(&cd(30, "2999-01-01T00:00:00Z"), Duration::ZERO), Duration::from_secs(30));
    }

    #[test]
    fn duracao_zero_quando_nao_ha_cooldown() {
        assert_eq!(cooldown_duration(&cd(0, "2999-01-01T00:00:00Z"), Duration::ZERO), Duration::from_secs(0));
    }

    #[test]
    fn duracao_clampa_total_negativo_a_zero() {
        // total_seconds negativo (não deveria ocorrer) NÃO pode virar um u64 gigante
        // no `as u64` — o .max(0) barra isso.
        assert_eq!(cooldown_duration(&cd(-5, "2999-01-01T00:00:00Z"), Duration::ZERO), Duration::from_secs(0));
    }

    #[test]
    fn duracao_desconta_metade_do_rtt() {
        // rtt de 2s → desconta 1s: o servidor iniciou o cooldown ~1s atrás (perna de
        // subida), então dos 30s sobram 29s a esperar.
        assert_eq!(cooldown_duration(&cd(30, "2999-01-01T00:00:00Z"), Duration::from_secs(2)), Duration::from_secs(29));
    }

    #[test]
    fn duracao_satura_em_zero_se_rtt_domina() {
        // rtt de 4s (rtt/2 = 2s) num cooldown de 1s → saturating_sub barra o negativo
        // e devolve ZERO (não esperamos nada; o round-trip já cobriu o cooldown).
        assert_eq!(cooldown_duration(&cd(1, "2999-01-01T00:00:00Z"), Duration::from_secs(4)), Duration::ZERO);
    }

    #[tokio::test]
    async fn deposit_with_empty_inventory_is_a_noop() {
        // character_at() já tem inventário vazio (Vec::new()). Sem slots com
        // quantity > 0, o `to_deposit` filtrado fica vazio — o laço não roda:
        // zero deposit_item, zero espera de cooldown. Trava esse fast-path.
        let mock = MockGameClient::new(character_at(0, 0));

        let result = deposit(&mock, "hero").await;

        assert!(result.is_ok());
        assert_eq!(mock.calls(), vec!["get_character(hero)".to_string()]);
    }

    #[tokio::test]
    async fn deposit_keeps_tasks_coin() {
        // Visto ao vivo: o Deposit levou o único tasks_coin para o banco e as tasks de item
        // ficaram sem coin para aceitar/cancelar. A reserva precisa ficar no inventário.
        use crate::client::deposit_ok;
        use crate::models::{InventorySlot, TASKS_COIN};
        let mut ch = character_at(0, 0);
        ch.inventory = vec![
            InventorySlot { slot: 0, code: TASKS_COIN.to_string(), quantity: 1 },
            InventorySlot { slot: 1, code: "copper_ore".to_string(), quantity: 5 },
        ];
        let mock = MockGameClient::new(ch);
        mock.push_deposit(Ok(deposit_ok()));

        deposit(&mock, "hero").await.unwrap();

        let deposits: Vec<String> = mock.calls().into_iter().filter(|c| c.starts_with("deposit_item")).collect();
        assert_eq!(deposits, vec!["deposit_item(copper_ore,5)".to_string()]);
    }

    #[tokio::test]
    async fn deposit_skips_codes_that_do_not_fit_and_deposits_the_rest() {
        // Banco cheio (462) só para códigos NOVOS: o que já tem pilha no banco entra. O código que
        // não coube é pulado (não aborta a varredura) e volta no relatório.
        use crate::client::deposit_ok;
        use crate::models::InventorySlot;
        let mut ch = character_at(0, 0);
        ch.inventory = vec![
            InventorySlot { slot: 0, code: "copper_ore".to_string(), quantity: 5 },
            InventorySlot { slot: 1, code: "new_gem".to_string(), quantity: 2 },
            InventorySlot { slot: 2, code: "feather".to_string(), quantity: 4 },
        ];
        let mock = MockGameClient::new(ch);
        mock.set_bank_full_codes(&["new_gem"]);
        for _ in 0..2 { mock.push_deposit(Ok(deposit_ok())); }
        let (_, skipped, n) = deposit_keeping_report(&mock, "hero", &[]).await.unwrap();
        assert_eq!(n, 9);
        assert_eq!(skipped, vec!["new_gem".to_string()]);
        let deposits: Vec<String> = mock.calls().into_iter().filter(|c| c.starts_with("deposit_item")).collect();
        assert_eq!(deposits, vec!["deposit_item(copper_ore,5)".to_string(), "deposit_item(new_gem,2)".to_string(),
            "deposit_item(feather,4)".to_string()]);
        // Nada coube: ainda Ok (não é erro do laço), tudo no relatório.
        let mut ch = character_at(0, 0);
        ch.inventory = vec![InventorySlot { slot: 0, code: "new_gem".to_string(), quantity: 2 }];
        let mock = MockGameClient::new(ch);
        mock.set_bank_full_codes(&["new_gem"]);
        let (c, skipped, n) = deposit_keeping_report(&mock, "hero", &[]).await.unwrap();
        assert_eq!(n, 0, "varredura vazia");
        assert_eq!(skipped, vec!["new_gem".to_string()]);
        assert_eq!(c.quantity_of("new_gem"), 2);
    }

    #[tokio::test]
    async fn deposit_keeping_spares_listed_quantities_and_coin_reserve() {
        // Staging da slice 3: os ingredientes da cadeia ativa ficam (até a quantidade pedida),
        // o resto vai ao banco; a reserva de tasks_coin continua valendo.
        use crate::client::deposit_ok;
        use crate::models::{InventorySlot, TASKS_COIN};
        let mut ch = character_at(0, 0);
        ch.inventory = vec![
            InventorySlot { slot: 0, code: TASKS_COIN.to_string(), quantity: 3 },
            InventorySlot { slot: 1, code: "copper_ore".to_string(), quantity: 18 },
            InventorySlot { slot: 2, code: "copper_bar".to_string(), quantity: 2 },
            InventorySlot { slot: 3, code: "feather".to_string(), quantity: 4 },
        ];
        let mock = MockGameClient::new(ch);
        for _ in 0..3 { mock.push_deposit(Ok(deposit_ok())); }

        let keep = vec![("copper_ore".to_string(), 10), ("copper_bar".to_string(), 5)];
        deposit_keeping(&mock, "hero", &keep).await.unwrap();

        let deposits: Vec<String> = mock.calls().into_iter().filter(|c| c.starts_with("deposit_item")).collect();
        assert_eq!(deposits, vec![
            "deposit_item(tasks_coin,1)".to_string(),
            "deposit_item(copper_ore,8)".to_string(),
            "deposit_item(feather,4)".to_string(),
        ]);
    }

    #[tokio::test]
    async fn deposit_banks_coins_above_reserve() {
        // Sem teto, coins acumulavam no inventário até travar o Deposit em loop (fullness >= 0.80).
        use crate::client::deposit_ok;
        use crate::models::{InventorySlot, TASKS_COIN};
        let mut ch = character_at(0, 0);
        ch.inventory = vec![InventorySlot { slot: 0, code: TASKS_COIN.to_string(), quantity: 7 }];
        let mock = MockGameClient::new(ch);
        mock.push_deposit(Ok(deposit_ok()));

        deposit(&mock, "hero").await.unwrap();

        let deposits: Vec<String> = mock.calls().into_iter().filter(|c| c.starts_with("deposit_item")).collect();
        assert_eq!(deposits, vec!["deposit_item(tasks_coin,5)".to_string()]);
    }

    #[tokio::test]
    async fn deposit_with_only_reserve_coins_deposits_nothing_for_coins() {
        use crate::models::{InventorySlot, TASKS_COIN};
        let mut ch = character_at(0, 0);
        ch.inventory = vec![InventorySlot { slot: 0, code: TASKS_COIN.to_string(), quantity: 2 }];
        let mock = MockGameClient::new(ch);

        deposit(&mock, "hero").await.unwrap();

        assert_eq!(mock.calls(), vec!["get_character(hero)".to_string()]);
    }

    #[tokio::test]
    async fn craft_chama_client_e_retorna_data() {
        let mock = MockGameClient::new(character_at(0, 0));
        let d = craft(&mock, "hero", "copper_dagger", 1).await.unwrap();
        assert!(mock.calls().iter().any(|c| c == "craft(hero)"));
        let _ = d.extra.details.xp; // compila → tipo certo
    }

    #[tokio::test]
    async fn withdraw_many_le_personagem_uma_vez_e_saca_cada_item() {
        let mock = MockGameClient::new(character_at(0, 0));
        let items = vec![("copper_ore".to_string(), 10), ("ash_wood".to_string(), 5)];

        withdraw_many(&mock, "hero", &items).await.unwrap();

        assert_eq!(
            mock.calls(),
            vec!["withdraw(hero)".to_string(), "withdraw(hero)".to_string()]
        );
    }
}
#[cfg(test)]
mod use_item_tests {
    use super::*;
    use crate::client::{character_at, MockGameClient};

    #[tokio::test]
    async fn use_item_calls_the_action_and_returns_the_new_character() {
        let mock = MockGameClient::new(character_at(0, 0));
        let d = use_item(&mock, "hero", "apple", 2).await.unwrap();
        assert_eq!(mock.calls(), vec!["use(hero,apple,2)".to_string()]);
        assert_eq!(d.cooldown.reason, "use");
    }
}
#[cfg(test)]
mod telemetry_tests {
    use super::*;
    use crate::client::{character_at, move_ok, MockGameClient};
    use crate::models::FightResult;
    use crate::telemetry::{scope, Telemetry};

    fn long_cooldown(reason: &str) -> Cooldown {
        Cooldown { total_seconds: 30, remaining_seconds: 30, expiration: "2999-01-01T00:00:00Z".into(), reason: reason.into() }
    }

    fn fleet() -> Telemetry {
        Telemetry::enabled(&[("hero".into(), "fighter".into()), ("ally".into(), "miner".into())])
    }

    // O timeout derruba a ação no meio da espera do cooldown (30 s): o que a UI vê ali é o que
    // ela mostraria durante a ação longa.
    #[tokio::test(start_paused = true)]
    async fn action_response_is_published_before_the_cooldown_wait() {
        let t = fleet();
        let mock = MockGameClient::new(character_at(0, 0));
        let mut d = move_ok(3, 4);
        d.cooldown = long_cooldown("movement");
        d.character.hp = 42;
        mock.push_move(Ok(d));

        let waiting = tokio::time::timeout(Duration::from_secs(5), scope(t.clone(), "hero", move_to(&mock, "hero", 3, 4))).await;

        assert!(waiting.is_err(), "ainda na espera do cooldown");
        let hero = &t.snapshot().unwrap().characters[0];
        assert!(hero.loaded);
        assert_eq!((hero.x, hero.y, hero.hp, hero.role.as_str()), (3, 4, 42, "fighter"));
        assert!(hero.cooldown.is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn fight_publishes_only_this_character_from_the_party() {
        let t = fleet();
        let mock = MockGameClient::new(character_at(0, 0));
        let ally = Character { name: "ally".into(), hp: 1, ..character_at(0, 0) };
        let hero = Character { hp: 7, ..character_at(0, 0) };
        mock.push_fight(Ok(FightData {
            cooldown: long_cooldown("fight"),
            fight: FightResult { result: "win".into(), turns: 1, opponent: "dummy".into(), logs: vec![], characters: vec![] },
            characters: vec![ally, hero],
        }));

        let waiting = tokio::time::timeout(Duration::from_secs(5), scope(t.clone(), "hero", fight(&mock, "hero"))).await;

        assert!(waiting.is_err());
        let snap = t.snapshot().unwrap();
        assert_eq!((snap.characters[0].loaded, snap.characters[0].hp), (true, 7));
        assert!(!snap.characters[1].loaded, "o outro membro da party não é publicado por este personagem");
    }

    #[tokio::test]
    async fn without_enabled_telemetry_actions_publish_nothing() {
        let mock = MockGameClient::new(character_at(0, 0));
        mock.push_move(Ok(move_ok(1, 1)));
        move_to(&mock, "hero", 1, 1).await.unwrap(); // fora de escopo
        mock.push_move(Ok(move_ok(2, 2)));
        scope(Telemetry::disabled(), "hero", move_to(&mock, "hero", 2, 2)).await.unwrap();
    }
}
