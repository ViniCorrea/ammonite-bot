use std::collections::HashMap;
use crate::world::models::{Resource, MapTile};

// `Knowledge` é o "mundo estático já digerido": em vez de guardar as respostas
// cruas da API e varrer tudo a cada pergunta, pré-computamos dois índices no
// boot e respondemos consultas em O(1).
//
//   resources:       code -> Resource        ("o QUÊ existe": skill/level do nó)
//   resource_tiles:  code -> Vec<(x,y)>       ("ONDE está": todas as coords)
//
// O `where` do REPL e (depois) o GOAP perguntam "onde coleto copper_rocks?" —
// isso vira um lookup no HashMap, não uma varredura do mapa inteiro.
pub struct Knowledge {
    resources: HashMap<String, Resource>,
    resource_tiles: HashMap<String, Vec<(i32, i32)>>,
    bank_tiles: Vec<(i32, i32)>, // "onde deposito": todos os tiles com content bank
}

impl Knowledge {
    // Consome os Vec por VALOR (move, sem clone): quem chama entrega a posse dos
    // dados desserializados e nós os realojamos nos índices. Depois do build, os
    // Vec originais deixaram de existir — nada foi copiado à toa.
    //
    // PERF: construir o índice UMA vez aqui troca O(n) por consulta (varrer todos
    // os tiles a cada pergunta) por O(1) amortizado (lookup no HashMap). O custo
    // O(n) é pago no boot e amortizado por milhares de consultas — e o bot é
    // I/O-bound pelo cooldown (project_cpu_budget_cooldown), então esse trabalho
    // de CPU no boot é essencialmente de graça.
    pub fn build(resources: Vec<Resource>, maps: Vec<MapTile>) -> Knowledge {
        // HashMap `resources` (code → Resource) consumindo o Vec.
        // PERF: `r.code.clone()` — uma cópia de heap do String da chave por recurso.
        // É obrigatória, não desperdício: não dá para escrever `(r.code, r)` porque
        // isso moveria `code` PARA FORA de `r` e depois moveria `r` inteiro na mesma
        // expressão (Rust proíbe usar um valor após mover um campo dele). O clone da
        // chave (pequena) desfaz o conflito. Em C#/Python/JS não há essa regra — uma
        // referência à string e ao objeto coexistem; Rust torna a posse explícita.
        // Custo pago 1x no boot, amortizado a ~zero (bot I/O-bound; ver PERF do build).
        let resources: HashMap<String, Resource> = resources.into_iter().map(|r| (r.code.clone(), r)).collect();

        // para cada tile cujo `interactions.content`
        //       existe E tem type_ == "resource", empurrar (x,y) em
        //       resource_tiles[content.code]. (o conteúdo é aninhado; ver MapTile)
        // resumindo cara cada codigo de um recurso, temos a coordenada de todos os tiles que o contêm.
        // Também indexamos os tiles de banco (type_ == "bank") no mesmo laço —
        // são dois índices, mas um único passe sobre `maps`.
        let mut resource_tiles: HashMap<String, Vec<(i32, i32)>> = HashMap::new();
        let mut bank_tiles: Vec<(i32, i32)> = Vec::new();
        for tile in maps {
            if let Some(content) = &tile.interactions.content {
                match content.type_.as_str() {
                    // PERF: content.code.clone() — String own p/ a chave (o `content`
                    // é emprestado; não dá p/ mover um campo p/ fora de um &). Cold
                    // path (boot). Igual ao clone já documentado no índice de recursos.
                    "resource" => { resource_tiles.entry(content.code.clone()).or_default().push((tile.x, tile.y)); }
                    // Banco: só a coordenada importa (não há "code" útil p/ depósito).
                    // (x,y) são i32 Copy → push sem alocação.
                    "bank" => bank_tiles.push((tile.x, tile.y)),
                    _ => {} // monstros, workshops, etc. — fora de escopo desta fatia
                }
            }
        }

        Knowledge { resources, resource_tiles, bank_tiles }
    }

