use crate::brain::plan_state::PlanState;
use crate::brain::step::Step;
use crate::world::knowledge::Knowledge;
use crate::world::models::CraftInfo;

// Custo abstrato (cooldown-segundos, proxy) de um gather. Usado tanto por
// Gather::cost quanto pela heurística do A* (planner.rs) — precisam do MESMO
// valor para a heurística permanecer admissível.
pub const GATHER_COST: u32 = 25;

// Uma Action é um "operador" do planejador: sabe QUANDO pode rodar (precondition),
// o que MUDA no mundo-modelo (apply), quanto CUSTA (cost), e como VIRA um Step
// executável (lower). Object-safe de propósito — métodos síncronos, não-genéricos
// para viver em Box<dyn Action>.
//
// Dispatch dinâmico (dyn) aqui é a CONTRAPARTIDA CONSCIENTE ao static dispatch
// <C: ActionClient> do client: lá o conjunto é fechado e quente (monomorfiza);
// aqui é aberto e frio (o planejador combina N ações heterogêneas geradas em
// runtime a partir do Knowledge). vtable é o preço certo. Em C# seria uma
// interface IAction; em Python duck-typing; em JS um objeto com métodos.
pub trait Action {
    fn precondition(&self, state: &PlanState) -> bool;
    fn apply(&self, state: PlanState) -> PlanState; // por valor (Copy) -> novo estado
    fn cost(&self, state: &PlanState) -> u32;       // custo de mover depende do estado
    fn lower(&self) -> Step;                         // ponte 1:1 para o Step do L0
    fn name(&self) -> &str;                          // debug/log do plano
}

// Mover para um tile específico. Uma struct por tile de R.
pub struct MoveTo { pub x: i32, pub y: i32 }

// Coletar uma unidade NO tile (x,y). Uma struct por tile; precondition exige
// estar exatamente nesse tile.
pub struct Gather { pub x: i32, pub y: i32 }

impl Action for MoveTo {
    fn precondition(&self, state: &PlanState) -> bool { state.pos != (self.x, self.y) } // só gera move se não estiver lá
    fn apply(&self, state: PlanState) -> PlanState { PlanState { pos: (self.x, self.y), ..state } }
    fn cost(&self, state: &PlanState) -> u32 { state.pos.0.abs_diff(self.x) + state.pos.1.abs_diff(self.y) } // distância Manhattan; independente de gathered
    fn lower(&self) -> Step { Step::Move { x: self.x, y: self.y } }
    fn name(&self) -> &str { "MoveTo" }
}

impl Action for Gather {
    // precondition exige estar no tile certo; apply incrementa gathered, preserva pos
    fn precondition(&self, state: &PlanState) -> bool { state.pos == (self.x, self.y) }
    fn apply(&self, state: PlanState) -> PlanState { PlanState { gathered: state.gathered + 1, ..state } }
    fn cost(&self, _state: &PlanState) -> u32 { GATHER_COST }
    fn lower(&self) -> Step { Step::Gather }
    fn name(&self) -> &str { "Gather" }
}

// Gera, a partir do mundo estático, todas as ações candidatas para coletar `code`:
// um MoveTo e um Gather por tile onde `code` aparece.
//
// PERF: Box<dyn Action> aloca cada ação no heap (vtable). Cold path — gerado 1x
// por planejamento, num bot I/O-bound pelo cooldown; irrelevante. Em C# a lista
// seria List<IAction>; em Python/JS uma list/array de objetos.
pub fn generate_actions(knowledge: &Knowledge, code: &str) -> Vec<Box<dyn Action>> {
    let mut acoes: Vec<Box<dyn Action>> = Vec::new();
    for &(x, y) in knowledge.resource_tiles(code) {
        acoes.push(Box::new(MoveTo { x, y }));
        acoes.push(Box::new(Gather { x, y }));
    }
    acoes
}

// Custo abstrato de uma luta (cooldown-proxy). Usado por Fight::cost E pela heurística
// do A* em plan_fight — precisam do MESMO valor para a heurística ficar admissível.
pub const FIGHT_COST: u32 = 30;

// Lutar NO tile (x,y). Uma struct por tile de monstro; precondition exige estar lá.
pub struct Fight { pub x: i32, pub y: i32 }

impl Action for Fight {
    fn precondition(&self, state: &PlanState) -> bool { state.pos == (self.x, self.y) }
    fn apply(&self, state: PlanState) -> PlanState { PlanState { defeated: state.defeated + 1, ..state } }
    fn cost(&self, _state: &PlanState) -> u32 { FIGHT_COST }
    fn lower(&self) -> Step { Step::Fight }
    fn name(&self) -> &str { "Fight" }
}

