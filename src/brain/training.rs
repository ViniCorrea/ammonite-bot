// Política de treino de skill (função pura, sem I/O, sem async): dada uma skill e um nível-alvo,
// escolhe a atividade de MAIOR XP por ação esperada que treina essa skill agora.
//
// - Coleta: recursos da skill com nível ≤ nível da skill e tile conhecido; XP/ação = gather_xp.
// - Craft: receitas da skill com nível ≤ nível da skill cujos insumos são obteníveis (resolvedor,
//   sem lacuna de skill e sem cadeia inresolvível); XP/ação = XP do craft / (1 + esforço de
//   coleta/sub-craft por craft) — o XP já "paga" as ações de buscar os insumos.
// - Skill dupla (mining, woodcutting, alchemy — coleta E craft): as duas listas competem pela
//   mesma métrica.
// `pos` só escolhe o tile mais perto da atividade JÁ escolhida, nunca a atividade (classe de
// bug flip-flop da slice 2: a escolha mudava conforme o personagem andava).
use crate::models::{InventorySlot, Skills};
use crate::world::knowledge::Knowledge;
use crate::world::resolver::{resolve, Need, Owned};
use crate::world::skills::{actions_to_level, craft_xp_for_skill, gather_xp, max_xp_at, SkillXp};

#[derive(Debug, Clone, PartialEq)]
pub enum TrainAction {
    Gather { resource: String, tile: (i32, i32) },
    Craft { item: String, tile: (i32, i32) },
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrainPlan {
    pub skill: String,
    pub action: TrainAction,
    // XP por AÇÃO ESPERADA (no craft, já dividido pelas ações de obter os insumos).
    pub xp_per_action: f64,
    // Ações até `target_level` com o XP atual (actions_to_level); 0 se já no alvo.
    pub actions_to_target: f64,
}

// XP mínimo por ação para uma atividade contar como treino. Abaixo disso (a penalidade de
// nível zera o XP, ou o arredondamento dá 0) a atividade é descartada — treinar com 0 XP é o
// livelock "treinar para sempre" dos anti-goals.
const MIN_XP_PER_ACTION: f64 = 0.0; // estritamente maior que isto

// Candidata interna: o código (recurso ou item) e se é coleta. Sem tile — o tile só é
// escolhido DEPOIS, para a vencedora (pos nunca participa da escolha).
struct Candidate<'a> {
    code: &'a str,
    gather: bool,
    xp_per_action: f64,
}

fn dist(a: (i32, i32), b: (i32, i32)) -> i64 {
    (a.0 - b.0).unsigned_abs() as i64 + (a.1 - b.1).unsigned_abs() as i64
}

// Tile mais perto de `pos`; empate → menor (x,y) (determinístico, independe da ordem do mapa).
fn nearest(tiles: &[(i32, i32)], pos: (i32, i32)) -> Option<(i32, i32)> {
    tiles.iter().copied().min_by_key(|t| (dist(*t, pos), *t))
}

