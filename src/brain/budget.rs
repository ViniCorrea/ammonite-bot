// Orçamento de ações por meta de gear (review final da slice 3, G1).
//
// Problema: um passo de gear que SEMPRE dá certo mas não faz progresso (drop mal modelado,
// confusão recurso/item, craft que não produz o que o resolvedor espera) nunca cai no skip-list
// (só falhas caem lá) e o esforço estimado nunca passa do teto — a meta preempta as task fights
// para sempre. O orçamento limita as ações REALMENTE tomadas a serviço de cada meta: estourou,
// a meta sai pela sessão e as task fights voltam.
use std::collections::HashMap;

/// Fator sobre o esforço estimado no início da meta. Por que 2×: o esforço é o número ESPERADO
/// de ações (média de drops/XP), sem viagens — a variância dos drops e os Move entre recurso,
/// workshop e banco (que contam aqui) podem facilmente somar +50–80% numa meta saudável; 2× dá
/// essa folga e ainda corta uma meta travada em tempo finito (≤ 2 × 150 = 300 ações).
pub const GEAR_BUDGET_FACTOR: f64 = 2.0;
/// Piso do orçamento: metas curtas (esforço 3–20) têm variância relativa maior e as viagens pesam
/// mais que o próprio trabalho; abaixo de 40 ações uma meta saudável seria cortada à toa.
pub const GEAR_BUDGET_MIN_ACTIONS: u32 = 40;
/// Teto de metas rastreadas na sessão (cada uma é ~50 bytes). Acima disso a entrada mais antiga
/// (fora a ativa) é esquecida — só acontece com dezenas de metas abandonadas numa sessão.
pub const GEAR_BUDGET_MAX_ITEMS: usize = 64;

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    start_tick: usize,
    effort_at_start: f64,
    spent: u32,
    budget: u32,
}

/// Resultado de registrar uma ação.
#[derive(Debug, Clone, PartialEq)]
pub enum BudgetVerdict {
    /// Dentro do orçamento (ou ação que não conta).
    Ok,
    /// Estourou: a meta deve ir ao skip-list da sessão. A entrada já foi apagada.
    Exhausted { item: String, spent: u32, budget: u32, start_tick: usize, effort_at_start: f64 },
}

/// Contadores por item de meta, vivos pela sessão inteira: trocar de meta no meio da cadeia NÃO
/// zera o gasto da meta abandonada (se ela voltar, continua de onde parou). Só zera quando o item
/// passa a ser possuído (meta concluída) ou quando o orçamento estoura.
#[derive(Debug, Default)]
pub struct GoalBudget {
    entries: HashMap<String, Entry>,
}

/// Orçamento de uma meta cujo esforço estimado no início é `effort`.
pub fn budget_for(effort: f64) -> u32 {
    let e = if effort.is_finite() && effort > 0.0 { effort } else { 0.0 };
    ((GEAR_BUDGET_FACTOR * e).ceil() as u32).max(GEAR_BUDGET_MIN_ACTIONS)
}

/// Teto do orçamento de uma meta de TREINO DE PAPEL (slice 5): o esforço dela pode ir até
/// ROLE_MAX_EFFORT_ACTIONS (500, utility) — 2× isso deixaria um passo sem progresso girar 1000
/// ações. 300 ainda cobre com folga um alvo saudável (o alvo é +1 nível, reavaliado por tick).
pub const ROLE_BUDGET_MAX_ACTIONS: u32 = 300;

/// Orçamento de uma meta de treino de papel: min(2× esforço, 300), piso 40.
pub fn role_budget_for(effort: f64) -> u32 {
    budget_for(effort).clamp(GEAR_BUDGET_MIN_ACTIONS, ROLE_BUDGET_MAX_ACTIONS)
}

/// Metas de conquista (slice 6): segundos por ação para converter a estimativa do planejador em
/// ações. 15 s ≈ média ponderada da captura (luta 17, coleta 30, craft/banco 3–5, viagens 5/tile):
/// mais baixo que a coleta, então o orçamento de uma moagem de coleta fica folgado (nunca apertado).
pub const ACH_SECONDS_PER_ACTION: f64 = 15.0;
/// Teto do orçamento de uma meta de conquista: moagens de milhares de kills/coletas existem, mas o
/// orçamento é RENOVADO a cada progresso medido (live_loop), então ele só mede ações SEM progresso
/// entre dois refreshes; 2000 corta uma meta que não avança em tempo finito.
pub const ACH_BUDGET_MAX_ACTIONS: u32 = 2000;

