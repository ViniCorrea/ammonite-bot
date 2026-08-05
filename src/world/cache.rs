use std::path::Path;
use serde::{Serialize, Deserialize};
use crate::world::models::{Resource, MapTile, Monster, Item};

// O "instantâneo" persistido do mundo estático: o que buscamos da API + a versão
// do servidor sob a qual foi capturado. No boot comparamos a versão salva com a
// atual (get_server_version); se divergir, o cache está velho e re-buscamos.
//
// PERF: from_slice/to_vec (usados em load/save) leem/escrevem o JSON INTEIRO em
// memória de uma vez. Cold path (só no boot), então é aceitável; num hot path
// usaríamos BufReader/BufWriter para fazer streaming e não materializar tudo.
#[derive(Debug, Serialize, Deserialize)]
pub struct CachedWorld {
    pub version: String,
    pub resources: Vec<Resource>,
    pub maps: Vec<MapTile>,
    pub monsters: Vec<Monster>,
    #[serde(default)]
    pub items: Vec<Item>,
}

// Carrega o cache. Qualquer falha (arquivo ausente, ilegível, JSON inválido) vira
// `None`: o boot trata isso como cache miss e re-busca da API. NÃO propaga erro —
// um cache velho/corrompido não é uma falha fatal, é só "não temos cache".
pub fn load(path: &Path) -> Option<CachedWorld> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

// Grava o cache. Cria o diretório pai se ele faltar. Propaga erro de I/O REAL
// (disco cheio, permissão) — aqui a falha importa, diferente do load.
pub fn save(path: &Path, world: &CachedWorld) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec(world).map_err(std::io::Error::other)?;
    std::fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::models::{Resource, MapTile, MapInteractions};

    fn sample() -> CachedWorld {
        CachedWorld {
            version: "v1".to_string(),
            resources: vec![Resource { code: "copper_rocks".to_string(), skill: "mining".to_string(), level: 1, drops: vec![] }],
            maps: vec![MapTile { x: 2, y: 0, interactions: MapInteractions { content: None } }],
            monsters: vec![],
            items: vec![],
        }
    }

    #[test]
    fn save_then_load_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.json");
        save(&path, &sample()).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.version, "v1");
        assert_eq!(loaded.resources[0].code, "copper_rocks");
    }

    #[test]
    fn load_missing_file_is_none() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(&dir.path().join("nope.json")).is_none());
    }

    #[test]
    fn load_corrupt_file_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.json");
        std::fs::write(&path, b"{ not json").unwrap();
        assert!(load(&path).is_none()); // degrada, não quebra
    }

    #[test]
    fn save_creates_missing_parent_dir() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("world.json");
        save(&path, &sample()).unwrap();
        assert!(path.exists());
    }

    #[test]
    fn load_missing_items_field_defaults_to_empty() {
        // Simula um cache gravado ANTES deste campo existir — deploy caveat
        // documentado no spec (seção E): não deve quebrar, só ficar vazio.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.json");
        let json = serde_json::json!({ "version": "v1", "resources": [], "maps": [], "monsters": [] });
        std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();

        let loaded = load(&path).unwrap();

        assert!(loaded.items.is_empty());
    }
}
