use std::cmp::Ordering;
use std::collections::{BinaryHeap};

// Imports de alta performance para Hashing
// O HashMap padrão do Rust é lento (SipHash). FxHashMap é a escolha certa para A*.
use rustc_hash::FxHashMap;

use crate::brain::action::{generate_actions, generate_craft_actions, generate_fight_actions, Action, GATHER_COST, FIGHT_COST, CRAFT_COST};
use crate::brain::plan_state::PlanState;
use crate::brain::step::Step;
use crate::world::knowledge::Knowledge;

// Rede de segurança: se a busca expandir mais que isto, aborta. Não é otimização
// — é defesa contra bug (heurística/apply mal-escritos poderiam nunca convergir e
// travar o REPL). PERF: irrelevante ao custo real (nunca chegamos perto no escopo
// A); circuit-breaker puro.
pub const MAX_NODES: usize = 100_000;

// Falhas de PLANEJAMENTO — distintas das de EXECUÇÃO (GameError do L0). Planejar é
// puro/offline: estas falhas são sobre o mundo-modelo não permitir um plano.
#[derive(Debug, PartialEq, Eq)]
pub enum PlanError {
    UnknownResource(String), // o code não existe no Knowledge
    UnknownMonster(String),  // o code não existe no catálogo de monstros do Knowledge
    UnknownRecipe(String),   // o code não tem craft na receita (Knowledge::recipe = None)
    NotChainable(String),    // 0 ou 2+ ingredientes encadeáveis, ou mais de 1 ingrediente
                              // total num dos dois níveis (ver plan_craft). Payload
                              // ASSIMÉTRICO de propósito: code do ALVO quando a receita
                              // do alvo falha a checagem; code do INTERMEDIÁRIO quando é
                              // a receita DELE que falha a mesma checagem um nível abaixo
                              // — sempre aponta pro nível que efetivamente falhou.
    ChainTooDeep(String),    // o ingrediente encadeável não é "folha": tem receita própria
                              // de 2º nível (fora do escopo de 1 nível desta fatia)
    NoTiles(String),         // o recurso/skill existe mas nenhum tile o oferece
    // A heurística de plan_craft assume produce=1 por craft em ambos os níveis
    // (verdade para copper_bar/copper_dagger, mas NÃO para maple_syrup, que
    // produz 2 por craft). String é o code da receita (intermediário ou alvo)
    // cujo craft.quantity != 1 — fora do escopo de 1 nível desta fatia.
    UnsupportedProduceQuantity(String),
    NoPlan,                  // A* esgotou a busca sem satisfazer o goal
}

// Nó da fronteira do A*. Guardamos `f = g + h` PRÉ-CALCULADO no push (Opção 1): a
// heurística roda 1x por nó, e o Ord só compara um u32 pronto.
// PERF: evita O(nós × log nós) execuções da heurística que recomputá-la no cmp
// causaria. Em C# seria PriorityQueue<Node,int> (prioridade explícita no Enqueue);
// em Python heapq empurrando (f, contador, state); em JS não há heap nativo.
struct Node {
    state: PlanState,
    g: u32, // custo real acumulado start -> aqui
    f: u32, // g + h
}

// BinaryHeap é um MAX-heap, mas o A* quer o MENOR f. Invertendo a comparação de f
// (other vs self) o "maior" do heap passa a ser o de menor f. Desempate estável
// por g e depois por state mantém o Ord coerente com Eq (contrato do Ord). Padrão
// idêntico ao exemplo de Dijkstra da doc da std (BinaryHeap).
impl Ord for Node {
    fn cmp(&self, other: &Self) -> Ordering {
        other.f.cmp(&self.f)
            .then_with(|| self.g.cmp(&other.g))
            .then_with(|| self.state.cmp(&other.state))
    }
}
impl PartialOrd for Node { fn partial_cmp(&self, other: &Self) -> Option<Ordering> { Some(self.cmp(other)) } }
impl PartialEq for Node { fn eq(&self, other: &Self) -> bool { self.cmp(other) == Ordering::Equal } }
impl Eq for Node {}

// Reconstrói o plano (do fim ao início e depois inverte) a partir do mapa
// came_from: estado -> (estado anterior, índice da ação usada). Devolve
// referências às ações emprestadas de `actions` (lifetime 'a).
fn reconstruct<'a>(
    mut state: PlanState,
    start: PlanState,
    came_from: &FxHashMap<PlanState, (PlanState, usize)>,
    actions: &'a [Box<dyn Action>],
) -> Vec<&'a dyn Action> {

    let mut plano: Vec<&'a dyn Action> = Vec::new();

    while state != start {
        // falhar de forma descritiva caso a invariante do A* quebre.
        let (anterior, idx) = came_from.get(&state).expect("Falha Crítica: Estado ausente na reconstrução do caminho. Possível quebra de invariante do A*.");
        let acao = actions.get(*idx).expect("Falha Crítica: Índice de ação fora dos limites.");

        plano.push(acao.as_ref());
        state = *anterior;
    }
    plano.reverse();
    plano
}

