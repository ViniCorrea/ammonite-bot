use crate::brain::plan_state::PlanState;
use crate::brain::step::Step;
use crate::world::knowledge::Knowledge;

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
    fn apply(&self, state: PlanState) -> PlanState { PlanState { pos: (self.x, self.y), gathered: state.gathered } }
    fn cost(&self, state: &PlanState) -> u32 { state.pos.0.abs_diff(self.x) + state.pos.1.abs_diff(self.y) } // distância Manhattan; independente de gathered
    fn lower(&self) -> Step { Step::Move { x: self.x, y: self.y } }
    fn name(&self) -> &str { "MoveTo" }
}

impl Action for Gather {
    // precondition exige estar no tile certo; apply incrementa gathered, preserva pos
    fn precondition(&self, state: &PlanState) -> bool { state.pos == (self.x, self.y) }
    fn apply(&self, state: PlanState) -> PlanState { PlanState { pos: state.pos, gathered: state.gathered + 1 } }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::knowledge::Knowledge;
    use crate::world::models::{Resource, MapTile, MapInteractions, MapContent};
    use crate::brain::step::Step;

    fn st(x: i32, y: i32, g: u32) -> PlanState { PlanState { pos: (x, y), gathered: g } }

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
    fn res(code: &str) -> Resource { Resource { code: code.to_string(), skill: "mining".to_string(), level: 1 } }
    fn tile(x: i32, y: i32, code: Option<&str>) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: code.map(|c| MapContent { type_: "resource".to_string(), code: c.to_string() }),
        } }
    }

    #[test]
    fn generate_actions_cria_moveto_e_gather_por_tile() {
        let k = Knowledge::build(
            vec![res("copper_rocks")],
            vec![tile(2, 0, Some("copper_rocks")), tile(5, 5, Some("copper_rocks"))],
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
        let k = Knowledge::build(vec![], vec![], vec![]);
        assert!(generate_actions(&k, "nope").is_empty());
    }
}
