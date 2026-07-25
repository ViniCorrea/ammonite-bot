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
        let mut resource_tiles: HashMap<String, Vec<(i32, i32)>> = HashMap::new();
        for tile in maps {
            if let Some(content) = &tile.interactions.content {
                if content.type_ == "resource" {
                    // PERF: `content.code.clone()` — cópia de heap do String da chave por
                    // tile de recurso. Aqui o clone é INEVITÁVEL: `content` é um empréstimo
                    // (`&MapContent`), e não se pode mover um campo para fora de algo que
                    // você só tomou emprestado. Precisamos de um String próprio para a chave.
                    // Cold path (1x no boot); (x,y) são i32 Copy, sem alocação.
                    resource_tiles.entry(content.code.clone()).or_default().push((tile.x, tile.y));
                }
            }
        }

        Knowledge { resources, resource_tiles }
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
}