// Busca A* para frente: do `start`, aplica ações cujo precondition passa, até um
// estado satisfazer `goal`. Devolve o plano de menor custo, ou None (sem plano /
// max_nodes estourado).
pub fn plan<'a>(
    start: PlanState,
    actions: &'a [Box<dyn Action>],
    goal: &dyn Fn(&PlanState) -> bool,
    heuristic: &dyn Fn(&PlanState) -> u32,
    max_nodes: usize,
) -> Option<Vec<&'a dyn Action>> {
    // Otimização: pré-alocar as coleções reduz as alocações de heap no começo da busca.
    let mut open = BinaryHeap::with_capacity(128);
    let mut g_score = FxHashMap::with_capacity_and_hasher(128, Default::default());
    let mut came_from = FxHashMap::with_capacity_and_hasher(128, Default::default());

    // semear a fronteira com o start
    g_score.insert(start, 0);
    open.push(Node { state: start, g: 0, f: heuristic(&start) });

    let mut expandidos: usize = 0;
    while let Some(node) = open.pop() {
        // 1. circuit-breaker ANTES de expandir
        if expandidos >= max_nodes { return None; }
        expandidos += 1;

        // 2. chegou? reconstrói e retorna
        if goal(&node.state) {
            return Some(reconstruct(node.state, start, &came_from, actions));
        }

        // 3. entrada obsoleta?
        // Descarte de nós obsoletos na Priority Queue.
        // Como não podemos atualizar um nó no BinaryHeap, podemos ter cópias duplicadas do mesmo estado.
        // Se este nó tiver um `g` maior do que o melhor já encontrado para ele, nós o pulamos.
        if let Some(&melhor_g) = g_score.get(&node.state) && node.g > melhor_g {
            continue;
        }

        // 4. expandir vizinhos
        for (idx, acao) in actions.iter().enumerate() {
            if !acao.precondition(&node.state) { continue; }
            let viz = acao.apply(node.state);           // node.state é Copy → sem move
            let tentative = node.g + acao.cost(&node.state);
            let atual = g_score.get(&viz).copied().unwrap_or(u32::MAX);
            if tentative < atual {                      // relaxamento: só se melhora
                g_score.insert(viz, tentative);
                came_from.insert(viz, (node.state, idx));
                open.push(Node { state: viz, g: tentative, f: tentative + heuristic(&viz) });
            }
        }
    }
    None // fronteira esvaziou sem atingir o g
}

// Planeja "coletar `count` unidades de `resource_code`" e devolve Steps prontos
// para o Executor L0. Puro/síncrono: nenhuma rede aqui — só consulta o Knowledge
// já carregado e roda o A*.
//
// Ordem dos erros importa: reportamos o MAIS específico primeiro. "recurso não
// existe" (o code é inválido) é distinto de "recurso existe mas nenhum tile o
// dropa" (mundo conhecido incompleto) — o REPL/utility acima quer diferenciar
// "você digitou errado" de "eu ainda não explorei onde isso fica".
pub fn plan_gather(
    knowledge: &Knowledge,
    resource_code: &str,
    count: u32,
    start_pos: (i32, i32),
) -> Result<Vec<Step>, PlanError> {
    // Falha cedo com o erro mais específico: recurso inexistente vs sem tiles.
    if knowledge.resource(resource_code).is_none() {
        return Err(PlanError::UnknownResource(resource_code.to_string()));
    }
    if knowledge.resource_tiles(resource_code).is_empty() {
        return Err(PlanError::NoTiles(resource_code.to_string()));
    }

    let actions = generate_actions(knowledge, resource_code);
    let start = PlanState { pos: start_pos, gathered: 0, intermediate: 0, crafted: 0, defeated: 0 };
    let goal = |s: &PlanState| s.gathered >= count;
    // `min(count)` protege a subtração u32 da heurística contra underflow quando
    // um estado já passou de `count` (u32 em debug entra em pânico ao subtrair
    // além de 0). PERF: min de dois u32 — trivial. A heurística usa o MESMO
    // GATHER_COST das ações, logo continua admissível (nunca superestima).
    let heuristic = |s: &PlanState| (count - s.gathered.min(count)) * GATHER_COST;

    match plan(start, &actions, &goal, &heuristic, MAX_NODES) {
        Some(plano) => Ok(plano.iter().map(|a| a.lower()).collect()),
        None => Err(PlanError::NoPlan),
    }
}