/// Orçamento de uma meta de conquista estimada em `seconds`: 2× as ações estimadas, piso 40, teto 2000.
pub fn ach_budget_for(seconds: f64) -> u32 {
    let actions = if seconds.is_finite() && seconds > 0.0 { seconds / ACH_SECONDS_PER_ACTION } else { 0.0 };
    budget_for(actions.min(ACH_BUDGET_MAX_ACTIONS as f64)).clamp(GEAR_BUDGET_MIN_ACTIONS, ACH_BUDGET_MAX_ACTIONS)
}

impl GoalBudget {
    pub fn new() -> GoalBudget { GoalBudget::default() }

    /// Como `observe`, com o orçamento dado (ex.: role_budget_for) em vez de budget_for(effort).
    pub fn observe_with_budget(&mut self, item: &str, effort: f64, tick: usize, budget: u32) {
        if self.entries.contains_key(item) { return; }
        self.observe(item, effort, tick);
        if let Some(e) = self.entries.get_mut(item) { e.budget = budget; }
    }

    /// `item` é a meta ativa deste tick (esforço `effort`). Primeira vez na sessão → registra
    /// (start_tick, effort_at_start); já conhecida → nada (o orçamento é o do início).
    // PERF: 1 lookup no HashMap por tick (e 1 alloc da chave só na 1ª vez de cada meta); a
    // evicção é O(n) com n ≤ GEAR_BUDGET_MAX_ITEMS e só roda quando o mapa enche. Cold path.
    pub fn observe(&mut self, item: &str, effort: f64, tick: usize) {
        if self.entries.contains_key(item) { return; }
        if self.entries.len() >= GEAR_BUDGET_MAX_ITEMS {
            // Despeja a meta observada há mais tempo (a nova ainda não está no mapa).
            if let Some(oldest) = self.entries.iter().min_by_key(|(_, e)| e.start_tick).map(|(k, _)| k.clone()) {
                self.entries.remove(&oldest);
            }
        }
        self.entries.insert(item.to_string(), Entry {
            start_tick: tick, effort_at_start: effort, spent: 0, budget: budget_for(effort),
        });
    }

    /// Registra a ação executada com sucesso neste tick para a meta `item`. `action_taken` =
    /// o passo veio de um candidato de gear (Gear*/Train); outros passos não contam.
    pub fn record(&mut self, item: &str, action_taken: bool) -> BudgetVerdict {
        if !action_taken { return BudgetVerdict::Ok; }
        let Some(e) = self.entries.get_mut(item) else { return BudgetVerdict::Ok };
        e.spent += 1;
        if e.spent <= e.budget { return BudgetVerdict::Ok; }
        let e = self.entries.remove(item).expect("entrada acabou de ser lida");
        BudgetVerdict::Exhausted {
            item: item.to_string(), spent: e.spent, budget: e.budget,
            start_tick: e.start_tick, effort_at_start: e.effort_at_start,
        }
    }

    /// Esquece as metas cujo item já é possuído (concluídas): se voltarem a ser meta, orçamento novo.
    pub fn forget_owned(&mut self, owned: impl Fn(&str) -> bool) {
        self.entries.retain(|item, _| !owned(item));
    }

