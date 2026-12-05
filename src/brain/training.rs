// Política de treino de skill (função pura, sem I/O, sem async): dada uma skill e um nível-alvo,
// escolhe a atividade de MAIOR XP por ação esperada que treina essa skill agora.
//
// - Coleta: recursos da skill com nível ≤ nível da skill e tile conhecido; XP/ação = gather_xp.
// - Craft: receitas da skill com nível ≤ nível da skill cujos insumos são obteníveis (resolvedor,
//   sem lacuna de skill e sem cadeia inresolvível); XP/ação = XP do craft / (1 + esforço de
//   coleta/sub-craft por craft) — o XP já "paga" as ações de buscar os insumos.
// - Skill dupla (mining, woodcutting, alchemy — coleta E craft): as duas listas competem pela
//   mesma métrica.
// - Custo até o alvo (actions_to_target): soma o XP por ação de CADA nível do caminho (XpModel),
//   porque o XP por coleta/craft cai conforme a skill sobe.
// `pos` só escolhe o tile mais perto da atividade JÁ escolhida, nunca a atividade (classe de
// bug flip-flop da slice 2: a escolha mudava conforme o personagem andava).
use crate::models::{InventorySlot, ItemStack, Skills};
use crate::world::knowledge::Knowledge;
use crate::world::resolver::{HuntTable, Need, Owned, resolve_hunting};
use crate::world::skills::{actions_to_level_with, craft_xp_for_skill, gather_xp, max_xp_at, SkillXp};

#[derive(Debug, Clone, PartialEq)]
pub enum TrainAction {
    Gather { resource: String, tile: (i32, i32) },
    Craft { item: String, tile: (i32, i32) },
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrainPlan {
    pub skill: String,
    pub action: TrainAction,
    // XP por AÇÃO ESPERADA no nível ATUAL (no craft, já dividido pelas ações de obter os insumos).
    pub xp_per_action: f64,
    // Ações até `target_level` somando o XP por ação de CADA nível do caminho
    // (actions_to_level_with + xp_model); 0 se já no alvo.
    pub actions_to_target: f64,
    // Como o XP por ação da atividade escolhida varia com o nível da skill.
    pub xp_model: XpModel,
}

// Parâmetros da atividade que determinam o XP por ação em QUALQUER nível da skill.
// Simplificação: a MESMA atividade até o alvo (uma melhor pode destravar no caminho → o custo
// real fica ≤ o estimado: conservador).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum XpModel {
    Gather { resource_level: i32 },
    // `actions_per_craft` = 1 + coletas/sub-crafts por craft (esforço do resolvedor), ≥ 1.
    Craft { item_level: i32, ingredients: i32, actions_per_craft: f64 },
}