// Planeja "derrotar `count` monstros `monster_code`" → Steps para o Executor L0.
// Puro/síncrono (só consulta o Knowledge + roda o A*). Naïveté deliberada (paridade
// com o Gather planner): NÃO modela HP entre lutas — assume cada luta vencível
// (validada pelo estimador na escolha do monstro na L1) e deixa a L1 reativa/resiliência
// cuidar do descanso. Mesmo seam do Gather planner não modelar o inventário enchendo.
pub fn plan_fight(
    knowledge: &Knowledge,
    monster_code: &str,
    count: u32,
    start_pos: (i32, i32),
) -> Result<Vec<Step>, PlanError> {
    // Erro mais específico primeiro: monstro inexistente vs sem tiles conhecidos.
    if knowledge.monster(monster_code).is_none() {
        return Err(PlanError::UnknownMonster(monster_code.to_string()));
    }
    if knowledge.monster_tiles(monster_code).is_empty() {
        return Err(PlanError::NoTiles(monster_code.to_string()));
    }

    let actions = generate_fight_actions(knowledge, monster_code);
    let start = PlanState { pos: start_pos, gathered: 0, intermediate: 0, crafted: 0, defeated: 0 };
    let goal = |s: &PlanState| s.defeated >= count;
    // Heurística admissível: usa o MESMO FIGHT_COST das ações (nunca superestima);
    // min(count) guarda o underflow do u32 quando defeated já passou de count.
    let heuristic = |s: &PlanState| (count - s.defeated.min(count)) * FIGHT_COST;

    match plan(start, &actions, &goal, &heuristic, MAX_NODES) {
        Some(plano) => Ok(plano.iter().map(|a| a.lower()).collect()),
        None => Err(PlanError::NoPlan),
    }
}