    // Devolve &Resource (empréstimo): o dono continua sendo o Knowledge; quem
    // consulta só olha, não leva. Option porque o code pode não existir.
    pub fn resource(&self, code: &str) -> Option<&Resource> {
        self.resources.get(code)
    }

    // Devolve uma FATIA emprestada das coords. &[] quando o code é desconhecido
    // um slice vazio, não um Option, para o chamador iterar sem ramificar.
    pub fn resource_tiles(&self, code: &str) -> &[(i32, i32)] {
        self.resource_tiles.get(code).map_or(&[][..], |v| v.as_slice())
    }

    // Banco mais perto de `pos` (Manhattan). Option porque o mundo pode não ter
    // banco conhecido (mapa incompleto) — o chamador (Deposit) decide o que fazer.
    // PERF: varre todos os bancos (tipicamente poucos) computando |dx|+|dy|. O(bancos)
    // por chamada; cold path por tick, irrelevante. min_by_key com a distância como
    // chave — em C# seria banks.MinBy(dist); em Python min(banks, key=dist); em JS
    // um reduce comparando. i64 na soma p/ não estourar i32 em coords extremas.
    pub fn nearest_bank(&self, pos: (i32, i32)) -> Option<(i32, i32)> {
        self.bank_tiles
            .iter()
            .copied()
            .min_by_key(|&(x, y)| (x - pos.0).unsigned_abs() as i64 + (y - pos.1).unsigned_abs() as i64)
    }

