// Modo `plan` (slice 6, Task 5): relatório SOMENTE-LEITURA do planejador de conquistas. Só GETs:
// catálogo, progresso da conta, personagens, banco e mercado — nenhuma ação, nenhum log.
use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;

use crate::client::{ActionClient, DataClient, GameError, HttpGameClient};
use crate::models::Character;
use crate::planner::cost::{Estimate, Prereq, RateTable};
use crate::planner::rank::Ranked;
use crate::planner::{describe_goal, plan, Plan, PlanInputs};
use crate::world::knowledge::Knowledge;
use crate::world::market::Market;

/// Lê o estado da conta e devolve o relatório pronto para imprimir. Sem calibração (RateTable
/// vazia) e sem metas anteriores: é a foto do que o planejador faria num boot.
// PERF: leituras em sequência (poucas páginas, 1x por execução); join! pouparia ~1 s num comando
// manual — não compensa disputar o limite de taxa do IP com o bot em execução.
pub async fn run(client: &HttpGameClient, k: &Knowledge) -> Result<String, GameError> {
    // Todos os personagens da conta: dispensa ARTIFACTSMMO_CHARACTERS.
    let chars: Vec<Character> = serde_json::from_value(client.get_raw_data("my/characters").await?)?;
    let Some(account) = chars.iter().map(|c| c.account.trim()).find(|a| !a.is_empty()) else {
        return Ok("plan: nenhum personagem (com conta) em GET /my/characters\n".to_string());
    };
    let achievements = client.get_achievements().await?;
    let progress = client.get_account_achievements(account).await?;
    let bank = client.get_bank_items("").await?;
    // Mercado e NPCs só afinam o preço: falha vira aviso, não derruba o relatório.
    let mut warnings = Vec::new();
    let npc_items = client.get_npc_items().await.unwrap_or_else(|e| {
        warnings.push(format!("itens de NPC indisponíveis ({e})"));
        Vec::new()
    });
    let orders = match k.ge_tile() {
        Some(_) => client.get_ge_orders().await.unwrap_or_else(|e| {
            warnings.push(format!("book do GE indisponível ({e})"));
            Vec::new()
        }),
        None => Vec::new(),
    };
    let market = Market::build(&orders, &npc_items, &HashMap::new(), account, k.ge_tile(), k.npc_tiles());
    let (current, rates) = (HashMap::new(), RateTable::default());
    let (pins, paused) = (HashMap::new(), std::collections::HashSet::new());
    let out = plan(&PlanInputs {
        knowledge: k, market: Some(&market), npc_items: &npc_items, chars: &chars, bank: Arc::from(bank),
        achievements: &achievements, progress: &progress, current: &current, skips: &[],
        pins: &pins, paused: &paused, now_tick: 0, rates: &rates,
    });
    let mut report = render(&out, &chars);
    for w in warnings {
        let _ = writeln!(report, "aviso: {w}");
    }
    Ok(report)
}

// "SkillTooLow → próximo passo: X mining 5 (caminho todo: 1.2h)": motivo e pré-requisito do 1º objetivo bloqueado.
fn blocked_text(r: &Ranked) -> String {
    let first = r.objectives.iter().find_map(|o| match &o.estimate {
        Estimate::Blocked { reason, prerequisite, prerequisite_seconds, .. } => Some((*reason, prerequisite, *prerequisite_seconds)),
        Estimate::Work { .. } => None,
    });
    let Some((reason, prerequisite, seconds)) = first else { return String::new() };
    let mut text = format!("{reason:?}");
    if let Some(p) = prerequisite {
        let what = match p {
            Prereq::LevelCharacter { name, level } => format!("{name} até o nível {level}"),
            Prereq::TrainSkill { name, skill, level } => format!("próximo passo: {name} {skill} {level}"),
            Prereq::GetGear { name, monster } => format!("gear de {name} contra {monster}"),
        };
        // No treino o preço é o do caminho inteiro, não o do passo mostrado.
        let whole = if matches!(p, Prereq::TrainSkill { .. }) { "caminho todo: " } else { "" };
        let price = seconds.map_or_else(
            || match p {
                // Gear sem preço = o plano de gear não achou nada que vença.
                Prereq::GetGear { monster, .. } => format!("nenhum equipamento que o bot saiba obter vence {monster}"),
                _ => "sem preço".to_string(),
            },
            |s| format!("{whole}{:.1}h", s / 3600.0),
        );
        let _ = write!(text, " → {what} ({price})");
    }
    text
}