// Planeja "craftar `n` unidades de `target_code`" quando o alvo depende de UM
// material intermediário craftável a partir de UMA matéria-prima coletável
// (encadeamento de exatamente 1 nível — ver design). Devolve Steps prontos para
// o Executor L0, na mesma família de plan_gather/plan_fight.
//
// Ordem dos erros (mais específico primeiro):
//   1. UnknownRecipe(target)    — target_code não tem craft na receita
//   2. NotChainable(...)        — a receita do alvo (ou do intermediário) não tem
//                                 exatamente 1 RecipeItem, ou esse ingrediente não
//                                 tem receita própria
//   3. ChainTooDeep(raw_code)   — a matéria-prima também teria receita própria
//                                 (cadeia de profundidade > 1, fora de escopo)
//   4. NoTiles(raw_code|skill)  — recurso bruto ou algum dos dois workshops
//                                 desconhecidos no mundo já explorado
pub fn plan_craft(
    knowledge: &Knowledge,
    target_code: &str,
    n: u32,
    start_pos: (i32, i32),
) -> Result<Vec<Step>, PlanError> {
    let target_recipe = knowledge.recipe(target_code)
        .ok_or_else(|| PlanError::UnknownRecipe(target_code.to_string()))?;

    // Exatamente 1 ingrediente TOTAL na receita do alvo, e esse ingrediente
    // precisa ter receita própria (ser "encadeável"). Isso cobre tanto "0 ou 2+
    // ingredientes encadeáveis" quanto "ingredientes extras não-encadeáveis que
    // este modelo de 1 cadeia não sabe planejar" com o MESMO erro.
    if target_recipe.items.len() != 1 {
        return Err(PlanError::NotChainable(target_code.to_string()));
    }
    let chain_code = target_recipe.items[0].code.clone();
    let chain_recipe = match knowledge.recipe(&chain_code) {
        Some(r) => r,
        None => return Err(PlanError::NotChainable(target_code.to_string())),
    };

    // A receita do intermediário também precisa ter exatamente 1 ingrediente (a
    // matéria-prima) — mesma simplificação um nível abaixo.
    if chain_recipe.items.len() != 1 {
        return Err(PlanError::NotChainable(chain_code));
    }
    let raw_code = chain_recipe.items[0].code.clone();

    // Se a matéria-prima TAMBÉM tiver receita própria, a cadeia tem profundidade
    // > 1 — fora de escopo desta fatia.
    if knowledge.recipe(&raw_code).is_some() {
        return Err(PlanError::ChainTooDeep(raw_code));
    }

    if knowledge.tiles_for_item_drop(&raw_code).is_empty() {
        return Err(PlanError::NoTiles(raw_code));
    }
    if knowledge.workshop_tiles(&chain_recipe.skill).is_empty() {
        return Err(PlanError::NoTiles(chain_recipe.skill.clone()));
    }
    if knowledge.workshop_tiles(&target_recipe.skill).is_empty() {
        return Err(PlanError::NoTiles(target_recipe.skill.clone()));
    }

    // Assume produce=1 por chamada de craft em ambos os níveis (verdadeiro para
    // o dado real copper_bar/copper_dagger, mas NÃO para maple_syrup, quantity=2)
    // — ver "Limitações conhecidas" do spec. A heurística abaixo só é admissível
    // sob essa premissa; um dado real com quantity != 1 vira erro de planejamento
    // em vez de panic (debug) ou heurística inadmissível silenciosa (release).
    if chain_recipe.quantity != 1 {
        return Err(PlanError::UnsupportedProduceQuantity(chain_code));
    }
    if target_recipe.quantity != 1 {
        return Err(PlanError::UnsupportedProduceQuantity(target_code.to_string()));
    }
    let raw_per_chain = chain_recipe.items[0].quantity as u32;
    let chain_per_target = target_recipe.items[0].quantity as u32;

    let actions = generate_craft_actions(
        knowledge, &raw_code, &chain_code, chain_recipe, target_code, target_recipe,
    );
    let start = PlanState { pos: start_pos, gathered: 0, intermediate: 0, crafted: 0, defeated: 0 };
    let goal = |s: &PlanState| s.crafted >= n;
    // Admissível: usa os MESMOS CRAFT_COST/GATHER_COST das ações; saturating_sub
    // guarda o underflow do u32 quando um contador já passou do necessário.
    let heuristic = |s: &PlanState| {
        let rem_crafted = n.saturating_sub(s.crafted);
        let rem_chain = rem_crafted.saturating_mul(chain_per_target).saturating_sub(s.intermediate);
        let rem_raw = rem_chain.saturating_mul(raw_per_chain).saturating_sub(s.gathered);
        rem_crafted.saturating_mul(CRAFT_COST)
            .saturating_add(rem_chain.saturating_mul(CRAFT_COST))
            .saturating_add(rem_raw.saturating_mul(GATHER_COST))
    };

    match plan(start, &actions, &goal, &heuristic, MAX_NODES) {
        Some(plano) => Ok(plano.iter().map(|a| a.lower()).collect()),
        None => Err(PlanError::NoPlan),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::action::{Action, MoveTo, Gather, GATHER_COST};
    use crate::brain::plan_state::PlanState;
    use crate::brain::step::Step;

    fn start(x: i32, y: i32) -> PlanState { PlanState { pos: (x, y), gathered: 0, intermediate: 0, crafted: 0, defeated: 0 } }

    // Constrói ações "à mão" para um conjunto de tiles (sem passar por Knowledge).
    fn acoes_para(tiles: &[(i32, i32)]) -> Vec<Box<dyn Action>> {
        let mut v: Vec<Box<dyn Action>> = Vec::new();
        for &(x, y) in tiles {
            v.push(Box::new(MoveTo { x, y }));
            v.push(Box::new(Gather { x, y }));
        }
        v
    }

    // Reduz o plano a Steps para asserção legível.
    fn steps(plano: Vec<&dyn Action>) -> Vec<Step> { plano.iter().map(|a| a.lower()).collect() }

    fn goal_n(n: u32) -> impl Fn(&PlanState) -> bool { move |s: &PlanState| s.gathered >= n }
    fn heur_n(n: u32) -> impl Fn(&PlanState) -> u32 { move |s: &PlanState| (n - s.gathered.min(n)) * GATHER_COST }

    #[test]
    fn goal_ja_satisfeito_devolve_plano_vazio() {
        let acoes = acoes_para(&[(2, 0)]);
        let s = PlanState { pos: (0, 0), gathered: 5, intermediate: 0, crafted: 0, defeated: 0 };
        let plano = plan(s, &acoes, &goal_n(3), &heur_n(3), MAX_NODES).unwrap();
        assert!(plano.is_empty());
    }

    #[test]
    fn start_no_tile_so_gathers_sem_move() {
        let acoes = acoes_para(&[(2, 0)]);
        let plano = plan(start(2, 0), &acoes, &goal_n(2), &heur_n(2), MAX_NODES).unwrap();
        assert_eq!(steps(plano), vec![Step::Gather, Step::Gather]);
    }

    #[test]
    fn start_longe_move_depois_gathers() {
        let acoes = acoes_para(&[(2, 0)]);
        let plano = plan(start(0, 0), &acoes, &goal_n(3), &heur_n(3), MAX_NODES).unwrap();
        assert_eq!(steps(plano), vec![Step::Move { x: 2, y: 0 }, Step::Gather, Step::Gather, Step::Gather]);
    }

    #[test]
    fn escolhe_o_tile_mais_perto() {
        // (2,0) dist 2 vs (5,5) dist 10 a partir de (0,0). O A* deve ir ao mais
        // perto — prova que o CUSTO guia a busca, não a ordem de geração.
        let acoes = acoes_para(&[(5, 5), (2, 0)]); // mais longe primeiro de propósito
        let plano = plan(start(0, 0), &acoes, &goal_n(1), &heur_n(1), MAX_NODES).unwrap();
        assert_eq!(steps(plano), vec![Step::Move { x: 2, y: 0 }, Step::Gather]);
    }

    #[test]
    fn sem_tile_alcancavel_devolve_none() {
        let acoes = acoes_para(&[]); // nenhum tile
        assert!(plan(start(0, 0), &acoes, &goal_n(1), &heur_n(1), MAX_NODES).is_none());
    }

    #[test]
    fn estourar_max_nodes_devolve_none() {
        // max_nodes = 0: aborta antes de expandir qualquer nó.
        let acoes = acoes_para(&[(2, 0)]);
        assert!(plan(start(0, 0), &acoes, &goal_n(3), &heur_n(3), 0).is_none());
    }

    // --- Task 4: plan_gather (ponte para Vec<Step>) ---
    use crate::world::knowledge::Knowledge;
    use crate::world::models::{Resource, MapTile, MapInteractions, MapContent};

    fn res(code: &str) -> Resource { Resource { code: code.to_string(), skill: "mining".to_string(), level: 1, drops: vec![] } }
    fn rtile(x: i32, y: i32, code: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: Some(MapContent { type_: "resource".to_string(), code: code.to_string() }),
        }, ..Default::default() }
    }
    fn res_with_drop(code: &str, drop_code: &str) -> Resource {
        Resource { code: code.to_string(), skill: "mining".to_string(), level: 1,
            drops: vec![crate::world::models::DropRate { code: drop_code.to_string(), rate: 1, min_quantity: 1, max_quantity: 1 }] }
    }

    #[test]
    fn plan_gather_produz_move_mais_gathers_do_tile_mais_perto() {
        let k = Knowledge::build(
            vec![res("copper_rocks")],
            vec![rtile(2, 0, "copper_rocks"), rtile(5, 5, "copper_rocks")],
            vec![],
            vec![],
        );
        let steps = plan_gather(&k, "copper_rocks", 3, (0, 0)).unwrap();
        assert_eq!(steps, vec![Step::Move { x: 2, y: 0 }, Step::Gather, Step::Gather, Step::Gather]);
    }

    #[test]
    fn plan_gather_count_zero_e_plano_vazio() {
        let k = Knowledge::build(vec![res("copper_rocks")], vec![rtile(2, 0, "copper_rocks")], vec![], vec![]);
        assert_eq!(plan_gather(&k, "copper_rocks", 0, (0, 0)).unwrap(), vec![]);
    }

    #[test]
    fn plan_gather_recurso_desconhecido_e_erro() {
        let k = Knowledge::build(vec![], vec![], vec![], vec![]);
        assert_eq!(plan_gather(&k, "nope", 1, (0, 0)), Err(PlanError::UnknownResource("nope".to_string())));
    }

    #[test]
    fn plan_gather_recurso_sem_tiles_e_erro() {
        // recurso existe na definição, mas nenhum tile no mapa
        let k = Knowledge::build(vec![res("copper_rocks")], vec![], vec![], vec![]);
        assert_eq!(plan_gather(&k, "copper_rocks", 1, (0, 0)), Err(PlanError::NoTiles("copper_rocks".to_string())));
    }

    // --- Task 6: plan_fight (ponte para Vec<Step>) ---

    fn mon_p(code: &str, level: i32, hp: i32) -> crate::world::models::Monster {
        crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![], 
            code: code.to_string(), name: code.to_string(), level, hp,
            attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            min_gold: 0, max_gold: 0, drops: vec![],
        }
    }
    fn mtile(x: i32, y: i32, code: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: Some(MapContent { type_: "monster".to_string(), code: code.to_string() }),
        }, ..Default::default() }
    }

    #[test]
    fn plan_fight_produz_move_mais_fights_do_tile_mais_perto() {
        let k = Knowledge::build(vec![], vec![mtile(3, 0, "chicken"), mtile(6, 6, "chicken")], vec![mon_p("chicken", 1, 30)], vec![]);
        let steps = plan_fight(&k, "chicken", 2, (0, 0)).unwrap();
        assert_eq!(steps, vec![Step::Move { x: 3, y: 0 }, Step::Fight, Step::Fight]);
    }

    #[test]
    fn plan_fight_count_zero_e_plano_vazio() {
        let k = Knowledge::build(vec![], vec![mtile(3, 0, "chicken")], vec![mon_p("chicken", 1, 30)], vec![]);
        assert_eq!(plan_fight(&k, "chicken", 0, (0, 0)).unwrap(), vec![]);
    }

    #[test]
    fn plan_fight_monstro_desconhecido_e_erro() {
        let k = Knowledge::build(vec![], vec![], vec![], vec![]);
        assert_eq!(plan_fight(&k, "nope", 1, (0, 0)), Err(PlanError::UnknownMonster("nope".to_string())));
    }

    #[test]
    fn plan_fight_monstro_sem_tiles_e_erro() {
        // monstro existe no catálogo, mas nenhum tile no mapa.
        let k = Knowledge::build(vec![], vec![], vec![mon_p("chicken", 1, 30)], vec![]);
        assert_eq!(plan_fight(&k, "chicken", 1, (0, 0)), Err(PlanError::NoTiles("chicken".to_string())));
    }

    // --- Task: plan_craft (encadeamento de 1 nível) ---
    // CRAFT_COST já chega via `use super::*;` (import de topo do módulo, ao lado
    // de generate_craft_actions) — reimportar aqui seria redundante.
    use crate::world::models::{CraftInfo, RecipeItem, Item};

    fn workshop_tile_c(x: i32, y: i32, skill: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: Some(MapContent { type_: "workshop".to_string(), code: skill.to_string() }),
        }, ..Default::default() }
    }

    fn item_no_craft(code: &str) -> Item {
        Item { conditions: vec![],  effects: vec![], code: code.to_string(), name: code.to_string(), level: 1,
            type_: "resource".to_string(), subtype: "mining".to_string(), craft: None }
    }

    fn item_with_craft(code: &str, skill: &str, ingredient: &str, qty: i32) -> Item {
        Item { conditions: vec![],  effects: vec![], code: code.to_string(), name: code.to_string(), level: 1,
            type_: "item".to_string(), subtype: "bar".to_string(),
            craft: Some(CraftInfo {
                skill: skill.to_string(), level: 1, quantity: 1,
                items: vec![RecipeItem { code: ingredient.to_string(), quantity: qty }],
            }) }
    }

    fn item_with_craft_produce(code: &str, skill: &str, ingredient: &str, qty: i32, produce: i32) -> Item {
        Item { conditions: vec![],  effects: vec![], code: code.to_string(), name: code.to_string(), level: 1,
            type_: "item".to_string(), subtype: "bar".to_string(),
            craft: Some(CraftInfo {
                skill: skill.to_string(), level: 1, quantity: produce,
                items: vec![RecipeItem { code: ingredient.to_string(), quantity: qty }],
            }) }
    }

    fn item_with_craft_n_ingredients(code: &str, skill: &str, ingredients: Vec<(&str, i32)>) -> Item {
        Item { conditions: vec![],  effects: vec![], code: code.to_string(), name: code.to_string(), level: 1,
            type_: "item".to_string(), subtype: "bar".to_string(),
            craft: Some(CraftInfo {
                skill: skill.to_string(), level: 1, quantity: 1,
                items: ingredients.into_iter()
                    .map(|(c, q)| RecipeItem { code: c.to_string(), quantity: q })
                    .collect(),
            }) }
    }

    fn full_chain_world() -> Knowledge {
        Knowledge::build(
            vec![res_with_drop("copper_rocks", "copper_ore")],
            vec![
                rtile(9, 9, "copper_rocks"),
                workshop_tile_c(1, 5, "mining"),
                workshop_tile_c(2, 1, "weaponcrafting"),
            ],
            vec![],
            vec![
                item_no_craft("copper_ore"),
                item_with_craft("copper_bar", "mining", "copper_ore", 10),
                item_with_craft("copper_dagger", "weaponcrafting", "copper_bar", 6),
            ],
        )
    }

    #[test]
    fn plan_craft_gera_gather_craftintermediate_craft_na_ordem_certa() {
        let k = full_chain_world();
        let steps = plan_craft(&k, "copper_dagger", 1, (0, 0)).unwrap();
        // 1 dagger consome 6 bars (receita: quantity=6 de copper_bar); cada bar
        // consome 10 ore (receita: quantity=10 de copper_ore) -> 6 crafts de bar,
        // 60 gathers de ore, 1 craft de dagger.
        let crafts_dagger = steps.iter().filter(|s| **s == Step::Craft { code: "copper_dagger".to_string() }).count();
        let crafts_bar = steps.iter().filter(|s| **s == Step::Craft { code: "copper_bar".to_string() }).count();
        let gathers = steps.iter().filter(|s| **s == Step::Gather).count();
        assert_eq!(crafts_dagger, 1);
        assert_eq!(crafts_bar, 6);
        assert_eq!(gathers, 60);
        // Pino o plano INTEIRO, não só as contagens por tipo: com 1 tile por
        // recurso/workshop na fixture, o A* nunca tem escolha de rota — o único
        // plano possível visita (9,9) uma vez, depois (1,5), depois (2,1),
        // então são exatamente 3 moves (um por destino, na primeira vez que o
        // plano chega lá). Isso pega uma regressão na heurística que ainda
        // acerte as contagens por tipo mas quebre a ordem ou insira moves
        // redundantes.
        let moves = steps.iter().filter(|s| matches!(s, Step::Move { .. })).count();
        assert_eq!(moves, 3);
        assert_eq!(steps.len(), 60 + 6 + 1 + 3);
        // a ordem final tem que terminar no craft do alvo
        assert_eq!(steps.last(), Some(&Step::Craft { code: "copper_dagger".to_string() }));
    }

    #[test]
    fn plan_craft_n_zero_e_plano_vazio() {
        let k = full_chain_world();
        assert_eq!(plan_craft(&k, "copper_dagger", 0, (0, 0)).unwrap(), vec![]);
    }

    #[test]
    fn plan_craft_alvo_sem_receita_e_unknown_recipe() {
        let k = Knowledge::build(vec![], vec![], vec![], vec![item_no_craft("copper_ore")]);
        assert_eq!(plan_craft(&k, "copper_ore", 1, (0, 0)), Err(PlanError::UnknownRecipe("copper_ore".to_string())));
    }

    #[test]
    fn plan_craft_receita_com_zero_ingredientes_e_not_chainable() {
        let item = Item { conditions: vec![],  effects: vec![], code: "widget".to_string(), name: "widget".to_string(), level: 1,
            type_: "item".to_string(), subtype: "x".to_string(),
            craft: Some(CraftInfo { skill: "weaponcrafting".to_string(), level: 1, quantity: 1, items: vec![] }) };
        let k = Knowledge::build(vec![], vec![], vec![], vec![item]);
        assert_eq!(plan_craft(&k, "widget", 1, (0, 0)), Err(PlanError::NotChainable("widget".to_string())));
    }

    #[test]
    fn plan_craft_receita_com_dois_ingredientes_e_not_chainable() {
        let item = item_with_craft_n_ingredients("widget", "weaponcrafting", vec![("copper_bar", 6), ("iron_bar", 3)]);
        let k = Knowledge::build(vec![], vec![], vec![], vec![
            item,
            item_with_craft("copper_bar", "mining", "copper_ore", 10),
            item_with_craft("iron_bar", "mining", "iron_ore", 10),
        ]);
        assert_eq!(plan_craft(&k, "widget", 1, (0, 0)), Err(PlanError::NotChainable("widget".to_string())));
    }

    #[test]
    fn plan_craft_ingrediente_nao_craftavel_e_not_chainable() {
        // "widget" pede "copper_ore" — copper_ore NÃO tem receita própria, então
        // não há nada pra encadear.
        let k = Knowledge::build(vec![], vec![], vec![], vec![
            item_with_craft("widget", "weaponcrafting", "copper_ore", 1),
            item_no_craft("copper_ore"),
        ]);
        assert_eq!(plan_craft(&k, "widget", 1, (0, 0)), Err(PlanError::NotChainable("widget".to_string())));
    }

    #[test]
    fn plan_craft_intermediario_com_dois_ingredientes_e_not_chainable() {
        let bar = item_with_craft_n_ingredients("copper_bar", "mining", vec![("copper_ore", 10), ("coal", 5)]);
        let k = Knowledge::build(vec![], vec![], vec![], vec![
            item_with_craft("copper_dagger", "weaponcrafting", "copper_bar", 6),
            bar,
        ]);
        assert_eq!(plan_craft(&k, "copper_dagger", 1, (0, 0)), Err(PlanError::NotChainable("copper_bar".to_string())));
    }

    #[test]
    fn plan_craft_cadeia_com_profundidade_2_e_chain_too_deep() {
        // copper_bar (intermediário) pede "copper_ore", que POR SUA VEZ tem receita
        // própria — cadeia de profundidade > 1, fora de escopo.
        let k = Knowledge::build(vec![], vec![], vec![], vec![
            item_with_craft("copper_dagger", "weaponcrafting", "copper_bar", 6),
            item_with_craft("copper_bar", "mining", "copper_ore", 10),
            item_with_craft("copper_ore", "mining", "raw_copper", 1),
        ]);
        assert_eq!(plan_craft(&k, "copper_dagger", 1, (0, 0)), Err(PlanError::ChainTooDeep("copper_ore".to_string())));
    }

    #[test]
    fn plan_craft_alvo_com_produce_maior_que_1_e_unsupported_produce_quantity() {
        // Dado real existente: maple_syrup produz 2 por craft (craft.quantity=2).
        // plan_craft não sabe modelar isso (heurística assume produce=1) — deve
        // falhar com um erro de planejamento, não panicar (debug) nem silenciosamente
        // gerar uma heurística inadmissível (release).
        let k = Knowledge::build(vec![res_with_drop("copper_rocks", "copper_ore")], vec![
            rtile(9, 9, "copper_rocks"), workshop_tile_c(1, 5, "mining"), workshop_tile_c(2, 1, "weaponcrafting"),
        ], vec![], vec![
            item_no_craft("copper_ore"),
            item_with_craft("copper_bar", "mining", "copper_ore", 10),
            item_with_craft_produce("copper_dagger", "weaponcrafting", "copper_bar", 6, 2),
        ]);
        assert_eq!(plan_craft(&k, "copper_dagger", 1, (0, 0)), Err(PlanError::UnsupportedProduceQuantity("copper_dagger".to_string())));
    }

    #[test]
    fn plan_craft_intermediario_com_produce_maior_que_1_e_unsupported_produce_quantity() {
        let k = Knowledge::build(vec![res_with_drop("copper_rocks", "copper_ore")], vec![
            rtile(9, 9, "copper_rocks"), workshop_tile_c(1, 5, "mining"), workshop_tile_c(2, 1, "weaponcrafting"),
        ], vec![], vec![
            item_no_craft("copper_ore"),
            item_with_craft_produce("copper_bar", "mining", "copper_ore", 10, 2),
            item_with_craft("copper_dagger", "weaponcrafting", "copper_bar", 6),
        ]);
        assert_eq!(plan_craft(&k, "copper_dagger", 1, (0, 0)), Err(PlanError::UnsupportedProduceQuantity("copper_bar".to_string())));
    }

    #[test]
    fn plan_craft_sem_tile_de_recurso_bruto_e_no_tiles() {
        let k = Knowledge::build(vec![], vec![
            workshop_tile_c(1, 5, "mining"), workshop_tile_c(2, 1, "weaponcrafting"),
        ], vec![], vec![
            item_with_craft("copper_dagger", "weaponcrafting", "copper_bar", 6),
            item_with_craft("copper_bar", "mining", "copper_ore", 10),
            item_no_craft("copper_ore"),
        ]);
        assert_eq!(plan_craft(&k, "copper_dagger", 1, (0, 0)), Err(PlanError::NoTiles("copper_ore".to_string())));
    }

    #[test]
    fn plan_craft_sem_workshop_do_intermediario_e_no_tiles() {
        let k = Knowledge::build(vec![res_with_drop("copper_rocks", "copper_ore")], vec![
            rtile(9, 9, "copper_rocks"), workshop_tile_c(2, 1, "weaponcrafting"),
        ], vec![], vec![
            item_with_craft("copper_dagger", "weaponcrafting", "copper_bar", 6),
            item_with_craft("copper_bar", "mining", "copper_ore", 10),
            item_no_craft("copper_ore"),
        ]);
        assert_eq!(plan_craft(&k, "copper_dagger", 1, (0, 0)), Err(PlanError::NoTiles("mining".to_string())));
    }

    #[test]
    fn plan_craft_sem_workshop_do_alvo_e_no_tiles() {
        let k = Knowledge::build(vec![res_with_drop("copper_rocks", "copper_ore")], vec![
            rtile(9, 9, "copper_rocks"), workshop_tile_c(1, 5, "mining"),
        ], vec![], vec![
            item_with_craft("copper_dagger", "weaponcrafting", "copper_bar", 6),
            item_with_craft("copper_bar", "mining", "copper_ore", 10),
            item_no_craft("copper_ore"),
        ]);
        assert_eq!(plan_craft(&k, "copper_dagger", 1, (0, 0)), Err(PlanError::NoTiles("weaponcrafting".to_string())));
    }
}
