// Snapshot de mercado (GE + NPCs) e modelo de preços — funções puras, sem I/O.
//
// O `Market` é construído a partir de dados já baixados (ordens do GE, histórico de vendas,
// tabela de itens dos NPCs, tiles) e responde duas perguntas:
//   - `buy_offer`: qual a fonte mais barata e SEGURA para comprar `qty` de um item?
//   - `sell_quote`: por qual rota/preço vender `qty` de um item?
// Também concentra as constantes de segurança da economia e o guarda único de gasto
// (`may_spend`), usado tanto pelo resolver quanto pelo L1 — um só lugar para auditar.

use std::collections::HashMap;

use crate::world::models::{GeHistoryEntry, GeOrder, NpcItem};

/// Ouro que NUNCA é gasto (decisão do usuário no design do slice 4).
pub const GOLD_RESERVE: i32 = 300;
/// Teto de preço: nunca pagar (nem pedir) mais que `PRICE_CAP_FACTOR` × mediana recente.
pub const PRICE_CAP_FACTOR: f64 = 1.5;
/// Teto de gasto por dia (ouro). Limita o estrago de um bug de compra em loop.
/// 200 nas primeiras rodadas sem supervisão (usuário aprovou em 2026-11-27, a pedido dos
/// revisores: nenhuma compra decidida pelo bot foi vista ao vivo ainda; o ouro do banco agora
/// conta na riqueza, então só a reserva não limitaria o gasto). Subir depois de revisar as
/// primeiras linhas `compra:` do log.
pub const DAILY_SPEND_CAP: i32 = 200;
/// O snapshot de mercado é refeito a cada N ticks — nunca por tick (overlay volátil, rate limit).
pub const MARKET_REFRESH_TICKS: usize = 20;
/// Ordem própria é "velha" depois de 60 ticks = 3 ciclos de refresh do mercado. Dá tempo de a
/// ordem ser vista/preenchida por outros jogadores antes do cancel+repost, e limita o repost a
/// no máximo uma vez a cada 3 snapshots (sem spam de ações).
pub const STALE_ORDER_TICKS: usize = 60;
/// Limite do jogo: ≤ 100 ordens ativas por conta. Ao atingir, parar de postar.
pub const MAX_ACTIVE_ORDERS: usize = 100;
/// Mínimo de entradas de histórico para a mediana ser considerada confiável.
const MIN_HISTORY_FOR_MEDIAN: usize = 3;
/// Sem histórico: uma oferta do GE só é aceita até 3× a alternativa de referência.
const NO_HISTORY_OUTLIER_FACTOR: i64 = 3;
/// Piso de sanidade da VENDA no GE: nunca anunciar abaixo de `SELL_FLOOR_FACTOR` × mediana
/// (do histórico, ou das listagens atuais sem histórico). Protege contra listagem-isca a 1 ouro
/// que, com "mais barata − 1", faria o bot anunciar 100 unidades a 1.
pub const SELL_FLOOR_FACTOR: f64 = 0.5;
/// Sem mediana de histórico, a cotação de venda no GE só é confiável com pelo menos 3 ordens de
/// venda de outras contas, vindas de ≥ `MIN_ACCOUNTS_FOR_SELL` contas distintas. Com 1–2
/// listagens a "mediana das listagens" inclui a própria isca (uma ordem a 1 ouro → piso 0,5 →
/// cotação 1), então ela não protege nada.
pub const MIN_LISTINGS_FOR_SELL: usize = 3;
/// Contas distintas exigidas junto com `MIN_LISTINGS_FOR_SELL` (uma conta só pode semear o book).
const MIN_ACCOUNTS_FOR_SELL: usize = 2;

/// Taxa de câmbio ouro → ações (v1; re-medida na Task 6 do slice 4).
///
/// Calibração: `logs/api-capture.jsonl` de 2026-11-15T16:42 a 2026-11-18T18:02, 1025 ações
/// bem-sucedidas (status 200) do Vangorime: 498 fights, 209 rests, 187 gatherings, 64 moves,
/// 25 depósitos, 19 crafts, 2 task/complete e outras 21.
///   - ouro de fights: soma de `fight.characters[].gold` = 791 (média 1,59/fight, mediana 1);
///   - ouro de tasks: 2 × `rewards.gold` 200 = 400.
///
/// Total 1191 ouro — bate exatamente com `character.gold` indo de 139 para 1330 no mesmo log.
/// 1191 / 1025 ≈ 1,16 ouro por ação. Arredondamos PARA BAIXO, para 1,0: um valor menor torna o
/// ouro "mais caro" em ações e o bot compra menos (viés conservador contra gastar à toa).
///
/// Re-medido ao vivo (Task 6 do slice 4, run de 80 ticks): 1,17 ouro/ação só de lutas no run
/// (1,16 no log inteiro com tasks). As VENDAS não entram na conta (caem no ouro do BANCO; o
/// live_loop agora as soma em `vendas_creditadas_sessão` para a próxima re-medição).
pub const GOLD_PER_ACTION: f64 = 1.0;

/// Guarda ÚNICO de gasto: `true` só se gastar `unit_price × qty` mantém `gold ≥ GOLD_RESERVE`
/// e `spent_today + custo ≤ DAILY_SPEND_CAP`. Preço/quantidade ≤ 0, `spent_today` < 0 ou
/// qualquer overflow → `false`
/// (na dúvida, não gasta).
pub fn may_spend(gold: i32, unit_price: i32, qty: i32, spent_today: i32) -> bool {
    // Acumulado negativo = estado corrompido; não pode "liberar" teto extra.
    if unit_price <= 0 || qty <= 0 || spent_today < 0 {
        return false;
    }
    let Some(cost) = unit_price.checked_mul(qty) else { return false };
    let Some(left) = gold.checked_sub(cost) else { return false };
    let Some(spent) = spent_today.checked_add(cost) else { return false };
    left >= GOLD_RESERVE && spent <= DAILY_SPEND_CAP
}

