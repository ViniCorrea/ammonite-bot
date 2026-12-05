// O desenho de cada tile, para a cena dos cartões da UI. Nada de decisão do bot passa por aqui:
// os índices de `Knowledge` seguem ignorando a camada.

use std::collections::HashMap;

use protocol::{TileContentView, TileView};

use crate::world::models::MapTile;

const SURFACE: &str = "overworld";

fn layer_or_surface(layer: &str) -> &str {
    if layer.is_empty() { SURFACE } else { layer }
}

/// Camada → (x, y) → desenho.
// PERF: dois níveis de mapa para a consulta não alocar a String da camada na chave.
#[derive(Debug, Default)]
pub struct Scenery(HashMap<String, HashMap<(i32, i32), TileView>>);

impl Scenery {
    // PERF: clona skin e conteúdo de cada tile (~poucos milhares), uma vez no boot.
    pub fn build(maps: &[MapTile]) -> Scenery {
        let mut layers: HashMap<String, HashMap<(i32, i32), TileView>> = HashMap::new();
        for t in maps.iter().filter(|t| !t.skin.is_empty()) {
            let content = t.interactions.content.as_ref()
                .map(|c| TileContentView { kind: c.type_.clone(), code: c.code.clone() });
            layers.entry(layer_or_surface(&t.layer).to_string()).or_default()
                .insert((t.x, t.y), TileView { skin: t.skin.clone(), content });
        }
        Scenery(layers)
    }

    /// `None` para tile desconhecido ou sem desenho. Camada "" vale a superfície.
    // PERF: devolve cópia própria porque vai direto para o fio; 1 por ação.
    pub fn tile(&self, layer: &str, x: i32, y: i32) -> Option<TileView> {
        self.0.get(layer_or_surface(layer))?.get(&(x, y)).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::models::{MapContent, MapInteractions, MapTile};

    fn tile(layer: &str, skin: &str, code: &str) -> MapTile {
        MapTile { x: 1, y: 2, skin: skin.into(), layer: layer.into(),
            interactions: MapInteractions { content: Some(MapContent { type_: "monster".into(), code: code.into() }) } }
    }

    #[test]
    fn same_xy_resolves_by_layer() {
        let s = Scenery::build(&[tile("overworld", "forest_1", "chicken"), tile("underground", "cave_1", "bat")]);
        assert_eq!(s.tile("underground", 1, 2).unwrap().skin, "cave_1");
        let top = s.tile("", 1, 2).unwrap();
        assert_eq!((top.skin.as_str(), top.content.unwrap().code.as_str()), ("forest_1", "chicken"));
        assert_eq!(s.tile("overworld", 9, 9), None);
    }

    #[test]
    fn tile_without_art_is_none() {
        assert_eq!(Scenery::build(&[tile("overworld", "", "chicken")]).tile("overworld", 1, 2), None);
    }
}