// Melhor atividade para treinar `skill` rumo a `target_level`. None se nada dá XP > 0 agora.
//
// PERF: O(recursos) para a coleta + O(itens do catálogo) para achar as receitas da skill, e
// UMA chamada ao resolvedor por receita elegível (cada uma O(nós × recursos)). Total ~
// O(receitas × nós × recursos) — dezenas de microssegundos num catálogo real; roda no cold
// path do tick (bot I/O-bound pelo cooldown). Se virar gargalo: cachear por tick (o
// inventário muda a cada ação, então o cache é por estado, não global).
pub fn best_training(
    k: &Knowledge, skills: &Skills, xp: &SkillXp, skill: &str, target_level: i32,
    inventory: &[InventorySlot], pos: (i32, i32),
) -> Option<TrainPlan> {
    let level = skills.level(skill);
    if level <= 0 { return None; } // skill desconhecida (ou nível 0): nada é elegível

    let mut best: Option<Candidate> = None;

    // Coleta: recursos da skill, dentro do nível, com tile conhecido.
    // PERF: varre todos os recursos (k não indexa por skill); ~dezenas, cold path.
    let gathers = k.resources()
        .filter(|r| r.skill == skill && r.level <= level && !k.resource_tiles(&r.code).is_empty())
        .map(|r| Candidate { code: r.code.as_str(), gather: true, xp_per_action: gather_xp(r.level, level) });

    // Craft: receitas da skill, dentro do nível, com insumos obteníveis a partir do inventário.
    // O PRODUTO possuído é tirado do inventário: senão o resolvedor responderia Done (esforço 0)
    // e uma receita já "feita" pareceria XP de graça.
    // PERF: o filtro aloca um Vec de slots (clone de Strings) por receita elegível; poderia ser
    // um único Vec reaproveitado, mas são ~dezenas de receitas por tick no cold path.
    let crafts = k.items().filter_map(|it| {
        let r = it.craft.as_ref()?;
        if r.skill != skill || r.level > level || r.quantity <= 0 { return None; }
        let inv: Vec<InventorySlot> = inventory.iter().filter(|s| s.code != it.code).cloned().collect();
        // Um craft = `quantity` unidades → o resolvedor calcula exatamente 1 craft.
        let res = resolve(k, skills, &Owned { inventory: &inv, bank: &[] }, &it.code, r.quantity);
        // Lacuna de skill em qualquer nó (inclusive coleta de insumo) ou cadeia inresolvível → fora.
        if matches!(res.next, Need::Blocked { .. } | Need::Unresolvable | Need::Done)
            || !res.needs_skills.is_empty() || !res.effort.is_finite() {
            return None;
        }
        // effort = 1 (o próprio craft) + esforço de coleta/sub-craft por craft → XP / effort é
        // exatamente craft_xp / (1 + effort_per_craft). max(1.0) protege contra divisão por < 1.
        // XP por CRAFT (doc): a quantidade produzida não multiplica; o multiplicador depende do
        // total de unidades de insumo consumidas por craft.
        let ingredients: i32 = r.items.iter().map(|i| i.quantity).sum();
        let xp_craft = craft_xp_for_skill(skill, it.level, level, ingredients);
        Some(Candidate { code: it.code.as_str(), gather: false, xp_per_action: xp_craft / res.effort.max(1.0) })
    });

    for c in gathers.chain(crafts) {
        if !(c.xp_per_action > MIN_XP_PER_ACTION) || !c.xp_per_action.is_finite() { continue; }
        // Maior XP/ação; empate → menor código; empate de código → coleta antes de craft.
        // Independente da ordem de iteração do HashMap (determinístico).
        let better = match &best {
            None => true,
            Some(b) => c.xp_per_action.total_cmp(&b.xp_per_action)
                .then_with(|| b.code.cmp(c.code))
                .then_with(|| c.gather.cmp(&b.gather))
                .is_gt(),
        };
        if better { best = Some(c); }
    }
    let best = best?;

    // Só AGORA `pos` entra: tile mais perto da atividade já escolhida.
    let action = if best.gather {
        TrainAction::Gather { resource: best.code.to_string(), tile: nearest(k.resource_tiles(best.code), pos)? }
    } else {
        TrainAction::Craft { item: best.code.to_string(), tile: nearest(k.workshop_tiles(skill), pos)? }
    };

    let actions_to_target = actions_for(skills, xp, skill, target_level, best.xp_per_action);
    Some(TrainPlan { skill: skill.to_string(), action, xp_per_action: best.xp_per_action, actions_to_target })
}

// Ações até `target_level` para `skill` ganhando `xp_per_action` (o único pedaço do plano que
// depende do nível-alvo). Personagem legado (max_xp 0 na API) subestimaria o resto do nível:
// usa a curva do modelo.
fn actions_for(skills: &Skills, xp: &SkillXp, skill: &str, target_level: i32, xp_per_action: f64) -> f64 {
    let level = skills.level(skill);
    let (xp_now, max_now) = xp.of(skill);
    let max_now = if max_now <= 0 { max_xp_at(level) } else { max_now };
    actions_to_level(xp_now, max_now, level, target_level, xp_per_action)
}