/// Esforço (em ações) de comprar: 1 ação (a compra) + o ouro convertido em ações.
pub fn buy_effort(unit_price: i32, qty: i32) -> f64 {
    // f64 evita overflow de i32 no produto.
    1.0 + (unit_price as f64 * qty as f64) / GOLD_PER_ACTION
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfferSource {
    Ge { order_id: String, available: i32 },
    Npc { npc: String, tile: (i32, i32) },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuyOffer {
    pub source: OfferSource,
    pub unit_price: i32,
    /// Onde a compra acontece (tile do GE ou do NPC).
    pub tile: (i32, i32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SellRoute {
    /// Venda imediata ao NPC (`npc/sell`) pelo `sell_price` dele.
    Npc { npc: String, tile: (i32, i32), price: i32 },
    /// Ordem de venda no GE a este preço unitário (tile em `Market::ge_tile`).
    Ge { price: i32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SellQuote {
    pub route: SellRoute,
}

// Ordem de venda de OUTRA conta (nunca a nossa) — candidata a compra e concorrente na venda.
#[derive(Debug, Clone)]
struct Listing {
    id: String,
    account: Option<String>,
    price: i32,
    qty: i32,
}

#[derive(Debug, Clone)]
struct NpcQuote {
    npc: String,
    tile: (i32, i32),
    price: i32,
}

#[derive(Debug, Clone, Default)]
struct ItemMarket {
    // Ordenadas por (preço, id) — a primeira é a mais barata; desempate determinístico.
    listings: Vec<Listing>,
    // NPC (moeda ouro, tile conhecido) que nos VENDE mais barato.
    npc_buy: Option<NpcQuote>,
    // NPC (moeda ouro, tile conhecido) que nos PAGA mais.
    npc_sell: Option<NpcQuote>,
    // Mediana do histórico; só existe com ≥ MIN_HISTORY_FOR_MEDIAN preços > 0.
    median: Option<f64>,
    // Mediana de QUALQUER número de vendas (≥ 1): só serve ao teto de venda no GE.
    sales_median: Option<f64>,
    // Mediana dos preços das listagens de outras contas (uma por ordem, sem peso de quantidade);
    // referência do piso de venda quando não há histórico.
    listing_median: Option<f64>,
    // Nº de contas distintas entre as listagens (todas as `None` contam como UMA conta — viés
    // conservador: não sabemos se são a mesma).
    listing_accounts: usize,
    // Venda deste item recusada ao vivo (skip-list da L1): sem cotação de venda até o próximo
    // snapshot sem a exclusão. A compra não é afetada.
    no_sell: bool,
}

/// Snapshot imutável do mercado. Construído a cada `MARKET_REFRESH_TICKS`, consultado por tick.
#[derive(Debug, Clone, Default)]
pub struct Market {
    // PERF: índice por código do item → consultas O(1) + O(ordens do item); o build é O(n log n)
    // pela ordenação das listagens, pago uma vez por refresh (não por tick).
    items: HashMap<String, ItemMarket>,
    ge_tile: Option<(i32, i32)>,
}

impl Market {
    /// Monta o snapshot. Regras de filtragem (aplicadas UMA vez aqui, não em cada consulta):
    /// - ordens: só `type == "sell"`, de OUTRA conta (`account != Some(own_account)`, comparação
    ///   ignorando espaços nas pontas e maiúsculas/minúsculas ASCII; `None` = outra conta), com
    ///   preço e quantidade > 0;
    /// - NPC: só moeda "gold" (tasks_coin etc. não é preço em ouro), preço > 0 e tile do NPC
    ///   conhecido; `buy_price` null/0 → sem oferta de compra, `sell_price` null/0 → sem piso;
    /// - histórico: só preços > 0; mediana apenas com ≥ 3 entradas.
    pub fn build(
        orders: &[GeOrder],
        npc_items: &[NpcItem],
        history: &HashMap<String, Vec<GeHistoryEntry>>,
        own_account: &str,
        ge_tile: Option<(i32, i32)>,
        npc_tiles: &HashMap<String, (i32, i32)>,
    ) -> Market {
        let mut items: HashMap<String, ItemMarket> = HashMap::new();
        let own = own_account.trim();
        // Comparação tolerante: um espaço ou capitalização diferente vinda da API/.env não pode
        // fazer o bot "comprar" a própria ordem.
        let is_own = |acc: &str| acc.trim().eq_ignore_ascii_case(own);

        for o in orders {
            if !o.is_sell() || o.account.as_deref().is_some_and(is_own) {
                continue;
            }
            if o.price <= 0 || o.quantity <= 0 {
                continue;
            }
            // PERF: `entry(o.code.clone())` aloca a chave mesmo quando o item já existe; com
            // ~600 ordens por refresh é irrelevante (I/O-bound), então fica a forma simples.
            items.entry(o.code.clone()).or_default().listings.push(Listing {
                id: o.id.clone(),
                account: o.account.as_deref().map(|a| a.trim().to_ascii_lowercase()),
                price: o.price,
                qty: o.quantity,
            });
        }
        for m in items.values_mut() {
            m.listings.sort_by(|a, b| a.price.cmp(&b.price).then_with(|| a.id.cmp(&b.id)));
            // PERF: aloca um Vec de preços por item a cada refresh; poderia ler os preços direto
            // da lista já ordenada, mas a clareza vale mais aqui (refresh a cada 20 ticks).
            let prices: Vec<i32> = m.listings.iter().map(|l| l.price).collect();
            m.listing_median = median_of_sorted(&prices);
            // PERF: Vec + sort + dedup por item; poucas ordens por item, refresh a cada 20 ticks.
            let mut accounts: Vec<Option<&str>> = m.listings.iter().map(|l| l.account.as_deref()).collect();
            accounts.sort_unstable();
            accounts.dedup();
            m.listing_accounts = accounts.len();
        }

        for n in npc_items {
            if n.currency != "gold" {
                continue;
            }
            let Some(&tile) = npc_tiles.get(&n.npc) else { continue };
            let quote = |price: i32| NpcQuote { npc: n.npc.clone(), tile, price };
            if let Some(p) = n.buy_price.filter(|p| *p > 0) {
                let slot = &mut items.entry(n.code.clone()).or_default().npc_buy;
                // Mais barato vence; empate → menor nome de NPC (determinístico).
                let better = slot.as_ref().is_none_or(|q| (p, n.npc.as_str()) < (q.price, q.npc.as_str()));
                if better {
                    *slot = Some(quote(p));
                }
            }
            if let Some(p) = n.sell_price.filter(|p| *p > 0) {
                let slot = &mut items.entry(n.code.clone()).or_default().npc_sell;
                // Quem paga mais vence; empate → menor nome de NPC.
                let better = slot
                    .as_ref()
                    .is_none_or(|q| p > q.price || (p == q.price && n.npc < q.npc));
                if better {
                    *slot = Some(quote(p));
                }
            }
        }

        for (code, entries) in history {
            if let Some(sales) = median_price(entries, 1) {
                let m = items.entry(code.clone()).or_default();
                m.sales_median = Some(sales);
                m.median = median_price(entries, MIN_HISTORY_FOR_MEDIAN);
            }
        }

        Market { items, ge_tile }
    }

    /// Skip-list da L1 (Task 5): a ordem `id` (compra falhou: sumiu, esgotou, recusada) sai do
    /// book deste snapshot — nem oferta de compra nem referência de preço. Código desconhecido = no-op.
    // PERF: O(itens × listagens) por exclusão; raras (só em falha) e o book tem ~600 ordens.
    pub fn exclude_order(&mut self, id: &str) {
        for m in self.items.values_mut() {
            m.listings.retain(|l| l.id != id);
        }
    }

    /// Skip-list da L1: o NPC recusou vender `item` → sem oferta NPC de compra neste snapshot.
    pub fn exclude_npc_buy(&mut self, item: &str) {
        if let Some(m) = self.items.get_mut(item) {
            m.npc_buy = None;
        }
    }

    /// Skip-list da L1: a venda de `item` falhou → sem cotação de venda (GE e NPC) neste snapshot.
    pub fn exclude_sell(&mut self, item: &str) {
        if let Some(m) = self.items.get_mut(item) {
            m.no_sell = true;
        }
    }

    /// Tile do Grand Exchange (onde ordens são compradas/criadas/canceladas), se conhecido.
    pub fn ge_tile(&self) -> Option<(i32, i32)> {
        self.ge_tile
    }

    /// Mediana recente de preço do item (só com ≥ 3 vendas no histórico).
    pub fn median(&self, item: &str) -> Option<f64> {
        self.items.get(item).and_then(|m| m.median)
    }

    /// Melhor oferta para comprar `qty` unidades de `item`, ou `None` se não há oferta SEGURA.
    ///
    /// GE (v1): precisa de UMA ordem de venda de outra conta com `quantity ≥ qty` (não soma
    /// ordens); escolhe a mais barata entre essas. Exige tile do GE conhecido.
    /// NPC: `buy_price` em ouro (filtrado no build).
    ///
    /// Sanidade de preço, por ordem de prioridade:
    /// 1. Com mediana (≥ 3 vendas): rejeita qualquer fonte — GE **e** NPC — acima de
    ///    `PRICE_CAP_FACTOR × mediana`. Vale também para o NPC porque a regra do design é
    ///    "pagar > 1,5× a mediana é impossível"; o NPC é preço fixo, mas se o mercado vende bem
    ///    mais barato, comprar do NPC é pagar caro (melhor fabricar).
    /// 2. Sem mediana, com NPC: a oferta do GE só vale se ≤ 3× o preço do NPC.
    /// 3. Sem mediana e sem NPC: a oferta do GE só vale se existe OUTRA listagem (de outra conta)
    ///    do item e o preço escolhido ≤ 3× a mais barata dessas outras listagens. Ordem única →
    ///    rejeitada (não dá para distinguir preço justo de outlier). Obs.: a forma literal
    ///    "mais barata ≤ 3× a segunda" é sempre verdadeira com a lista ordenada; o que protege de
    ///    verdade é comparar a ordem ESCOLHIDA (que pode não ser a mais barata, por quantidade)
    ///    com a listagem alternativa mais barata.
    ///
    /// Entre as fontes que sobram vence a mais barata; empate → NPC (não mexe no mercado).
    pub fn buy_offer(&self, item: &str, qty: i32) -> Option<BuyOffer> {
        if qty <= 0 {
            return None;
        }
        let m = self.items.get(item)?;
        let within_median = |price: i32| m.median.is_none_or(|med| price as f64 <= PRICE_CAP_FACTOR * med);

        let npc = m.npc_buy.as_ref().filter(|q| within_median(q.price));

        let ge = self.ge_tile.and_then(|tile| {
            // `listings` já está ordenada → a primeira com quantidade suficiente é a mais barata.
            let (idx, best) = m.listings.iter().enumerate().find(|(_, l)| l.qty >= qty)?;
            let sane = if m.median.is_some() {
                within_median(best.price)
            } else if let Some(n) = m.npc_buy.as_ref() {
                (best.price as i64) <= NO_HISTORY_OUTLIER_FACTOR * n.price as i64
            } else {
                // Mais barata entre as OUTRAS listagens (≠ a escolhida).
                let other = m.listings.iter().enumerate().find(|(i, _)| *i != idx).map(|(_, l)| l.price);
                other.is_some_and(|p| (best.price as i64) <= NO_HISTORY_OUTLIER_FACTOR * p as i64)
            };
            sane.then(|| BuyOffer {
                source: OfferSource::Ge { order_id: best.id.clone(), available: best.qty },
                unit_price: best.price,
                tile,
            })
        });

        let npc = npc.map(|q| BuyOffer {
            source: OfferSource::Npc { npc: q.npc.clone(), tile: q.tile },
            unit_price: q.price,
            tile: q.tile,
        });

        match (ge, npc) {
            (Some(g), Some(n)) => Some(if g.unit_price < n.unit_price { g } else { n }),
            (g, n) => n.or(g),
        }
    }

    /// Como vender `qty` unidades de `item`.
    ///
    /// - Piso NPC: o maior `sell_price` em ouro (tile conhecido).
    /// - GE: só se existe ordem de venda de OUTRA conta (não inventamos preço a partir do
    ///   histórico) e o tile do GE é conhecido: preço = mais barata − 1 (mínimo 1), limitado a
    ///   `PRICE_CAP_FACTOR × mediana das vendas` (arredondado para baixo) com ≥ 1 venda registrada.
    /// - Piso de sanidade: o preço do GE precisa ser ≥ `SELL_FLOOR_FACTOR × referência`, onde a
    ///   referência é a mediana do histórico (≥ 3 vendas) ou, sem ela, a mediana das listagens
    ///   atuais de outras contas — esta última só com ≥ `MIN_LISTINGS_FOR_SELL` ordens de ≥ 2
    ///   contas distintas (senão não há referência e o GE é descartado). Abaixo disso o GE é descartado: vende ao NPC se houver, senão
    ///   `None` (não vende). Evita seguir uma listagem-isca a 1 ouro.
    /// - O GE só é escolhido se pagar ESTRITAMENTE mais que o NPC; empate ou abaixo do piso NPC →
    ///   NPC (venda imediata, sem ordem parada nem risco de não vender).
    ///
    /// v1: não considera preencher ordens de COMPRA (`ge_fill`) nem limita `qty` a 100 — o
    /// chamador (seleção de excedente) aplica os limites de quantidade do jogo.
    pub fn sell_quote(&self, item: &str, qty: i32) -> Option<SellQuote> {
        if qty <= 0 {
            return None;
        }
        let m = self.items.get(item).filter(|m| !m.no_sell)?;
        match (self.ge_price_of(m), m.npc_sell.as_ref()) {
            (Some(p), Some(n)) if p <= n.price => Some(npc_route(n)),
            (Some(p), _) => Some(SellQuote { route: SellRoute::Ge { price: p } }),
            (None, Some(n)) => Some(npc_route(n)),
            (None, None) => None,
        }
    }

    /// Preço que postaríamos AGORA no GE para `item` (mais barata − 1, teto da mediana, piso de
    /// sanidade — as mesmas regras de `sell_quote`), ou `None` se o GE não é cotável (sem tile,
    /// sem listagem, book fino, ou abaixo do piso). É a régua do undercut em `selling::stale_order`.
    pub fn ge_sell_price(&self, item: &str) -> Option<i32> {
        self.ge_price_of(self.items.get(item).filter(|m| !m.no_sell)?)
    }

    /// Maior sinal de preço do item no GE: o máximo entre a mediana do histórico e a listagem mais
    /// CARA de outra conta. Sem nenhum dos dois → `None`. Serve de guarda contra despejar no NPC
    /// um item que o GE diz valer muito mais (ver `selling::NPC_DUMP_GUARD_FACTOR`).
    // PERF: O(listagens do item) para achar a mais cara (a lista é ordenada por preço crescente,
    // então `last()` bastaria — o max explícito não depende dessa invariante; poucas ordens/item).
    pub fn ge_price_signal(&self, item: &str) -> Option<f64> {
        let m = self.items.get(item)?;
        let top = m.listings.iter().map(|l| l.price).max().map(f64::from);
        match (m.median, top) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }

    // Núcleo do preço de venda no GE (ver sell_quote / ge_sell_price).
    fn ge_price_of(&self, m: &ItemMarket) -> Option<i32> {
        let ge_price = self.ge_tile.and(m.listings.first()).map(|l| {
            let mut p = (l.price - 1).max(1);
            // O teto vale com qualquer venda registrada: raros quase nunca juntam 3 em 7 dias, e sem
            // teto o preço seguia a concorrente inflada (esmeralda a 2497 vendendo a ~900).
            if let Some(med) = m.sales_median {
                // Mediana > 0 garantida (só preços > 0 entram) → teto ≥ 1 após o max.
                p = p.min((PRICE_CAP_FACTOR * med).floor() as i32).max(1);
            }
            p
        });
        let reference = match m.median {
            Some(med) => Some(med),
            // Sem histórico: só confia nas listagens se houver book suficiente; senão descarta o GE.
            None if m.listings.len() >= MIN_LISTINGS_FOR_SELL
                && m.listing_accounts >= MIN_ACCOUNTS_FOR_SELL =>
            {
                m.listing_median
            }
            None => None,
        };
        ge_price.filter(|p| reference.is_some_and(|r| *p as f64 >= SELL_FLOOR_FACTOR * r))
    }

    /// Só a oferta de COMPRA do NPC (moeda ouro, tile conhecido), sem comparar com o GE nem com a
    /// mediana: a conquista npc_buy (slice 6) só conta compras em NPC, então o GE não serve.
    pub fn npc_buy_offer(&self, item: &str) -> Option<BuyOffer> {
        let q = self.items.get(item)?.npc_buy.as_ref()?;
        Some(BuyOffer { source: OfferSource::Npc { npc: q.npc.clone(), tile: q.tile }, unit_price: q.price, tile: q.tile })
    }

    /// Só a rota NPC de venda (o piso NPC de `sell_quote`), mesmo quando o GE pagaria mais. Usada
    /// quando postar no GE não é permitido (limite de ordens ativas atingido).
    pub fn npc_sell_quote(&self, item: &str) -> Option<SellQuote> {
        self.items.get(item).filter(|m| !m.no_sell)?.npc_sell.as_ref().map(npc_route)
    }

    /// Preço da listagem de venda mais barata de OUTRA conta (as nossas são filtradas no build).
    /// Referência para detectar ordem própria "furada" (undercut) por um concorrente.
    pub fn cheapest_listing(&self, item: &str) -> Option<i32> {
        // `listings` já está ordenada por (preço, id) no build.
        self.items.get(item)?.listings.first().map(|l| l.price)
    }
}

fn npc_route(n: &NpcQuote) -> SellQuote {
    SellQuote { route: SellRoute::Npc { npc: n.npc.clone(), tile: n.tile, price: n.price } }
}

/// Preço típico para a aba Economia: mediana com ≥ 3 vendas.
pub fn typical_price(entries: &[GeHistoryEntry]) -> Option<f64> {
    median_price(entries, MIN_HISTORY_FOR_MEDIAN)
}

/// Mediana dos preços > 0 do histórico (média dos dois do meio em quantidade par); `None` com
/// menos de `min` preços válidos.
// PERF: chamada 2x por item (piso/compra e teto), cada uma com seu Vec + sort; irrelevante aqui.
fn median_price(entries: &[GeHistoryEntry], min: usize) -> Option<f64> {
    // PERF: aloca um Vec por item com histórico a cada refresh; poderia usar
    // `select_nth_unstable` (O(n)) em vez de sort (O(n log n)), mas são ≤ dezenas de entradas.
    let mut prices: Vec<i32> = entries.iter().map(|e| e.price).filter(|p| *p > 0).collect();
    if prices.len() < min {
        return None;
    }
    prices.sort_unstable();
    median_of_sorted(&prices)
}

/// Mediana de uma fatia JÁ ORDENADA (média dos dois do meio em quantidade par); vazia → `None`.
fn median_of_sorted(prices: &[i32]) -> Option<f64> {
    let n = prices.len();
    if n == 0 {
        return None;
    }
    Some(if n % 2 == 1 {
        prices[n / 2] as f64
    } else {
        (prices[n / 2 - 1] as f64 + prices[n / 2] as f64) / 2.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "Vangorime";
    const GE: (i32, i32) = (5, 1);

    fn sell(id: &str, account: Option<&str>, code: &str, qty: i32, price: i32) -> GeOrder {
        GeOrder {
            id: id.into(),
            type_: "sell".into(),
            account: account.map(Into::into),
            code: code.into(),
            quantity: qty,
            price,
            created_at: "2026-11-18T00:00:00Z".into(),
        }
    }

    fn npc(code: &str, npc: &str, currency: &str, buy: Option<i32>, sell: Option<i32>) -> NpcItem {
        NpcItem {
            code: code.into(),
            npc: npc.into(),
            currency: currency.into(),
            buy_price: buy,
            sell_price: sell,
        }
    }

    fn hist(code: &str, prices: &[i32]) -> HashMap<String, Vec<GeHistoryEntry>> {
        let entries = prices
            .iter()
            .enumerate()
            .map(|(i, p)| GeHistoryEntry {
                order_id: format!("h{i}"),
                seller: "x".into(),
                buyer: "y".into(),
                code: code.into(),
                quantity: 1,
                price: *p,
                sold_at: "2026-11-17T00:00:00Z".into(),
            })
            .collect();
        HashMap::from([(code.to_string(), entries)])
    }

    fn tiles() -> HashMap<String, (i32, i32)> {
        HashMap::from([("merchant".to_string(), (2, 3)), ("coin_npc".to_string(), (4, 4))])
    }

    fn market(orders: &[GeOrder], npcs: &[NpcItem], h: &HashMap<String, Vec<GeHistoryEntry>>) -> Market {
        Market::build(orders, npcs, h, ME, Some(GE), &tiles())
    }

    // --- buy_offer -------------------------------------------------------------------------

    #[test]
    fn buy_offer_ignores_own_account_orders() {
        let orders = [
            sell("mine", Some(ME), "copper_bar", 10, 5),
            sell("a", Some("other"), "copper_bar", 10, 80),
            sell("b", Some("other2"), "copper_bar", 10, 90),
        ];
        let m = market(&orders, &[], &HashMap::new());
        let o = m.buy_offer("copper_bar", 1).unwrap();
        assert_eq!(o.source, OfferSource::Ge { order_id: "a".into(), available: 10 });
        assert_eq!(o.unit_price, 80);
        assert_eq!(o.tile, GE);
    }

    #[test]
    fn buy_offer_none_when_only_own_orders() {
        let orders = [sell("mine", Some(ME), "copper_bar", 10, 5)];
        let m = market(&orders, &[], &hist("copper_bar", &[5, 5, 5]));
        assert_eq!(m.buy_offer("copper_bar", 1), None);
    }

    #[test]
    fn buy_offer_picks_cheapest_other_account_order() {
        let orders = [
            sell("a", Some("x"), "feather", 5, 3),
            sell("b", None, "feather", 5, 1),
            sell("c", Some("z"), "feather", 5, 2),
        ];
        let m = market(&orders, &[], &hist("feather", &[2, 2, 2]));
        let o = m.buy_offer("feather", 5).unwrap();
        assert_eq!(o.source, OfferSource::Ge { order_id: "b".into(), available: 5 });
        assert_eq!(o.unit_price, 1);
    }

    #[test]
    fn buy_offer_requires_single_order_with_enough_quantity() {
        let orders = [sell("a", Some("x"), "feather", 2, 1), sell("b", Some("y"), "feather", 10, 2)];
        let m = market(&orders, &[], &hist("feather", &[2, 2, 2]));
        let o = m.buy_offer("feather", 5).unwrap();
        assert_eq!(o.source, OfferSource::Ge { order_id: "b".into(), available: 10 });
        assert_eq!(m.buy_offer("feather", 11), None);
    }

    #[test]
    fn buy_offer_ignores_buy_type_orders() {
        let mut o = sell("a", Some("x"), "feather", 5, 1);
        o.type_ = "buy".into();
        let m = market(&[o], &[], &hist("feather", &[1, 1, 1]));
        assert_eq!(m.buy_offer("feather", 1), None);
    }

    #[test]
    fn buy_offer_none_when_no_sell_orders() {
        let m = market(&[], &[], &hist("copper_bar", &[80, 80, 80]));
        assert_eq!(m.buy_offer("copper_bar", 1), None);
    }

    #[test]
    fn buy_offer_respects_price_cap_vs_median() {
        // mediana 80 → teto 120. Ordem a 121 é rejeitada; a 120 passa.
        let h = hist("copper_bar", &[70, 80, 90]);
        let m = market(&[sell("a", Some("x"), "copper_bar", 5, 121)], &[], &h);
        assert_eq!(m.buy_offer("copper_bar", 1), None);
        let m = market(&[sell("a", Some("x"), "copper_bar", 5, 120)], &[], &h);
        assert_eq!(m.buy_offer("copper_bar", 1).unwrap().unit_price, 120);
    }

    #[test]
    fn buy_offer_median_cap_skips_to_nothing_even_if_npc_is_over_cap() {
        // O teto da mediana vale também para o NPC: pagar > 1.5× mediana é proibido.
        let h = hist("copper_bar", &[10, 10, 10]);
        let npcs = [npc("copper_bar", "merchant", "gold", Some(50), None)];
        let m = market(&[], &npcs, &h);
        assert_eq!(m.buy_offer("copper_bar", 1), None);
    }

    #[test]
    fn short_history_does_not_set_median_cap() {
        // < 3 entradas: sem mediana; com 2 ordens a regra de outlier decide (100 ≤ 3×90).
        let h = hist("copper_bar", &[10, 10]);
        let orders = [sell("a", Some("x"), "copper_bar", 5, 90), sell("b", Some("y"), "copper_bar", 5, 100)];
        let m = market(&orders, &[], &h);
        assert_eq!(m.buy_offer("copper_bar", 1).unwrap().unit_price, 90);
    }

    #[test]
    fn no_history_single_order_without_npc_is_rejected() {
        let m = market(&[sell("a", Some("x"), "copper_bar", 5, 80)], &[], &HashMap::new());
        assert_eq!(m.buy_offer("copper_bar", 1), None);
    }

    #[test]
    fn no_history_outlier_order_vs_other_listing_is_rejected() {
        // A única ordem com quantidade suficiente custa > 3× a listagem mais barata → outlier.
        let orders = [sell("a", Some("x"), "copper_bar", 1, 10), sell("b", Some("y"), "copper_bar", 50, 31)];
        let m = market(&orders, &[], &HashMap::new());
        assert_eq!(m.buy_offer("copper_bar", 5), None);
        let orders = [sell("a", Some("x"), "copper_bar", 1, 10), sell("b", Some("y"), "copper_bar", 50, 30)];
        let m = market(&orders, &[], &HashMap::new());
        assert_eq!(m.buy_offer("copper_bar", 5).unwrap().unit_price, 30);
    }

    #[test]
    fn no_history_ge_capped_at_three_times_npc() {
        // NPC cobra 10; GE a 31 (> 3×10) é rejeitado → sobra o NPC.
        let npcs = [npc("copper_bar", "merchant", "gold", Some(10), None)];
        let m = market(&[sell("a", Some("x"), "copper_bar", 5, 31)], &npcs, &HashMap::new());
        let o = m.buy_offer("copper_bar", 1).unwrap();
        assert_eq!(o.source, OfferSource::Npc { npc: "merchant".into(), tile: (2, 3) });
        assert_eq!(o.unit_price, 10);
    }

    #[test]
    fn npc_offer_used_when_cheaper() {
        let npcs = [npc("copper_bar", "merchant", "gold", Some(50), None)];
        let orders = [sell("a", Some("x"), "copper_bar", 5, 60)];
        let m = market(&orders, &npcs, &hist("copper_bar", &[60, 60, 60]));
        let o = m.buy_offer("copper_bar", 3).unwrap();
        assert_eq!(o.source, OfferSource::Npc { npc: "merchant".into(), tile: (2, 3) });
        assert_eq!(o.unit_price, 50);
        assert_eq!(o.tile, (2, 3));
    }

    #[test]
    fn npc_wins_ties_with_ge() {
        let npcs = [npc("copper_bar", "merchant", "gold", Some(60), None)];
        let orders = [sell("a", Some("x"), "copper_bar", 5, 60)];
        let m = market(&orders, &npcs, &hist("copper_bar", &[60, 60, 60]));
        assert!(matches!(m.buy_offer("copper_bar", 1).unwrap().source, OfferSource::Npc { .. }));
    }

    #[test]
    fn ge_offer_used_when_cheaper_than_npc() {
        let npcs = [npc("copper_bar", "merchant", "gold", Some(50), None)];
        let orders = [sell("a", Some("x"), "copper_bar", 5, 40)];
        let m = market(&orders, &npcs, &hist("copper_bar", &[40, 40, 40]));
        assert_eq!(m.buy_offer("copper_bar", 1).unwrap().unit_price, 40);
    }

    #[test]
    fn npc_null_price_means_no_offer() {
        let npcs = [
            npc("copper_bar", "merchant", "gold", None, Some(5)),
            npc("iron_bar", "merchant", "gold", Some(0), None),
        ];
        let m = market(&[], &npcs, &HashMap::new());
        assert_eq!(m.buy_offer("copper_bar", 1), None);
        assert_eq!(m.buy_offer("iron_bar", 1), None);
    }

    #[test]
    fn npc_without_known_tile_means_no_offer() {
        let npcs = [npc("copper_bar", "ghost", "gold", Some(5), Some(5))];
        let m = market(&[], &npcs, &HashMap::new());
        assert_eq!(m.buy_offer("copper_bar", 1), None);
        assert_eq!(m.sell_quote("copper_bar", 1), None);
    }

    #[test]
    fn tasks_coin_currency_npc_items_are_not_gold_offers() {
        let npcs = [npc("lucky_charm", "coin_npc", "tasks_coin", Some(3), Some(1))];
        let m = market(&[], &npcs, &HashMap::new());
        assert_eq!(m.buy_offer("lucky_charm", 1), None);
        assert_eq!(m.sell_quote("lucky_charm", 1), None);
    }

    #[test]
    fn ge_offer_needs_known_ge_tile() {
        let orders = [sell("a", Some("x"), "feather", 5, 1)];
        let m = Market::build(&orders, &[], &hist("feather", &[1, 1, 1]), ME, None, &tiles());
        assert_eq!(m.buy_offer("feather", 1), None);
    }

    #[test]
    fn zero_or_negative_qty_and_zero_price_orders_give_no_offer() {
        let orders = [sell("a", Some("x"), "feather", 5, 0), sell("b", Some("y"), "feather", 0, 1)];
        let m = market(&orders, &[], &hist("feather", &[1, 1, 1]));
        assert_eq!(m.buy_offer("feather", 1), None);
        let m = market(&[sell("c", Some("x"), "feather", 5, 1)], &[], &hist("feather", &[1, 1, 1]));
        assert_eq!(m.buy_offer("feather", 0), None);
        assert_eq!(m.buy_offer("feather", -1), None);
        assert_eq!(m.sell_quote("feather", 0), None);
    }

    #[test]
    fn empty_market_returns_none_without_panic() {
        let m = Market::build(&[], &[], &HashMap::new(), ME, None, &HashMap::new());
        assert_eq!(m.buy_offer("anything", 1), None);
        assert_eq!(m.sell_quote("anything", 1), None);
        let m = Market::default();
        assert_eq!(m.buy_offer("anything", 1), None);
        assert_eq!(m.sell_quote("anything", 1), None);
    }

    #[test]
    fn history_with_zero_prices_is_ignored_for_median() {
        // Entradas com preço 0 não contam → só 2 válidas → sem mediana → regra de outlier.
        let h = hist("copper_bar", &[0, 0, 0, 80, 80]);
        let m = market(&[sell("a", Some("x"), "copper_bar", 5, 80)], &[], &h);
        assert_eq!(m.buy_offer("copper_bar", 1), None);
    }

    // --- sell_quote ------------------------------------------------------------------------

    #[test]
    fn sell_quote_prefers_npc_when_it_pays_more() {
        let npcs = [npc("raw_chicken", "merchant", "gold", None, Some(10))];
        let orders = [sell("a", Some("x"), "raw_chicken", 5, 8)];
        let m = market(&orders, &npcs, &HashMap::new());
        let q = m.sell_quote("raw_chicken", 3).unwrap();
        assert_eq!(q.route, SellRoute::Npc { npc: "merchant".into(), tile: (2, 3), price: 10 });
    }

    #[test]
    fn sell_quote_undercuts_competitor_by_one_but_not_below_npc_floor() {
        let npcs = [npc("raw_chicken", "merchant", "gold", None, Some(5))];
        // Histórico [20,20,20] para a cotação de GE ser confiável (sem histórico exige ≥ 3 listagens).
        let h = hist("raw_chicken", &[20, 20, 20]);
        // Concorrente a 20 → GE 19 (> piso 5).
        let m = market(&[sell("a", Some("x"), "raw_chicken", 5, 20)], &npcs, &h);
        assert_eq!(m.sell_quote("raw_chicken", 1).unwrap().route, SellRoute::Ge { price: 19 });
        // Concorrente a 5 → 4 seria abaixo do piso → vende ao NPC por 5.
        let m = market(&[sell("a", Some("x"), "raw_chicken", 5, 5)], &npcs, &h);
        assert_eq!(
            m.sell_quote("raw_chicken", 1).unwrap().route,
            SellRoute::Npc { npc: "merchant".into(), tile: (2, 3), price: 5 }
        );
    }

    #[test]
    fn sell_quote_ignores_own_orders_as_competitors() {
        let orders = [sell("mine", Some(ME), "raw_chicken", 5, 3), sell("a", Some("x"), "raw_chicken", 5, 20)];
        let m = market(&orders, &[], &hist("raw_chicken", &[20, 20, 20]));
        assert_eq!(m.sell_quote("raw_chicken", 1).unwrap().route, SellRoute::Ge { price: 19 });
    }

    #[test]
    fn sell_quote_ge_never_above_median_cap() {
        // Concorrente a 100, mediana 10 → teto 15.
        let m = market(&[sell("a", Some("x"), "raw_chicken", 5, 100)], &[], &hist("raw_chicken", &[10, 10, 10]));
        assert_eq!(m.sell_quote("raw_chicken", 1).unwrap().route, SellRoute::Ge { price: 15 });
    }

    // Raros quase nunca têm 3 vendas em 7 dias: com 1 ou 2 o teto já vale (safira: 1 venda a 900,
    // concorrentes a ~2500 → 1350, não 2496). O teto de COMPRA e o piso seguem exigindo 3.
    #[test]
    fn sell_quote_caps_ge_price_with_fewer_than_three_sales() {
        let orders = [
            sell("a", Some("x"), "sapphire", 1, 2497),
            sell("b", Some("y"), "sapphire", 1, 2498),
            sell("c", Some("y"), "sapphire", 1, 2499),
        ];
        let m = market(&orders, &[], &hist("sapphire", &[900]));
        assert_eq!(m.sell_quote("sapphire", 1).unwrap().route, SellRoute::Ge { price: 1350 });
        assert_eq!(m.median("sapphire"), None, "1 venda não vira mediana confiável");
        let m = market(&orders, &[], &hist("sapphire", &[1500, 900]));
        assert_eq!(m.sell_quote("sapphire", 1).unwrap().route, SellRoute::Ge { price: 1800 });
    }

    #[test]
    fn sell_quote_ge_price_at_least_one() {
        let m = market(&[sell("a", Some("x"), "feather", 5, 1)], &[], &hist("feather", &[1, 1, 1]));
        assert_eq!(m.sell_quote("feather", 1).unwrap().route, SellRoute::Ge { price: 1 });
    }

    #[test]
    fn sell_quote_npc_only_when_no_ge_orders() {
        let npcs = [npc("raw_chicken", "merchant", "gold", None, Some(2))];
        let m = market(&[], &npcs, &hist("raw_chicken", &[50, 50, 50]));
        assert_eq!(
            m.sell_quote("raw_chicken", 1).unwrap().route,
            SellRoute::Npc { npc: "merchant".into(), tile: (2, 3), price: 2 }
        );
        // Sem ordens e sem NPC → não inventa preço de GE a partir do histórico.
        let m = market(&[], &[], &hist("raw_chicken", &[50, 50, 50]));
        assert_eq!(m.sell_quote("raw_chicken", 1), None);
    }

    // --- custo e guarda de gasto ------------------------------------------------------------

    #[test]
    fn buy_effort_includes_gold_cost() {
        assert_eq!(buy_effort(0, 5), 1.0);
        let e = buy_effort(10, 3);
        assert!((e - (1.0 + 30.0 / GOLD_PER_ACTION)).abs() < 1e-9);
        assert!(buy_effort(81, 1) > buy_effort(8, 1));
    }

    #[test]
    fn may_spend_respects_reserve_and_daily_cap() {
        // Fronteiras expressas pelas constantes (o teto muda entre rodadas; a semântica não).
        let (r, cap) = (GOLD_RESERVE, DAILY_SPEND_CAP);
        assert!(may_spend(r + cap, 1, cap, 0)); // sobra a reserva exata, gasto = teto exato
        assert!(!may_spend(r + cap - 1, 1, cap, 0)); // furaria a reserva
        assert!(!may_spend(r + cap * 10, 1, cap, 1)); // furaria o teto diário
        assert!(may_spend(r + cap * 10, 10, 1, cap - 10));
        assert!(!may_spend(r + cap * 10, 10, 1, cap - 9));
    }

    #[test]
    fn may_spend_rejects_degenerate_inputs() {
        assert!(!may_spend(5000, 0, 1, 0));
        assert!(!may_spend(5000, 1, 0, 0));
        assert!(!may_spend(5000, -1, 1, 0));
        assert!(!may_spend(5000, 1, -1, 0));
        assert!(!may_spend(i32::MAX, i32::MAX, 2, 0)); // overflow
        assert!(!may_spend(i32::MIN, 1, 1, 0)); // underflow do saldo
        assert!(!may_spend(5000, 1, 1, i32::MAX)); // overflow do acumulado
    }

    #[test]
    fn may_spend_rejects_negative_spent_today() {
        // Acumulado negativo = estado corrompido; não pode "liberar" teto extra.
        assert!(!may_spend(5000, 10, 1, -1));
        assert!(!may_spend(5000, 10, 1, -1000));
    }

    // --- review fix: piso de venda, conta própria, desempates ------------------------------

    #[test]
    fn sell_quote_rejects_price_far_below_median() {
        // mediana 80 → piso 40. Concorrente 41 → 40 (no piso) ok; concorrente 40 → 39 < piso → None.
        let h = hist("raw_chicken", &[80, 80, 80]);
        let m = market(&[sell("a", Some("x"), "raw_chicken", 5, 41)], &[], &h);
        assert_eq!(m.sell_quote("raw_chicken", 100).unwrap().route, SellRoute::Ge { price: 40 });
        let m = market(&[sell("a", Some("x"), "raw_chicken", 5, 40)], &[], &h);
        assert_eq!(m.sell_quote("raw_chicken", 100), None);
    }

    #[test]
    fn sell_quote_falls_back_to_npc_when_ge_price_below_floor() {
        // GE 19 pagaria mais que o NPC (5), mas está abaixo do piso 40 → NPC.
        let h = hist("raw_chicken", &[80, 80, 80]);
        let npcs = [npc("raw_chicken", "merchant", "gold", None, Some(5))];
        let m = market(&[sell("a", Some("x"), "raw_chicken", 5, 20)], &npcs, &h);
        assert_eq!(
            m.sell_quote("raw_chicken", 1).unwrap().route,
            SellRoute::Npc { npc: "merchant".into(), tile: (2, 3), price: 5 }
        );
    }

    #[test]
    fn sell_quote_none_when_below_floor_and_no_npc() {
        // Listagem isca a 1 ouro, mediana 80, sem NPC → não vende (nada de 100 unidades a 1).
        let h = hist("raw_chicken", &[80, 80, 80]);
        let m = market(&[sell("bait", Some("x"), "raw_chicken", 1, 1)], &[], &h);
        assert_eq!(m.sell_quote("raw_chicken", 100), None);
    }

    #[test]
    fn sell_quote_floor_uses_listing_median_without_history() {
        // Sem histórico: mediana das listagens de outras contas (1, 80, 90) = 80 → piso 40;
        // a isca a 1 levaria a preço 1 → None.
        let orders = [
            sell("bait", Some("x"), "raw_chicken", 1, 1),
            sell("b", Some("y"), "raw_chicken", 5, 80),
            sell("c", Some("z"), "raw_chicken", 5, 90),
        ];
        let m = market(&orders, &[], &HashMap::new());
        assert_eq!(m.sell_quote("raw_chicken", 1), None);
        // Listagens 50, 80, 90 → preço 49 ≥ 40 → GE.
        let orders = [
            sell("a", Some("x"), "raw_chicken", 1, 50),
            sell("b", Some("y"), "raw_chicken", 5, 80),
            sell("c", Some("z"), "raw_chicken", 5, 90),
        ];
        let m = market(&orders, &[], &HashMap::new());
        assert_eq!(m.sell_quote("raw_chicken", 1).unwrap().route, SellRoute::Ge { price: 49 });
    }

    #[test]
    fn own_account_match_ignores_case_and_whitespace() {
        let orders = [sell("mine", Some(" vangorime "), "feather", 5, 1), sell("a", Some("x"), "feather", 5, 2)];
        let h = hist("feather", &[2, 2, 2]);
        let m = Market::build(&orders, &[], &h, " VANGORIME", Some(GE), &tiles());
        let o = m.buy_offer("feather", 1).unwrap();
        assert_eq!(o.source, OfferSource::Ge { order_id: "a".into(), available: 5 });
        // Nossa ordem também não conta como concorrente na venda: 2 − 1 = 1, não 1 − 1.
        assert_eq!(m.sell_quote("feather", 1).unwrap().route, SellRoute::Ge { price: 1 });
        let m = Market::build(&orders[..1], &[], &h, "Vangorime", Some(GE), &tiles());
        assert_eq!(m.buy_offer("feather", 1), None);
    }

    #[test]
    fn buy_offer_ties_are_deterministic() {
        let h = hist("feather", &[5, 5, 5]);
        let ab = [sell("a", Some("x"), "feather", 5, 5), sell("b", Some("y"), "feather", 5, 5)];
        let ba = [sell("b", Some("y"), "feather", 5, 5), sell("a", Some("x"), "feather", 5, 5)];
        for orders in [&ab, &ba] {
            let o = market(orders, &[], &h).buy_offer("feather", 1).unwrap();
            assert_eq!(o.source, OfferSource::Ge { order_id: "a".into(), available: 5 });
        }
        let t = HashMap::from([("alpha".to_string(), (1, 1)), ("zeta".to_string(), (9, 9))]);
        let az = [
            npc("copper_bar", "alpha", "gold", Some(7), Some(3)),
            npc("copper_bar", "zeta", "gold", Some(7), Some(3)),
        ];
        let za = [az[1].clone(), az[0].clone()];
        for npcs in [&az, &za] {
            let m = Market::build(&[], npcs, &HashMap::new(), ME, Some(GE), &t);
            let o = m.buy_offer("copper_bar", 1).unwrap();
            assert_eq!(o.source, OfferSource::Npc { npc: "alpha".into(), tile: (1, 1) });
            assert_eq!(
                m.sell_quote("copper_bar", 1).unwrap().route,
                SellRoute::Npc { npc: "alpha".into(), tile: (1, 1), price: 3 }
            );
        }
    }

    // --- review fix 2: venda sem histórico exige listagens suficientes ----------------------

    #[test]
    fn sell_quote_single_bait_listing_without_history_is_none() {
        let m = market(&[sell("bait", Some("x"), "raw_chicken", 1, 1)], &[], &HashMap::new());
        assert_eq!(m.sell_quote("raw_chicken", 100), None);
        let m = market(&[sell("a", Some("x"), "raw_chicken", 5, 80)], &[], &HashMap::new());
        assert_eq!(m.sell_quote("raw_chicken", 1), None);
    }

    #[test]
    fn sell_quote_two_bait_listings_without_history_is_none() {
        let orders = [sell("b1", Some("x"), "raw_chicken", 1, 1), sell("b2", Some("y"), "raw_chicken", 1, 1)];
        let m = market(&orders, &[], &HashMap::new());
        assert_eq!(m.sell_quote("raw_chicken", 100), None);
    }

    #[test]
    fn sell_quote_three_listings_two_accounts_ok_without_history() {
        let orders = [
            sell("a", Some("x"), "raw_chicken", 5, 50),
            sell("b", Some("x"), "raw_chicken", 5, 60),
            sell("c", Some("y"), "raw_chicken", 5, 70),
        ];
        let m = market(&orders, &[], &HashMap::new());
        assert_eq!(m.sell_quote("raw_chicken", 1).unwrap().route, SellRoute::Ge { price: 49 });
        // 3 ordens de UMA conta só → não confiável.
        let orders = [
            sell("a", Some("x"), "raw_chicken", 5, 50),
            sell("b", Some("x"), "raw_chicken", 5, 60),
            sell("c", Some("x"), "raw_chicken", 5, 70),
        ];
        let m = market(&orders, &[], &HashMap::new());
        assert_eq!(m.sell_quote("raw_chicken", 1), None);
    }

    #[test]
    fn sell_quote_single_listing_with_npc_floor_falls_back_to_npc() {
        // GE 79 pagaria mais que o NPC (5), mas uma listagem só, sem histórico → NPC.
        let npcs = [npc("raw_chicken", "merchant", "gold", None, Some(5))];
        let m = market(&[sell("a", Some("x"), "raw_chicken", 5, 80)], &npcs, &HashMap::new());
        assert_eq!(
            m.sell_quote("raw_chicken", 1).unwrap().route,
            SellRoute::Npc { npc: "merchant".into(), tile: (2, 3), price: 5 }
        );
    }

    // --- exclusões (skip-list da L1, Task 5) ----------------------------------------------

    #[test]
    fn excluded_order_is_never_offered_again() {
        let orders = [
            sell("a", Some("x"), "copper_bar", 10, 80),
            sell("b", Some("y"), "copper_bar", 10, 90),
        ];
        let mut m = market(&orders, &[], &HashMap::new());
        m.exclude_order("a");
        // Sem "a", sobra só "b" — listagem única sem histórico/NPC → rejeitada (regra da Task 2).
        assert_eq!(m.buy_offer("copper_bar", 1), None);
        assert_eq!(m.cheapest_listing("copper_bar"), Some(90));
    }

    #[test]
    fn excluded_npc_buy_falls_back_to_ge_or_none() {
        let npcs = [npc("apple", "merchant", "gold", Some(10), None)];
        let mut m = market(&[], &npcs, &HashMap::new());
        assert!(m.buy_offer("apple", 1).is_some());
        m.exclude_npc_buy("apple");
        assert_eq!(m.buy_offer("apple", 1), None);
    }

    #[test]
    fn excluded_sell_item_has_no_quote_but_buy_still_works() {
        let npcs = [npc("apple", "merchant", "gold", Some(10), Some(4))];
        let mut m = market(&[], &npcs, &HashMap::new());
        m.exclude_sell("apple");
        assert_eq!(m.sell_quote("apple", 1), None);
        assert_eq!(m.npc_sell_quote("apple"), None);
        assert_eq!(m.ge_sell_price("apple"), None);
        assert!(m.buy_offer("apple", 1).is_some());
    }

    #[test]
    fn exclusions_on_unknown_codes_are_noops() {
        let mut m = Market::default();
        m.exclude_order("nope");
        m.exclude_npc_buy("nope");
        m.exclude_sell("nope");
        assert_eq!(m.buy_offer("nope", 1), None);
    }
}