// Ações candidatas para lutar `code` N vezes: um MoveTo + um Fight por tile do monstro.
// PERF: Box<dyn Action> aloca no heap (vtable); cold path (1x por planejamento),
// irrelevante — bot I/O-bound pelo cooldown. Espelha generate_actions do Gather.
pub fn generate_fight_actions(knowledge: &Knowledge, code: &str) -> Vec<Box<dyn Action>> {
    let mut acoes: Vec<Box<dyn Action>> = Vec::new();
    for &(x, y) in knowledge.monster_tiles(code) {
        acoes.push(Box::new(MoveTo { x, y }));
        acoes.push(Box::new(Fight { x, y }));
    }
    acoes
}

// Custo abstrato de uma chamada de craft. Usado por CraftIntermediate::cost/Craft::cost
// E pela heurística de plan_craft — precisam do MESMO valor para a heurística ficar admissível.
pub const CRAFT_COST: u32 = 20;

// Craftar UMA unidade do material intermediário (nível 2 da cadeia), NO tile
// (x,y) do workshop da skill do intermediário. `consume` = quantas unidades da
// matéria-prima (já em `gathered`) uma chamada de craft real consome; `produce`
// = quantas unidades do intermediário essa chamada devolve (recipe.quantity).
pub struct CraftIntermediate { pub x: i32, pub y: i32, pub code: String, pub consume: u32, pub produce: u32 }

impl Action for CraftIntermediate {
    fn precondition(&self, state: &PlanState) -> bool {
        state.pos == (self.x, self.y) && state.gathered >= self.consume
    }
    fn apply(&self, state: PlanState) -> PlanState {
        PlanState { gathered: state.gathered - self.consume, intermediate: state.intermediate + self.produce, ..state }
    }
    fn cost(&self, _state: &PlanState) -> u32 { CRAFT_COST }
    // PERF: String clone — Step é devolvido por valor (dono próprio), a Action
    // continua viva no plano. Cold path (1x por Step executado; bot I/O-bound
    // pelo cooldown) — mesma troca já documentada em generate_actions/Item.
    fn lower(&self) -> Step { Step::Craft { code: self.code.clone() } }
    fn name(&self) -> &str { "CraftIntermediate" }
}

// Craftar UMA unidade do alvo final (nível 1 da cadeia), NO tile (x,y) do
// workshop da skill do alvo. `consume` = quantas unidades do intermediário
// (já em `intermediate`) uma chamada de craft real consome; `produce` = quantas
// unidades do alvo essa chamada devolve (recipe.quantity).
pub struct Craft { pub x: i32, pub y: i32, pub code: String, pub consume: u32, pub produce: u32 }

impl Action for Craft {
    fn precondition(&self, state: &PlanState) -> bool {
        state.pos == (self.x, self.y) && state.intermediate >= self.consume
    }
    fn apply(&self, state: PlanState) -> PlanState {
        PlanState { intermediate: state.intermediate - self.consume, crafted: state.crafted + self.produce, ..state }
    }
    fn cost(&self, _state: &PlanState) -> u32 { CRAFT_COST }
    // PERF: String clone — Step é devolvido por valor (dono próprio), a Action
    // continua viva no plano. Cold path (1x por Step executado; bot I/O-bound
    // pelo cooldown) — mesma troca já documentada em generate_actions/Item.
    fn lower(&self) -> Step { Step::Craft { code: self.code.clone() } }
    fn name(&self) -> &str { "Craft" }
}