    // Melhor recurso coletável AGORA: maior `level` entre os que exigem `level <= cap`;
    // empate de tier → tile mais perto de `pos`. Devolve (code, melhor_tile) já
    // resolvido, ou None se nada é alcançável no nível atual / não tem tile.
    //
    // Proxy assumido (v1): usamos o `level` único do personagem como se fosse o nível
    // de TODA skill (não modelamos mining/woodcutting separados ainda) — ver spec.
    //
    // PERF: O(recursos) para achar o maior tier + O(tiles do escolhido) p/ o mais
    // perto. Cold path por tick; clareza > micro-opt. Aloca 1 String (o code do
    // vencedor) — inevitável, o retorno é owned. Em C#/LINQ seria um GroupBy/OrderBy;
    // aqui fazemos à mão p/ ficar explícito.
    pub fn best_gatherable(&self, cap: i32, pos: (i32, i32)) -> Option<(String, (i32, i32))> {
        let dist = |t: &(i32, i32)| (t.0 - pos.0).unsigned_abs() as i64 + (t.1 - pos.1).unsigned_abs() as i64;
        self.resources
            .values()
            .filter(|r| r.level <= cap)                      // alcançável
            .filter_map(|r| {
                // nearest tile deste recurso (pula recursos sem tile conhecido)
                let tile = self.resource_tiles(&r.code).iter().copied().min_by_key(|t| dist(t))?;
                Some((r.level, tile, r.code.clone()))
            })
            // maior tier vence; empate → menor distância do tile escolhido
            .max_by(|a, b| a.0.cmp(&b.0).then_with(|| dist(&b.1).cmp(&dist(&a.1))))
            .map(|(_lvl, tile, code)| (code, tile))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::models::{Resource, MapTile, MapInteractions, MapContent};

    fn res(code: &str) -> Resource { Resource { code: code.to_string(), skill: "mining".to_string(), level: 1 } }
    fn tile(x: i32, y: i32, code: Option<&str>) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: code.map(|c| MapContent { type_: "resource".to_string(), code: c.to_string() }),
        } }
    }

    #[test]
    fn resource_tiles_returns_all_matching_coords() {
        let k = Knowledge::build(
            vec![res("copper_rocks")],
            vec![tile(2, 0, Some("copper_rocks")), tile(3, 1, Some("copper_rocks")), tile(9, 9, None)],
        );
        assert_eq!(k.resource_tiles("copper_rocks"), &[(2, 0), (3, 1)]);
    }

    #[test]
    fn resource_tiles_empty_for_unknown_code() {
        let k = Knowledge::build(vec![], vec![]);
        assert_eq!(k.resource_tiles("nope"), &[] as &[(i32, i32)]);
    }

    #[test]
    fn resource_looks_up_definition() {
        let k = Knowledge::build(vec![res("iron_rocks")], vec![]);
        assert_eq!(k.resource("iron_rocks").unwrap().skill, "mining");
        assert!(k.resource("nope").is_none());
    }

    #[test]
    fn non_resource_content_is_ignored_in_index() {
        // um tile de monstro com o mesmo code não deve entrar no índice de recursos
        let mut t = tile(1, 1, Some("copper_rocks"));
        if let Some(c) = t.interactions.content.as_mut() { c.type_ = "monster".to_string(); }
        let k = Knowledge::build(vec![res("copper_rocks")], vec![t]);
        assert_eq!(k.resource_tiles("copper_rocks"), &[] as &[(i32, i32)]);
    }

    fn bank_tile(x: i32, y: i32) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: Some(MapContent { type_: "bank".to_string(), code: "bank".to_string() }),
        } }
    }
    fn res_lvl(code: &str, level: i32) -> Resource {
        Resource { code: code.to_string(), skill: "mining".to_string(), level }
    }

    #[test]
    fn nearest_bank_picks_closest_by_manhattan() {
        let k = Knowledge::build(vec![], vec![bank_tile(4, 4), bank_tile(1, 0)]);
        assert_eq!(k.nearest_bank((0, 0)), Some((1, 0))); // dist 1 vs 8
    }

    #[test]
    fn nearest_bank_none_when_no_bank() {
        let k = Knowledge::build(vec![res_lvl("copper_rocks", 1)], vec![]);
        assert_eq!(k.nearest_bank((0, 0)), None);
    }

    #[test]
    fn best_gatherable_picks_highest_tier_within_level() {
        // level 5 char: iron(1) e coal(5) são alcançáveis, mithril(20) não.
        let k = Knowledge::build(
            vec![res_lvl("iron_rocks", 1), res_lvl("coal_rocks", 5), res_lvl("mithril_rocks", 20)],
            vec![
                MapTile { x: 2, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "iron_rocks".to_string() }) } },
                MapTile { x: 9, y: 9, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "coal_rocks".to_string() }) } },
                MapTile { x: 1, y: 1, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "mithril_rocks".to_string() }) } },
            ],
        );
        let (code, tile) = k.best_gatherable(5, (0, 0)).unwrap();
        assert_eq!(code, "coal_rocks"); // maior level <= 5
        assert_eq!(tile, (9, 9));       // seu único tile
    }

    #[test]
    fn best_gatherable_breaks_tier_ties_by_nearest_tile() {
        // Dois recursos nível 1; a partir de (0,0) o tile mais perto vence.
        let k = Knowledge::build(
            vec![res_lvl("copper_rocks", 1), res_lvl("ash_tree", 1)],
            vec![
                MapTile { x: 6, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "copper_rocks".to_string() }) } },
                MapTile { x: 2, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "ash_tree".to_string() }) } },
            ],
        );
        let (code, tile) = k.best_gatherable(1, (0, 0)).unwrap();
        assert_eq!(code, "ash_tree");
        assert_eq!(tile, (2, 0));
    }

    #[test]
    fn best_gatherable_none_when_nothing_within_level() {
        let k = Knowledge::build(
            vec![res_lvl("mithril_rocks", 20)],
            vec![MapTile { x: 1, y: 1, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "mithril_rocks".to_string() }) } }],
        );
        assert_eq!(k.best_gatherable(5, (0, 0)), None);
    }
}