impl XpModel {
    // XP por ação esperada com a skill no nível `level`.
    // PERF: aritmética escalar O(1); chamada 1x por nível em actions_to_level_with.
    pub fn xp_at(&self, skill: &str, level: i32) -> f64 {
        match *self {
            XpModel::Gather { resource_level } => gather_xp(resource_level, level),
            XpModel::Craft { item_level, ingredients, actions_per_craft } =>
                craft_xp_for_skill(skill, item_level, level, ingredients) / actions_per_craft,
        }
    }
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
    model: XpModel,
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
#[allow(clippy::too_many_arguments)] // entradas puras do treino; um struct de contexto é o próximo passo
pub fn best_training(
    k: &Knowledge, skills: &Skills, xp: &SkillXp, skill: &str, target_level: i32,
    inventory: &[InventorySlot], bank: &[ItemStack], pos: (i32, i32),
) -> Option<TrainPlan> {
    best_training_hunting(k, skills, xp, skill, target_level, inventory, bank, pos, &HuntTable::new())
}

/// `best_training` em que os insumos das receitas de treino também podem ser caçados.
#[allow(clippy::too_many_arguments)]
pub fn best_training_hunting(
    k: &Knowledge, skills: &Skills, xp: &SkillXp, skill: &str, target_level: i32,
    inventory: &[InventorySlot], bank: &[ItemStack], pos: (i32, i32), hunts: &HuntTable,
) -> Option<TrainPlan> {
    let level = skills.level(skill);
    if level <= 0 { return None; } // skill desconhecida (ou nível 0): nada é elegível

    let mut best: Option<Candidate> = None;

    // Coleta: recursos da skill, dentro do nível, com tile conhecido.
    // PERF: varre todos os recursos (k não indexa por skill); ~dezenas, cold path.
    let gathers = k.resources()
        .filter(|r| r.skill == skill && r.level <= level && !k.resource_tiles(&r.code).is_empty())
        .map(|r| Candidate { code: r.code.as_str(), gather: true, xp_per_action: gather_xp(r.level, level),
            model: XpModel::Gather { resource_level: r.level } });

    // Craft: receitas da skill, dentro do nível, com insumos obteníveis a partir do inventário.
    // O PRODUTO possuído é tirado do inventário: senão o resolvedor responderia Done (esforço 0)
    // e uma receita já "feita" pareceria XP de graça.
    // PERF: o filtro aloca um Vec de slots (clone de Strings) por receita elegível; poderia ser
    // um único Vec reaproveitado, mas são ~dezenas de receitas por tick no cold path.
    let crafts = k.items().filter_map(|it| {
        let r = it.craft.as_ref()?;
        if r.skill != skill || r.level > level || r.quantity <= 0 { return None; }
        let inv: Vec<InventorySlot> = inventory.iter().filter(|s| s.code != it.code).cloned().collect();
        // Banco (slice 5): o estoque do banco conta como o do inventário (saque não é ação de
        // coleta) — barras no banco tornam um craft de barras treinável sem minerar. Banco vazio =
        // comportamento da slice 3. O produto possuído no banco sai pelo mesmo motivo do inventário.
        // PERF: mais um Vec filtrado por receita elegível (só quando o banco tem itens).
        let bank_wo: Vec<ItemStack> = bank.iter().filter(|s| s.code != it.code).cloned().collect();
        // Um craft = `quantity` unidades → o resolvedor calcula exatamente 1 craft.
        let res = resolve_hunting(k, skills, &Owned { inventory: &inv, bank: &bank_wo }, &it.code, r.quantity, None, hunts);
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
        let model = XpModel::Craft { item_level: it.level, ingredients, actions_per_craft: res.effort.max(1.0) };
        Some(Candidate { code: it.code.as_str(), gather: false, xp_per_action: model.xp_at(skill, level), model })
    });

    for c in gathers.chain(crafts) {
        // NaN não é finito: `<=` + is_finite cobre o mesmo que o antigo `!(x > MIN)`.
        if c.xp_per_action <= MIN_XP_PER_ACTION || !c.xp_per_action.is_finite() { continue; }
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

    let actions_to_target = actions_for(skills, xp, skill, target_level, &best.model);
    Some(TrainPlan { skill: skill.to_string(), action, xp_per_action: best.xp_per_action, actions_to_target, xp_model: best.model })
}

// Ações até `target_level` para `skill` com a atividade de `model` (o único pedaço do plano que
// depende do nível-alvo), somando o XP de cada nível. Personagem legado (max_xp 0 na API)
// subestimaria o resto do nível: usa a curva do modelo.
fn actions_for(skills: &Skills, xp: &SkillXp, skill: &str, target_level: i32, model: &XpModel) -> f64 {
    let level = skills.level(skill);
    let (xp_now, max_now) = xp.of(skill);
    let max_now = if max_now <= 0 { max_xp_at(level) } else { max_now };
    actions_to_level_with(xp_now, max_now, level, target_level, |l| model.xp_at(skill, l))
}

// O mesmo plano (mesma atividade, mesmo XP/ação) rumo a outro nível-alvo. A atividade de
// best_training só depende da skill (e do estado), nunca do alvo — então quem avalia várias
// lacunas da mesma skill pode cachear o plano e só recalcular `actions_to_target` aqui.
pub fn retarget(plan: &TrainPlan, skills: &Skills, xp: &SkillXp, target_level: i32) -> TrainPlan {
    TrainPlan { actions_to_target: actions_for(skills, xp, &plan.skill, target_level, &plan.xp_model), ..plan.clone() }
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
            content: Some(MapContent { type_: type_.to_string(), code: code.to_string() }) }, ..Default::default() }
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
        let p = best_training(&k, &s, &xp0(), "mining", 6, &[], &[], (0, 0)).expect("mining treinável");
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
        let p = best_training(&k, &s, &xp0(), "weaponcrafting", 6, &[], &[], (0, 0)).expect("treinável");
        assert_eq!(p.action, TrainAction::Craft { item: "mid_sword".to_string(), tile: (2, 0) });
        assert_eq!(p.xp_per_action, craft_xp_for_skill("weaponcrafting", 3, 5, 2) / 3.0);
        // Insumos no inventário zeram o esforço de coleta: fancy_sword passa a valer o XP cheio.
        let i = inv(&[("copper_ore", 20)]);
        let p = best_training(&k, &s, &xp0(), "weaponcrafting", 6, &i, &[], (0, 0)).unwrap();
        assert_eq!(p.action, TrainAction::Craft { item: "fancy_sword".to_string(), tile: (2, 0) });
        assert_eq!(p.xp_per_action, craft_xp_for_skill("weaponcrafting", 5, 5, 20));
        // Possuir o PRODUTO não torna o craft "de graça" (o resolvedor diria Done).
        let i = inv(&[("fancy_sword", 1)]);
        let p = best_training(&k, &s, &xp0(), "weaponcrafting", 6, &i, &[], (0, 0)).unwrap();
        assert_eq!(p.action, TrainAction::Craft { item: "mid_sword".to_string(), tile: (2, 0) });
    }

    #[test]
    fn gear_training_unchanged_when_bank_empty() {
        let k = weapon_world();
        let s = skills(|s| s.weaponcrafting = 5);
        let empty = best_training(&k, &s, &xp0(), "weaponcrafting", 6, &[], &[], (0, 0)).unwrap();
        // Plano congelado da slice 3 (mesmo do teste acima): banco vazio = comportamento antigo.
        assert_eq!(empty.action, TrainAction::Craft { item: "mid_sword".to_string(), tile: (2, 0) });
        assert_eq!(empty.xp_per_action, craft_xp_for_skill("weaponcrafting", 3, 5, 2) / 3.0);
        // Banco sem nada da receita: idêntico.
        let junk = [ItemStack { code: "feather".into(), quantity: 9 }];
        assert_eq!(best_training(&k, &s, &xp0(), "weaponcrafting", 6, &[], &junk, (0, 0)).unwrap(), empty);
        // Insumos no BANCO contam como no inventário (saque não é ação de coleta): fancy_sword
        // passa a valer o XP cheio, como no caso do inventário.
        let bank = [ItemStack { code: "copper_ore".into(), quantity: 20 }];
        let p = best_training(&k, &s, &xp0(), "weaponcrafting", 6, &[], &bank, (0, 0)).unwrap();
        assert_eq!(p.action, TrainAction::Craft { item: "fancy_sword".to_string(), tile: (2, 0) });
        assert!(p.actions_to_target < empty.actions_to_target);
        // Produto no banco também não torna o craft "de graça".
        let bank = [ItemStack { code: "fancy_sword".into(), quantity: 1 }];
        assert_eq!(best_training(&k, &s, &xp0(), "weaponcrafting", 6, &[], &bank, (0, 0)).unwrap(), empty);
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
        let p = best_training(&k, &skills(|_| {}), &xp0(), "woodcutting", 2, &inv(&[("ash_wood", 4)]), &[], (0, 0)).unwrap();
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
        let p = best_training(&k, &skills(|_| {}), &xp0(), "alchemy", 2, &[], &[], (0, 0)).unwrap();
        assert_eq!(p.action, TrainAction::Craft { item: "small_potion".to_string(), tile: (1, 0) });
        // mining: minério (13 XP) vs barra de 3 minérios (refino ×0.1 → 8 XP / 4 ações) → coleta.
        let k = Knowledge::build(
            vec![res("copper_rocks", "mining", 1, "copper_ore")],
            vec![tile(3, 0, "resource", "copper_rocks"), tile(2, 0, "workshop", "mining")],
            vec![],
            vec![raw("copper_ore"), crafted("copper_bar", "mining", 1, &[("copper_ore", 3)])]);
        let p = best_training(&k, &skills(|_| {}), &xp0(), "mining", 2, &[], &[], (0, 0)).unwrap();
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
        assert_eq!(best_training(&k, &s, &xp0(), "woodcutting", 31, &[], &[], (0, 0)), None);
    }

    #[test]
    fn none_when_no_activity_trains_skill() {
        let k = weapon_world();
        let s = skills(|_| {});
        // Nenhuma receita/recurso de jewelrycrafting; skill desconhecida.
        assert_eq!(best_training(&k, &s, &xp0(), "jewelrycrafting", 2, &[], &[], (0, 0)), None);
        assert_eq!(best_training(&k, &s, &xp0(), "bogus", 2, &[], &[], (0, 0)), None);
        // Receita existe mas sem workshop no mapa → inresolvível → None.
        let k = Knowledge::build(
            vec![res("copper_rocks", "mining", 1, "copper_ore")], vec![tile(0, 0, "resource", "copper_rocks")],
            vec![], vec![raw("copper_ore"), crafted("ring", "jewelrycrafting", 1, &[("copper_ore", 1)])]);
        assert_eq!(best_training(&k, &s, &xp0(), "jewelrycrafting", 2, &[], &[], (0, 0)), None);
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
        let a = best_training(&k, &s, &xp0(), "mining", 6, &[], &[], (0, 0)).unwrap();
        let b = best_training(&k, &s, &xp0(), "mining", 6, &[], &[], (19, 19)).unwrap();
        let c = best_training(&k, &s, &xp0(), "mining", 6, &[], &[], (-19, -19)).unwrap();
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
        let p = best_training(&k, &s, &xp, "mining", 3, &[], &[], (0, 0)).unwrap();
        // XP por coleta de CADA nível: 100 que faltam no 1 a 13 XP + 250 do 2 a 9 XP.
        let want = 100.0 / gather_xp(1, 1) + 250.0 / gather_xp(1, 2);
        assert!((p.actions_to_target - want).abs() < 1e-9, "{}", p.actions_to_target);
        // Personagem legado com max_xp 0: usa a curva do modelo, não subestima.
        xp.max_xp[0] = 0;
        let q = best_training(&k, &s, &xp, "mining", 3, &[], &[], (0, 0)).unwrap();
        let want = (max_xp_at(1) - 50) as f64 / gather_xp(1, 1) + max_xp_at(2) as f64 / gather_xp(1, 2);
        assert!((q.actions_to_target - want).abs() < 1e-9);
        // Já no alvo → 0 ações (o plano continua válido; quem chama decide parar).
        let r = best_training(&k, &s, &xp, "mining", 1, &[], &[], (0, 0)).unwrap();
        assert_eq!(r.actions_to_target, 0.0);
    }

    #[test]
    fn craft_training_cost_uses_xp_of_each_level() {
        // Treino por craft: XP do craft no nível l / ações por craft (insumo coletado = 1 + 1).
        let k = Knowledge::build(
            vec![res("sunflower_field", "alchemy", 1, "sunflower")],
            vec![tile(0, 0, "resource", "sunflower_field"), tile(1, 0, "workshop", "alchemy")],
            vec![], vec![raw("sunflower"), crafted("small_potion", "alchemy", 1, &[("sunflower", 1)])]);
        let p = best_training(&k, &skills(|_| {}), &xp0(), "alchemy", 3, &[], &[], (0, 0)).unwrap();
        assert_eq!(p.action, TrainAction::Craft { item: "small_potion".to_string(), tile: (1, 0) });
        let at = |l| craft_xp_for_skill("alchemy", 1, l, 1) / 2.0;
        assert!(at(2) < at(1), "o XP do craft cai com o nível");
        let want = 150.0 / at(1) + 250.0 / at(2);
        assert!((p.actions_to_target - want).abs() < 1e-9, "{} vs {want}", p.actions_to_target);
    }

    #[test]
    fn retarget_matches_fresh_plan_for_other_level() {
        // O cache por skill de best_gear_goal depende disto: mesma atividade, só o alvo muda.
        let k = weapon_world();
        let s = skills(|s| s.weaponcrafting = 5);
        let at8 = best_training(&k, &s, &xp0(), "weaponcrafting", 8, &[], &[], (0, 0)).unwrap();
        let at12 = best_training(&k, &s, &xp0(), "weaponcrafting", 12, &[], &[], (0, 0)).unwrap();
        assert_eq!(retarget(&at8, &s, &xp0(), 12), at12);
    }

    // Receitas de treino também podem usar o que só cai de monstro.
    #[test]
    fn training_can_use_hunted_materials() {
        use crate::world::resolver::{Hunt, HuntTable};
        let mut feather_hat = raw("feather_hat");
        feather_hat.craft = Some(CraftInfo { skill: "gearcrafting".into(), level: 1, quantity: 1,
            items: vec![RecipeItem { code: "feather".into(), quantity: 2 }] });
        let k = Knowledge::build(vec![], vec![tile(0, 0, "workshop", "gearcrafting")], vec![], vec![raw("feather"), feather_hat]);
        let s = skills(|_| {});
        let xp = SkillXp::default();
        assert_eq!(best_training(&k, &s, &xp, "gearcrafting", 3, &[], &[], (0, 0)), None, "sem caça não há pena");
        let hunts: HuntTable = [("feather".to_string(), Hunt { monster: "chicken".into(), actions_per_unit: 16.0 })].into_iter().collect();
        let plan = best_training_hunting(&k, &s, &xp, "gearcrafting", 3, &[], &[], (0, 0), &hunts).expect("treina caçando penas");
        assert_eq!(plan.action, TrainAction::Craft { item: "feather_hat".into(), tile: (0, 0) });
        assert!(matches!(plan.xp_model, XpModel::Craft { actions_per_craft, .. } if actions_per_craft == 33.0), "{:?}", plan.xp_model);
    }
}