// Gera todas as ações candidatas para a cadeia de 1 nível: matéria-prima
// (Move+Gather por tile de `raw_code`) -> intermediário (Move+CraftIntermediate
// por tile de workshop da skill de `chain_recipe`) -> alvo (Move+Craft por tile
// de workshop da skill de `target_recipe`). `consume`/`produce` vêm direto da
// receita (`items[0].quantity` / `quantity`) — plan_craft já validou que cada
// receita tem exatamente 1 RecipeItem antes de chamar esta função.
//
// PERF: Box<dyn Action> aloca no heap; cold path (1x por planejamento),
// irrelevante — bot I/O-bound pelo cooldown. Espelha generate_actions/generate_fight_actions.
pub fn generate_craft_actions(
    knowledge: &Knowledge,
    raw_code: &str,
    chain_code: &str,
    chain_recipe: &CraftInfo,
    target_code: &str,
    target_recipe: &CraftInfo,
) -> Vec<Box<dyn Action>> {
    let mut acoes: Vec<Box<dyn Action>> = Vec::new();

    for &(x, y) in knowledge.tiles_for_item_drop(raw_code) {
        acoes.push(Box::new(MoveTo { x, y }));
        acoes.push(Box::new(Gather { x, y }));
    }

    let chain_consume = chain_recipe.items[0].quantity as u32;
    let chain_produce = chain_recipe.quantity as u32;
    for &(x, y) in knowledge.workshop_tiles(&chain_recipe.skill) {
        acoes.push(Box::new(MoveTo { x, y }));
        acoes.push(Box::new(CraftIntermediate {
            x, y, code: chain_code.to_string(), consume: chain_consume, produce: chain_produce,
        }));
    }

    let target_consume = target_recipe.items[0].quantity as u32;
    let target_produce = target_recipe.quantity as u32;
    for &(x, y) in knowledge.workshop_tiles(&target_recipe.skill) {
        acoes.push(Box::new(MoveTo { x, y }));
        acoes.push(Box::new(Craft {
            x, y, code: target_code.to_string(), consume: target_consume, produce: target_produce,
        }));
    }

    acoes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::knowledge::Knowledge;
    use crate::world::models::{Resource, MapTile, MapInteractions, MapContent};
    use crate::brain::step::Step;

    fn st(x: i32, y: i32, g: u32) -> PlanState { PlanState { pos: (x, y), gathered: g, intermediate: 0, crafted: 0, defeated: 0 } }

    #[test]
    fn moveto_apply_troca_pos_preserva_gathered() {
        let a = MoveTo { x: 5, y: 5 };
        assert_eq!(a.apply(st(0, 0, 3)), st(5, 5, 3));
    }

    #[test]
    fn moveto_cost_e_distancia_manhattan() {
        // (0,0) -> (2,3) = |2|+|3| = 5. Independe de gathered.
        let a = MoveTo { x: 2, y: 3 };
        assert_eq!(a.cost(&st(0, 0, 0)), 5);
        assert_eq!(a.cost(&st(0, 0, 9)), 5);
        // negativas contam pelo módulo: (1,1) -> (-2,1) = 3
        let b = MoveTo { x: -2, y: 1 };
        assert_eq!(b.cost(&st(1, 1, 0)), 3);
    }

    #[test]
    fn moveto_precondition_falso_quando_ja_no_destino() {
        // DECISÃO HANDS-ON: a versão recomendada guarda `pos != destino`
        // (evita gerar um move de custo 0 para o próprio tile). Se você preferir
        // `precondition` sempre-true, o g_score do A* ainda poda o self-move de
        // custo 0 (não melhora o custo conhecido) — mas então ajuste ESTE teste.
        let a = MoveTo { x: 2, y: 0 };
        assert!(!a.precondition(&st(2, 0, 0))); // já lá
        assert!(a.precondition(&st(0, 0, 0)));  // longe
    }

    #[test]
    fn gather_apply_incrementa_gathered_preserva_pos() {
        let g = Gather { x: 2, y: 0 };
        assert_eq!(g.apply(st(2, 0, 1)), st(2, 0, 2));
    }

    #[test]
    fn gather_precondition_so_no_tile_certo() {
        let g = Gather { x: 2, y: 0 };
        assert!(g.precondition(&st(2, 0, 0)));   // no tile
        assert!(!g.precondition(&st(3, 0, 0)));  // outro tile
    }

    #[test]
    fn gather_cost_e_constante() {
        let g = Gather { x: 2, y: 0 };
        assert_eq!(g.cost(&st(2, 0, 0)), GATHER_COST);
    }

    #[test]
    fn lower_mapeia_para_o_step_correto() {
        assert_eq!(MoveTo { x: 2, y: 0 }.lower(), Step::Move { x: 2, y: 0 });
        assert_eq!(Gather { x: 2, y: 0 }.lower(), Step::Gather);
    }

    // Helpers de Knowledge (espelham os testes de knowledge.rs)
    fn res(code: &str) -> Resource { Resource { code: code.to_string(), skill: "mining".to_string(), level: 1, drops: vec![] } }
    fn tile(x: i32, y: i32, code: Option<&str>) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: code.map(|c| MapContent { type_: "resource".to_string(), code: c.to_string() }),
        }, ..Default::default() }
    }
    fn res_with_drop(code: &str, drop_code: &str) -> Resource {
        Resource { code: code.to_string(), skill: "mining".to_string(), level: 1,
            drops: vec![crate::world::models::DropRate { code: drop_code.to_string(), rate: 1, min_quantity: 1, max_quantity: 1 }] }
    }

    #[test]
    fn generate_actions_cria_moveto_e_gather_por_tile() {
        let k = Knowledge::build(
            vec![res("copper_rocks")],
            vec![tile(2, 0, Some("copper_rocks")), tile(5, 5, Some("copper_rocks"))],
            vec![],
            vec![],
        );
        let acoes = generate_actions(&k, "copper_rocks");
        // 2 tiles -> 2 MoveTo + 2 Gather = 4 ações
        assert_eq!(acoes.len(), 4);
        // pelo menos uma vira Step::Gather e uma vira Step::Move ao fazer lower()
        let steps: Vec<Step> = acoes.iter().map(|a| a.lower()).collect();
        assert!(steps.contains(&Step::Gather));
        assert!(steps.contains(&Step::Move { x: 2, y: 0 }));
    }

    #[test]
    fn generate_actions_vazio_para_recurso_sem_tiles() {
        let k = Knowledge::build(vec![], vec![], vec![], vec![]);
        assert!(generate_actions(&k, "nope").is_empty());
    }

    // --- Task 6: Fight action ---

    fn mon_a(code: &str, level: i32, hp: i32) -> crate::world::models::Monster {
        crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![], 
            code: code.to_string(), name: code.to_string(), level, hp,
            attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            min_gold: 0, max_gold: 0, drops: vec![],
        }
    }
    fn monster_tile_a(x: i32, y: i32, code: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: Some(MapContent { type_: "monster".to_string(), code: code.to_string() }),
        }, ..Default::default() }
    }

    #[test]
    fn fight_apply_incrementa_defeated_preserva_pos_e_gathered() {
        let f = Fight { x: 3, y: 0 };
        let antes = PlanState { pos: (3, 0), gathered: 2, intermediate: 0, crafted: 0, defeated: 1 };
        let depois = f.apply(antes);
        assert_eq!(depois, PlanState { pos: (3, 0), gathered: 2, intermediate: 0, crafted: 0, defeated: 2 });
    }

    #[test]
    fn fight_precondition_so_no_tile_certo() {
        let f = Fight { x: 3, y: 0 };
        assert!(f.precondition(&PlanState { pos: (3, 0), gathered: 0, intermediate: 0, crafted: 0, defeated: 0 }));
        assert!(!f.precondition(&PlanState { pos: (2, 0), gathered: 0, intermediate: 0, crafted: 0, defeated: 0 }));
    }

    #[test]
    fn fight_cost_e_constante_e_lower_e_step_fight() {
        let f = Fight { x: 3, y: 0 };
        assert_eq!(f.cost(&PlanState { pos: (3, 0), gathered: 0, intermediate: 0, crafted: 0, defeated: 0 }), FIGHT_COST);
        assert_eq!(f.lower(), Step::Fight);
    }

    #[test]
    fn generate_fight_actions_cria_moveto_e_fight_por_tile() {
        let k = Knowledge::build(
            vec![],
            vec![monster_tile_a(3, 0, "chicken"), monster_tile_a(6, 6, "chicken")],
            vec![mon_a("chicken", 1, 30)],
            vec![],
        );
        let acoes = generate_fight_actions(&k, "chicken");
        assert_eq!(acoes.len(), 4); // 2 tiles → 2 MoveTo + 2 Fight
        let steps: Vec<Step> = acoes.iter().map(|a| a.lower()).collect();
        assert!(steps.contains(&Step::Fight));
        assert!(steps.contains(&Step::Move { x: 3, y: 0 }));
    }

    // --- Recipe chaining: CraftIntermediate / Craft ---

    fn cst(x: i32, y: i32, gathered: u32, intermediate: u32, crafted: u32) -> PlanState {
        PlanState { pos: (x, y), gathered, intermediate, crafted, defeated: 0 }
    }

    #[test]
    fn craft_intermediate_apply_consome_gathered_produz_intermediate() {
        let a = CraftIntermediate { x: 1, y: 5, code: "copper_bar".to_string(), consume: 10, produce: 1 };
        let depois = a.apply(cst(1, 5, 10, 0, 0));
        assert_eq!(depois, cst(1, 5, 0, 1, 0));
    }

    #[test]
    fn craft_intermediate_precondition_exige_tile_e_gathered_suficiente() {
        let a = CraftIntermediate { x: 1, y: 5, code: "copper_bar".to_string(), consume: 10, produce: 1 };
        assert!(a.precondition(&cst(1, 5, 10, 0, 0)));   // no tile, gathered suficiente
        assert!(!a.precondition(&cst(1, 5, 9, 0, 0)));   // no tile, gathered insuficiente
        assert!(!a.precondition(&cst(0, 0, 10, 0, 0)));  // gathered suficiente, tile errado
    }

    #[test]
    fn craft_intermediate_cost_e_constante_e_lower_e_step_craft() {
        let a = CraftIntermediate { x: 1, y: 5, code: "copper_bar".to_string(), consume: 10, produce: 1 };
        assert_eq!(a.cost(&cst(1, 5, 10, 0, 0)), CRAFT_COST);
        assert_eq!(a.lower(), Step::Craft { code: "copper_bar".to_string() });
        assert_eq!(a.name(), "CraftIntermediate");
    }

    #[test]
    fn craft_apply_consome_intermediate_produz_crafted() {
        let a = Craft { x: 2, y: 1, code: "copper_dagger".to_string(), consume: 6, produce: 1 };
        let depois = a.apply(cst(2, 1, 0, 6, 0));
        assert_eq!(depois, cst(2, 1, 0, 0, 1));
    }

    #[test]
    fn craft_precondition_exige_tile_e_intermediate_suficiente() {
        let a = Craft { x: 2, y: 1, code: "copper_dagger".to_string(), consume: 6, produce: 1 };
        assert!(a.precondition(&cst(2, 1, 0, 6, 0)));   // no tile, intermediate suficiente
        assert!(!a.precondition(&cst(2, 1, 0, 5, 0)));  // no tile, intermediate insuficiente
        assert!(!a.precondition(&cst(0, 0, 0, 6, 0)));  // intermediate suficiente, tile errado
    }

    #[test]
    fn craft_cost_e_constante_e_lower_e_step_craft() {
        let a = Craft { x: 2, y: 1, code: "copper_dagger".to_string(), consume: 6, produce: 1 };
        assert_eq!(a.cost(&cst(2, 1, 0, 6, 0)), CRAFT_COST);
        assert_eq!(a.lower(), Step::Craft { code: "copper_dagger".to_string() });
        assert_eq!(a.name(), "Craft");
    }

    // --- generate_craft_actions ---

    use crate::world::models::{CraftInfo, RecipeItem};

    fn workshop_tile_a(x: i32, y: i32, skill: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: Some(MapContent { type_: "workshop".to_string(), code: skill.to_string() }),
        }, ..Default::default() }
    }

    fn bar_recipe() -> CraftInfo {
        CraftInfo { skill: "mining".to_string(), level: 1, quantity: 1,
            items: vec![RecipeItem { code: "copper_ore".to_string(), quantity: 10 }] }
    }

    fn dagger_recipe() -> CraftInfo {
        CraftInfo { skill: "weaponcrafting".to_string(), level: 1, quantity: 1,
            items: vec![RecipeItem { code: "copper_bar".to_string(), quantity: 6 }] }
    }

    #[test]
    fn generate_craft_actions_cria_moveto_gather_craftintermediate_craft_por_tile() {
        let k = Knowledge::build(
            vec![res_with_drop("copper_rocks", "copper_ore")],
            vec![
                tile(9, 9, Some("copper_rocks")),
                workshop_tile_a(1, 5, "mining"),
                workshop_tile_a(2, 1, "weaponcrafting"),
            ],
            vec![],
            vec![],
        );
        let bar = bar_recipe();
        let dagger = dagger_recipe();
        let acoes = generate_craft_actions(&k, "copper_ore", "copper_bar", &bar, "copper_dagger", &dagger);
        // 1 tile de ore (Move+Gather) + 1 tile de mining (Move+CraftIntermediate)
        // + 1 tile de weaponcrafting (Move+Craft) = 6 ações
        assert_eq!(acoes.len(), 6);
        let steps: Vec<Step> = acoes.iter().map(|a| a.lower()).collect();
        assert!(steps.contains(&Step::Gather));
        assert!(steps.contains(&Step::Move { x: 9, y: 9 }));
        assert!(steps.contains(&Step::Craft { code: "copper_bar".to_string() }));
        assert!(steps.contains(&Step::Move { x: 1, y: 5 }));
        assert!(steps.contains(&Step::Craft { code: "copper_dagger".to_string() }));
        assert!(steps.contains(&Step::Move { x: 2, y: 1 }));
    }

    #[test]
    fn generate_craft_actions_vazio_quando_nada_conhecido() {
        let k = Knowledge::build(vec![], vec![], vec![], vec![]);
        let bar = bar_recipe();
        let dagger = dagger_recipe();
        assert!(generate_craft_actions(&k, "copper_ore", "copper_bar", &bar, "copper_dagger", &dagger).is_empty());
    }
}