// O mesmo plano (mesma atividade, mesmo XP/ação) rumo a outro nível-alvo. A atividade de
// best_training só depende da skill (e do estado), nunca do alvo — então quem avalia várias
// lacunas da mesma skill pode cachear o plano e só recalcular `actions_to_target` aqui.
pub fn retarget(plan: &TrainPlan, skills: &Skills, xp: &SkillXp, target_level: i32) -> TrainPlan {
    TrainPlan { actions_to_target: actions_for(skills, xp, &plan.skill, target_level, plan.xp_per_action), ..plan.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::models::{CraftInfo, DropRate, Item, MapContent, MapInteractions, MapTile, RecipeItem, Resource};

    fn skills(f: impl FnOnce(&mut Skills)) -> Skills {
        let mut s = Skills { mining: 1, woodcutting: 1, fishing: 1, cooking: 1, alchemy: 1,
            weaponcrafting: 1, gearcrafting: 1, jewelrycrafting: 1 };
        f(&mut s);
        s
    }
    fn res(code: &str, skill: &str, level: i32, drop: &str) -> Resource {
        Resource { code: code.to_string(), skill: skill.to_string(), level,
            drops: vec![DropRate { code: drop.to_string(), rate: 1, min_quantity: 1, max_quantity: 1 }] }
    }
    fn tile(x: i32, y: i32, type_: &str, code: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: Some(MapContent { type_: type_.to_string(), code: code.to_string() }) } }
    }
    fn raw(code: &str) -> Item {
        Item { code: code.to_string(), name: code.to_string(), level: 1, type_: "resource".to_string(),
            subtype: String::new(), craft: None, effects: vec![], conditions: vec![] }
    }
    fn crafted(code: &str, skill: &str, level: i32, ings: &[(&str, i32)]) -> Item {
        let items = ings.iter().map(|(c, q)| RecipeItem { code: c.to_string(), quantity: *q }).collect();
        Item { level, craft: Some(CraftInfo { skill: skill.to_string(), level, items, quantity: 1 }), ..raw(code) }
    }
    fn inv(items: &[(&str, i32)]) -> Vec<InventorySlot> {
        items.iter().enumerate()
            .map(|(i, (c, q))| InventorySlot { slot: i as i32 + 1, code: c.to_string(), quantity: *q }).collect()
    }
    fn xp0() -> SkillXp {
        SkillXp { xp: [0; 8], max_xp: [150; 8] }
    }

    #[test]
    fn gathering_skill_picks_highest_xp_resource_within_level() {
        let k = Knowledge::build(
            vec![res("copper_rocks", "mining", 1, "copper_ore"), res("iron_rocks", "mining", 5, "iron_ore"),
                 res("gold_rocks", "mining", 10, "gold_ore"), res("ghost_rocks", "mining", 4, "ghost_ore"),
                 res("ash_tree", "woodcutting", 5, "ash_wood")],
            // ghost_rocks sem tile; gold_rocks acima do nível; ash_tree é de outra skill.
            vec![tile(0, 0, "resource", "copper_rocks"), tile(3, 3, "resource", "iron_rocks"),
                 tile(4, 4, "resource", "gold_rocks"), tile(5, 5, "resource", "ash_tree")],
            vec![], vec![raw("copper_ore"), raw("iron_ore"), raw("gold_ore"), raw("ghost_ore"), raw("ash_wood")]);
        let s = skills(|s| s.mining = 5);
        let p = best_training(&k, &s, &xp0(), "mining", 6, &[], (0, 0)).expect("mining treinável");
        assert_eq!(p.skill, "mining");
        assert_eq!(p.action, TrainAction::Gather { resource: "iron_rocks".to_string(), tile: (3, 3) });
        assert_eq!(p.xp_per_action, gather_xp(5, 5));
        assert!(p.xp_per_action > gather_xp(1, 5));
    }

    // Mundo de weaponcrafting: ore cru (1 coleta/un) + espadas de níveis/custos diferentes.
    fn weapon_world() -> Knowledge {
        Knowledge::build(
            vec![res("copper_rocks", "mining", 1, "copper_ore")],
            vec![tile(0, 0, "resource", "copper_rocks"), tile(2, 0, "workshop", "weaponcrafting"),
                 tile(9, 9, "workshop", "weaponcrafting")],
            vec![],
            vec![raw("copper_ore"), raw("mystery_ore"),
                 crafted("cheap_dagger", "weaponcrafting", 1, &[("copper_ore", 3)]),   // 36 / 4
                 crafted("mid_sword", "weaponcrafting", 3, &[("copper_ore", 2)]),      // 38 / 3
                 crafted("fancy_sword", "weaponcrafting", 5, &[("copper_ore", 20)]),   // 163 / 21
                 crafted("mystery_blade", "weaponcrafting", 4, &[("mystery_ore", 1)]), // sem fonte
                 crafted("epic_sword", "weaponcrafting", 6, &[("copper_ore", 1)])])    // acima do nível
    }

    #[test]
    fn crafting_skill_picks_best_xp_per_effort_recipe() {
        let k = weapon_world();
        let s = skills(|s| s.weaponcrafting = 5);
        let p = best_training(&k, &s, &xp0(), "weaponcrafting", 6, &[], (0, 0)).expect("treinável");
        assert_eq!(p.action, TrainAction::Craft { item: "mid_sword".to_string(), tile: (2, 0) });
        assert_eq!(p.xp_per_action, craft_xp_for_skill("weaponcrafting", 3, 5, 2) / 3.0);
        // Insumos no inventário zeram o esforço de coleta: fancy_sword passa a valer o XP cheio.
        let i = inv(&[("copper_ore", 20)]);
        let p = best_training(&k, &s, &xp0(), "weaponcrafting", 6, &i, (0, 0)).unwrap();
        assert_eq!(p.action, TrainAction::Craft { item: "fancy_sword".to_string(), tile: (2, 0) });
        assert_eq!(p.xp_per_action, craft_xp_for_skill("weaponcrafting", 5, 5, 20));
        // Possuir o PRODUTO não torna o craft "de graça" (o resolvedor diria Done).
        let i = inv(&[("fancy_sword", 1)]);
        let p = best_training(&k, &s, &xp0(), "weaponcrafting", 6, &i, (0, 0)).unwrap();
        assert_eq!(p.action, TrainAction::Craft { item: "mid_sword".to_string(), tile: (2, 0) });
    }

    #[test]
    fn recipe_output_quantity_does_not_multiply_craft_xp() {
        // Doc oficial: o XP é por CRAFT; a quantidade produzida pela receita não o multiplica.
        // Receita de 1 tábua → 5 unidades com os insumos na mão: XP/ação = XP de 1 craft.
        let mut plank = crafted("big_plank", "woodcutting", 1, &[("ash_wood", 4)]);
        plank.craft.as_mut().unwrap().quantity = 5;
        let k = Knowledge::build(
            vec![], vec![tile(1, 0, "workshop", "woodcutting")], vec![],
            vec![raw("ash_wood"), plank]);
        let p = best_training(&k, &skills(|_| {}), &xp0(), "woodcutting", 2, &inv(&[("ash_wood", 4)]), (0, 0)).unwrap();
        assert_eq!(p.action, TrainAction::Craft { item: "big_plank".to_string(), tile: (1, 0) });
        assert_eq!(p.xp_per_action, craft_xp_for_skill("woodcutting", 1, 1, 4));
    }

    #[test]
    fn dual_skill_compares_gather_and_craft_by_xp_per_action() {
        // alchemy: erva (coleta, 13 XP) vs poção de 1 erva (61 XP / 2 ações) → poção.
        let k = Knowledge::build(
            vec![res("sunflower_field", "alchemy", 1, "sunflower")],
            vec![tile(0, 0, "resource", "sunflower_field"), tile(1, 0, "workshop", "alchemy"),
                 tile(2, 0, "workshop", "mining"), tile(3, 0, "resource", "copper_rocks")],
            vec![],
            vec![raw("sunflower"), crafted("small_potion", "alchemy", 1, &[("sunflower", 1)])]);
        let p = best_training(&k, &skills(|_| {}), &xp0(), "alchemy", 2, &[], (0, 0)).unwrap();
        assert_eq!(p.action, TrainAction::Craft { item: "small_potion".to_string(), tile: (1, 0) });
        // mining: minério (13 XP) vs barra de 3 minérios (refino ×0.1 → 8 XP / 4 ações) → coleta.
        let k = Knowledge::build(
            vec![res("copper_rocks", "mining", 1, "copper_ore")],
            vec![tile(3, 0, "resource", "copper_rocks"), tile(2, 0, "workshop", "mining")],
            vec![],
            vec![raw("copper_ore"), crafted("copper_bar", "mining", 1, &[("copper_ore", 3)])]);
        let p = best_training(&k, &skills(|_| {}), &xp0(), "mining", 2, &[], (0, 0)).unwrap();
        assert_eq!(p.action, TrainAction::Gather { resource: "copper_rocks".to_string(), tile: (3, 0) });
        assert_eq!(p.xp_per_action, gather_xp(1, 1));
    }

    #[test]
    fn never_picks_zero_xp_activity() {
        // Skill 30 sobre recurso/receita de nível 1: a penalidade (> 10 níveis acima) zera o XP.
        let k = Knowledge::build(
            vec![res("ash_tree", "woodcutting", 1, "ash_wood")],
            vec![tile(0, 0, "resource", "ash_tree"), tile(1, 0, "workshop", "woodcutting")],
            vec![],
            vec![raw("ash_wood"), crafted("ash_plank", "woodcutting", 1, &[("ash_wood", 1)])]);
        assert_eq!(gather_xp(1, 30), 0.0);
        assert_eq!(craft_xp_for_skill("woodcutting", 1, 30, 1), 0.0);
        let s = skills(|s| s.woodcutting = 30);
        assert_eq!(best_training(&k, &s, &xp0(), "woodcutting", 31, &[], (0, 0)), None);
    }

    #[test]
    fn none_when_no_activity_trains_skill() {
        let k = weapon_world();
        let s = skills(|_| {});
        // Nenhuma receita/recurso de jewelrycrafting; skill desconhecida.
        assert_eq!(best_training(&k, &s, &xp0(), "jewelrycrafting", 2, &[], (0, 0)), None);
        assert_eq!(best_training(&k, &s, &xp0(), "bogus", 2, &[], (0, 0)), None);
        // Receita existe mas sem workshop no mapa → inresolvível → None.
        let k = Knowledge::build(
            vec![res("copper_rocks", "mining", 1, "copper_ore")], vec![tile(0, 0, "resource", "copper_rocks")],
            vec![], vec![raw("copper_ore"), crafted("ring", "jewelrycrafting", 1, &[("copper_ore", 1)])]);
        assert_eq!(best_training(&k, &s, &xp0(), "jewelrycrafting", 2, &[], (0, 0)), None);
    }

    #[test]
    fn choice_independent_of_position() {
        // iron_rocks (mais XP) tem dois tiles; copper_rocks (menos XP) fica colado em (0,0).
        let k = Knowledge::build(
            vec![res("copper_rocks", "mining", 1, "copper_ore"), res("iron_rocks", "mining", 5, "iron_ore")],
            vec![tile(0, 1, "resource", "copper_rocks"), tile(20, 20, "resource", "iron_rocks"),
                 tile(-20, -20, "resource", "iron_rocks")],
            vec![], vec![raw("copper_ore"), raw("iron_ore")]);
        let s = skills(|s| s.mining = 5);
        let a = best_training(&k, &s, &xp0(), "mining", 6, &[], (0, 0)).unwrap();
        let b = best_training(&k, &s, &xp0(), "mining", 6, &[], (19, 19)).unwrap();
        let c = best_training(&k, &s, &xp0(), "mining", 6, &[], (-19, -19)).unwrap();
        // Mesma atividade; só o tile (o mais perto do recurso escolhido) muda.
        assert_eq!(b.action, TrainAction::Gather { resource: "iron_rocks".to_string(), tile: (20, 20) });
        assert_eq!(c.action, TrainAction::Gather { resource: "iron_rocks".to_string(), tile: (-20, -20) });
        assert!(matches!(a.action, TrainAction::Gather { ref resource, .. } if resource == "iron_rocks"));
        assert_eq!((a.xp_per_action, a.actions_to_target), (b.xp_per_action, b.actions_to_target));
    }

    #[test]
    fn actions_to_target_uses_xp_model() {
        let k = Knowledge::build(
            vec![res("copper_rocks", "mining", 1, "copper_ore")], vec![tile(0, 0, "resource", "copper_rocks")],
            vec![], vec![raw("copper_ore")]);
        let s = skills(|_| {});
        let mut xp = xp0();
        xp.xp[0] = 50; // índice 0 = mining em Skills::KNOWN
        let p = best_training(&k, &s, &xp, "mining", 3, &[], (0, 0)).unwrap();
        assert_eq!(p.actions_to_target, actions_to_level(50, 150, 1, 3, gather_xp(1, 1)));
        // Personagem legado com max_xp 0: usa a curva do modelo, não subestima.
        xp.max_xp[0] = 0;
        let q = best_training(&k, &s, &xp, "mining", 3, &[], (0, 0)).unwrap();
        assert_eq!(q.actions_to_target, actions_to_level(50, max_xp_at(1), 1, 3, gather_xp(1, 1)));
        // Já no alvo → 0 ações (o plano continua válido; quem chama decide parar).
        let r = best_training(&k, &s, &xp, "mining", 1, &[], (0, 0)).unwrap();
        assert_eq!(r.actions_to_target, 0.0);
    }

    #[test]
    fn retarget_matches_fresh_plan_for_other_level() {
        // O cache por skill de best_gear_goal depende disto: mesma atividade, só o alvo muda.
        let k = weapon_world();
        let s = skills(|s| s.weaponcrafting = 5);
        let at8 = best_training(&k, &s, &xp0(), "weaponcrafting", 8, &[], (0, 0)).unwrap();
        let at12 = best_training(&k, &s, &xp0(), "weaponcrafting", 12, &[], (0, 0)).unwrap();
        assert_eq!(retarget(&at8, &s, &xp0(), 12), at12);
    }
}
