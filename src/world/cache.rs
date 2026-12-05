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
// Bump quando o FORMATO do que cacheamos ganha campos (ex.: Item.effects): caches de
// schema anterior viram miss e são re-buscados, em vez de servir dados incompletos.
pub const CACHE_SCHEMA: u32 = 4;

#[derive(Debug, Serialize, Deserialize)]
pub struct CachedWorld {
    #[serde(default)]
    pub schema: u32,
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
    let world: CachedWorld = serde_json::from_slice(&bytes).ok()?;
    (world.schema == CACHE_SCHEMA).then_some(world)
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
            schema: CACHE_SCHEMA,
            version: "v1".to_string(),
            resources: vec![Resource { code: "copper_rocks".to_string(), skill: "mining".to_string(), level: 1, drops: vec![] }],
            maps: vec![MapTile { x: 2, y: 0, interactions: MapInteractions { content: None }, ..Default::default() }],
            monsters: vec![],
            items: vec![],
        }
    }

    #[test]
    fn old_schema_cache_is_a_miss() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.json");
        let mut w = sample();
        w.schema = CACHE_SCHEMA - 1;
        save(&path, &w).unwrap();
        assert!(load(&path).is_none());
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
        // Mesmo com o schema atual, `items` ausente não quebra: fica vazio. (Cache SEM
        // `schema` é outro caso: vira miss — ver old_schema_cache_is_a_miss.)
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.json");
        let json = serde_json::json!({ "schema": CACHE_SCHEMA, "version": "v1", "resources": [], "maps": [], "monsters": [] });
        std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();

        let loaded = load(&path).unwrap();

        assert!(loaded.items.is_empty());
    }
}