    /// Ações gastas por `item` nesta sessão (0 se não rastreado).
    pub fn spent(&self, item: &str) -> u32 {
        self.entries.get(item).map_or(0, |e| e.spent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn achievement_budget_is_twice_the_estimated_actions_capped_at_2000() {
        // 2× as ações estimadas (segundos / ACH_SECONDS_PER_ACTION), piso 40, teto 2000.
        assert_eq!(ach_budget_for(ACH_SECONDS_PER_ACTION * 100.0), 200);
        assert_eq!(ach_budget_for(0.0), GEAR_BUDGET_MIN_ACTIONS);
        assert_eq!(ach_budget_for(f64::NAN), GEAR_BUDGET_MIN_ACTIONS);
        assert_eq!(ach_budget_for(1e9), ACH_BUDGET_MAX_ACTIONS);
        assert_eq!(ACH_BUDGET_MAX_ACTIONS, 2000);
    }

    #[test]
    fn role_train_budget_is_capped_at_300() {
        assert_eq!(role_budget_for(10.0), 40);
        assert_eq!(role_budget_for(100.0), 200);
        assert_eq!(role_budget_for(150.0), 300);
        assert_eq!(role_budget_for(400.0), 300);
        assert_eq!(role_budget_for(f64::INFINITY), 40);
        let mut b = GoalBudget::new();
        b.observe_with_budget("role-train:mining", 400.0, 3, role_budget_for(400.0));
        for _ in 0..300 { assert_eq!(b.record("role-train:mining", true), BudgetVerdict::Ok); }
        assert!(matches!(b.record("role-train:mining", true), BudgetVerdict::Exhausted { budget: 300, spent: 301, .. }));
    }

    #[test]
    fn budget_is_twice_effort_with_floor() {
        assert_eq!(budget_for(10.0), 40);
        assert_eq!(budget_for(20.0), 40);
        assert_eq!(budget_for(20.5), 41);
        assert_eq!(budget_for(150.0), 300);
        assert_eq!(budget_for(f64::NAN), 40);
        assert_eq!(budget_for(f64::INFINITY), 40);
    }

    #[test]
    fn budget_exhaustion_flags_goal_after_budget_and_resets_entry() {
        let mut b = GoalBudget::new();
        b.observe("copper_sword", 30.0, 7); // orçamento 60
        for _ in 0..60 {
            assert_eq!(b.record("copper_sword", true), BudgetVerdict::Ok);
        }
        assert_eq!(b.record("copper_sword", true), BudgetVerdict::Exhausted {
            item: "copper_sword".into(), spent: 61, budget: 60, start_tick: 7, effort_at_start: 30.0,
        });
        assert_eq!(b.spent("copper_sword"), 0, "a entrada é apagada ao estourar");
    }

    #[test]
    fn budget_counts_only_gear_steps() {
        let mut b = GoalBudget::new();
        b.observe("copper_sword", 10.0, 0); // orçamento 40
        for _ in 0..500 {
            assert_eq!(b.record("copper_sword", false), BudgetVerdict::Ok);
        }
        assert_eq!(b.spent("copper_sword"), 0);
        for _ in 0..3 { b.record("copper_sword", true); }
        assert_eq!(b.spent("copper_sword"), 3);
        // Meta nunca observada: nada a contar.
        assert_eq!(b.record("ghost", true), BudgetVerdict::Ok);
        assert_eq!(b.spent("ghost"), 0);
    }

    #[test]
    fn budget_resets_when_item_owned() {
        let mut b = GoalBudget::new();
        b.observe("copper_sword", 10.0, 0);
        for _ in 0..39 { b.record("copper_sword", true); }
        b.forget_owned(|c| c == "copper_sword");
        assert_eq!(b.spent("copper_sword"), 0);
        // Volta a ser meta depois (ex.: vendido/reciclado): orçamento novo, com o esforço de agora.
        b.observe("copper_sword", 30.0, 100);
        for _ in 0..60 { assert_eq!(b.record("copper_sword", true), BudgetVerdict::Ok); }
        assert!(matches!(b.record("copper_sword", true), BudgetVerdict::Exhausted { budget: 60, start_tick: 100, .. }));
    }

    #[test]
    fn forget_owned_keeps_unowned_goals() {
        let mut b = GoalBudget::new();
        b.observe("a", 10.0, 0);
        b.observe("b", 10.0, 0);
        b.record("a", true);
        b.record("b", true);
        b.forget_owned(|c| c == "a");
        assert_eq!((b.spent("a"), b.spent("b")), (0, 1));
    }

    #[test]
    fn returning_goal_keeps_spent_budget() {
        let mut b = GoalBudget::new();
        b.observe("copper_sword", 10.0, 0); // orçamento 40
        for _ in 0..30 { b.record("copper_sword", true); }
        // Troca de meta no meio da cadeia.
        b.observe("copper_helmet", 10.0, 30);
        for _ in 0..5 { b.record("copper_helmet", true); }
        // A espada volta, agora com esforço MAIOR (insumos saíram): não ganha orçamento novo.
        b.observe("copper_sword", 100.0, 35);
        assert_eq!(b.spent("copper_sword"), 30);
        for _ in 0..10 { assert_eq!(b.record("copper_sword", true), BudgetVerdict::Ok); }
        assert!(matches!(b.record("copper_sword", true),
            BudgetVerdict::Exhausted { spent: 41, budget: 40, start_tick: 0, .. }));
        assert_eq!(b.spent("copper_helmet"), 5);
    }

    #[test]
    fn map_size_is_capped_without_dropping_active_goal() {
        let mut b = GoalBudget::new();
        for i in 0..GEAR_BUDGET_MAX_ITEMS + 10 {
            let item = format!("item{i}");
            b.observe(&item, 10.0, i);
            b.record(&item, true);
        }
        assert!(b.entries.len() <= GEAR_BUDGET_MAX_ITEMS);
        let last = format!("item{}", GEAR_BUDGET_MAX_ITEMS + 9);
        assert_eq!(b.spent(&last), 1, "a meta recém-observada nunca é a despejada");
        assert_eq!(b.spent("item0"), 0, "a mais antiga sai primeiro");
    }
}