// Tabela do ranking + meta de cada personagem (ordem de nome).
fn render(out: &Plan, chars: &[Character]) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "{:>3} {:<34} {:>3} {:>9} {:>7}  bloqueio / pré-requisito", "#", "conquista", "pts", "est. h", "pt/h");
    for (i, r) in out.ranked.iter().enumerate() {
        // Bloqueada de vez: sem estimativa de horas.
        let hours = if r.hard_blocked() { "-".to_string() } else { format!("{:.1}", r.seconds / 3600.0) };
        let _ = writeln!(s, "{:>3} {:<34} {:>3} {:>9} {:>7.2}  {}", i + 1, r.code, r.points, hours, r.points_per_hour, blocked_text(r));
    }
    let _ = writeln!(s, "\nmetas por personagem:");
    let mut names: Vec<&str> = chars.iter().map(|c| c.name.as_str()).collect();
    names.sort_unstable();
    for n in names {
        let goal = out.goals.get(n).map_or("sem meta de conquista".to_string(), |g| format!("{} ({:.2} pt/h)", describe_goal(g), g.value));
        let _ = writeln!(s, "  {n}: {goal}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::models::{DropRate, MapContent, MapInteractions, MapTile, Monster, Resource};
    use serde_json::{json, Value};
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn world() -> Knowledge {
        let tile = |x, y, t: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: t.into(), code: c.into() }) }, ..Default::default() };
        Knowledge::build(
            vec![Resource { code: "copper_rocks".into(), skill: "mining".into(), level: 1,
                drops: vec![DropRate { code: "copper_ore".into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }],
            vec![tile(3, 0, "monster", "chicken"), tile(2, 0, "resource", "copper_rocks"), tile(5, 5, "bank", "bank")],
            vec![Monster { critical_strike: 0, initiative: 0, effects: vec![], code: "chicken".into(), name: "chicken".into(), level: 1, hp: 30,
                attack_fire: 0, attack_earth: 5, attack_water: 0, attack_air: 0, res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
                min_gold: 0, max_gold: 0, drops: vec![] }],
            vec![],
        )
    }
    async fn mount(server: &MockServer, route: &str, body: Value) {
        Mock::given(path(route)).respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(server).await;
    }
    fn page(data: Value) -> Value { json!({ "data": data, "total": 1, "page": 1, "size": 100, "pages": 1 }) }
    fn ach(code: &str, points: i32, type_: &str, target: &str, total: i32) -> Value {
        json!({ "name": code, "code": code, "description": "", "points": points,
            "objectives": [ { "type": type_, "target": target, "total": total } ] })
    }

    #[tokio::test]
    async fn plan_report_lists_ranked_achievements_with_reasons_using_only_gets() {
        let server = MockServer::start().await;
        let hero = |name: &str| json!({ "name": name, "account": "acc", "level": 3, "hp": 100, "max_hp": 100, "x": 0, "y": 0,
            "attack_earth": 60, "mining_level": 1, "inventory_max_items": 100 });
        mount(&server, "/my/characters", json!({ "data": [hero("Bia"), hero("Ana")] })).await;
        mount(&server, "/achievements", page(json!([
            ach("chickens", 2, "combat_kill", "chicken", 20),
            ach("ores", 1, "gathering", "copper_ore", 50),
            ach("altar", 5, "favor", "altar", 1),
        ]))).await;
        mount(&server, "/accounts/acc/achievements", page(json!([
            { "code": "chickens", "name": "chickens", "points": 2, "completed_at": null,
              "objectives": [ { "type": "combat_kill", "target": "chicken", "progress": 5, "total": 20 } ] }
        ]))).await;
        mount(&server, "/my/bank/items", page(json!([]))).await;
        mount(&server, "/npcs/items", page(json!([]))).await;

        let client = HttpGameClient::new(server.uri(), "tok");
        let out = run(&client, &world()).await.unwrap();

        let line = |code: &str| out.lines().find(|l| l.contains(code)).unwrap_or_else(|| panic!("sem {code} em:\n{out}"));
        assert!(out.lines().next().unwrap().contains("pt/h"), "{out}");
        assert!(line("chickens").contains(" 2 "), "pontos na linha: {out}");
        assert!(line("altar").contains("Unsupported"), "{out}");
        let at = |code: &str| out.find(code).unwrap();
        assert!(at("chickens") < at("ores") && at("ores") < at("altar"), "ordem do ranking, bloqueadas no fim:\n{out}");
        for who in ["Ana:", "Bia:"] { assert!(line(who).contains("chickens"), "{out}"); }
        let reqs = server.received_requests().await.unwrap();
        assert!(reqs.len() >= 5);
        assert!(reqs.iter().all(|r| r.method.as_str() == "GET"), "{reqs:?}");
    }

    #[test]
    fn training_price_is_labelled_as_the_whole_path() {
        use crate::planner::cost::BlockReason;
        use crate::planner::rank::RankedObjective;
        let prerequisite = Some(Prereq::TrainSkill { name: "Ana".into(), skill: "mining".into(), level: 10 });
        let r = Ranked { code: "x".into(), points: 1, value: 1.0, seconds: 7200.0, points_per_hour: 0.5,
            priced_points_per_hour: 0.5, blocked: Some(BlockReason::SkillTooLow),
            objectives: vec![RankedObjective { index: 0, remaining: 1, total: 1, estimate: Estimate::Blocked {
                reason: BlockReason::SkillTooLow, prerequisite, prerequisite_seconds: Some(7200.0), locked_seconds: None } }] };
        assert_eq!(blocked_text(&r), "SkillTooLow → próximo passo: Ana mining 10 (caminho todo: 2.0h)");
    }

    #[test]
    fn report_text_for_priced_and_unreachable_gear() {
        use crate::planner::cost::BlockReason;
        use crate::planner::rank::RankedObjective;
        let line = |seconds| {
            let prerequisite = Some(Prereq::GetGear { name: "Ana".into(), monster: "wolf".into() });
            blocked_text(&Ranked { code: "x".into(), points: 1, value: 1.0, seconds: 1.0, points_per_hour: 0.5,
                priced_points_per_hour: 0.5, blocked: Some(BlockReason::MonsterTooStrong),
                objectives: vec![RankedObjective { index: 0, remaining: 1, total: 1, estimate: Estimate::Blocked {
                    reason: BlockReason::MonsterTooStrong, prerequisite, prerequisite_seconds: seconds, locked_seconds: None } }] })
        };
        assert_eq!(line(Some(5400.0)), "MonsterTooStrong → gear de Ana contra wolf (1.5h)");
        assert_eq!(line(None), "MonsterTooStrong → gear de Ana contra wolf (nenhum equipamento que o bot saiba obter vence wolf)");
    }

    #[tokio::test]
    async fn plan_report_without_characters_says_so() {
        let server = MockServer::start().await;
        mount(&server, "/my/characters", json!({ "data": [] })).await;
        let client = HttpGameClient::new(server.uri(), "tok");
        let out = run(&client, &world()).await.unwrap();
        assert!(out.contains("nenhum personagem"), "{out}");
    }
}
