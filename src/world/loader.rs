use std::path::Path;
use crate::client::{DataClient, GameError};
use crate::world::cache::{self, CachedWorld};
use crate::world::knowledge::Knowledge;

// Boot do conhecimento de mundo. Lê a versão do servidor; se o cache em disco
// existe e a versão bate, carrega do disco (zero requests de dados). Senão,
// busca tudo via DataClient, grava o cache, e devolve o Knowledge.
pub async fn load<C: DataClient>(client: &C, cache_path: &Path) -> Result<Knowledge, GameError> {
    let version = match client.get_server_version().await {
        Ok(v) => v,
        Err(e) => {
            // Falha de rede ao checar a versão: se já existe cache em disco, usa-o
            // (qualquer versão — sem a versão atual não há como comparar) e segue o
            // boot. Só propaga o erro original se não houver cache algum.
            return match cache::load(cache_path) {
                Some(cached) => Ok(Knowledge::build(cached.resources, cached.maps, cached.monsters, cached.items)),
                None => Err(e),
            };
        }
    };

    // Cache válido? (existe E versão bate). Qualquer falha de leitura → None → re-busca.
    if let Some(cached) = cache::load(cache_path)
        && cached.version == version
    {
        return Ok(Knowledge::build(cached.resources, cached.maps, cached.monsters, cached.items));
    }

    // Miss/stale: busca fresca e regrava.
    let resources = client.get_resources().await?;
    let maps = client.get_maps().await?;
    let monsters = client.get_monsters().await?;
    let items = client.get_items().await?;
    let world = CachedWorld { schema: cache::CACHE_SCHEMA, version, resources, maps, monsters, items };
    // PERF: `cache::save` recebe `&world` (empréstimo) e roda ANTES do `Knowledge::build`
    // abaixo, que consome `world.resources`/`world.maps` POR VALOR (move). Como o save
    // só toma emprestado, ele não impede o move seguinte — então nada aqui é clonado.
    // Se a ordem fosse invertida (build primeiro), `world` já teria sido esvaziado pelo
    // move e o save não teria o que gravar; a saída fácil seria clonar os Vecs só para
    // o save, pagando 2x a alocação. Salvar-antes-de-construir é o que evita esse clone.
    // Em C#/Python/JS não existiria essa armadilha: uma referência ao objeto e o
    // "consumo" dele coexistem livremente (GC cuida da vida útil); em Rust ownership é
    // explícito, e a ORDEM das operações é o que decide se algo precisa ser clonado.
    let _ = cache::save(cache_path, &world); // falha ao gravar não impede jogar
    Ok(Knowledge::build(world.resources, world.maps, world.monsters, world.items))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::MockDataClient;
    use crate::world::models::{Resource, MapTile, MapInteractions, MapContent};

    fn setup_mock() -> MockDataClient {
        let m = MockDataClient::new();
        m.set_version("v1");
        m.add_resource(Resource { code: "copper_rocks".to_string(), skill: "mining".to_string(), level: 1, drops: vec![] });
        m.add_map(MapTile { x: 2, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "copper_rocks".to_string() }) }, ..Default::default() });
        m.add_map(MapTile { x: 4, y: 4, interactions: MapInteractions { content: Some(MapContent { type_: "monster".to_string(), code: "chicken".to_string() }) }, ..Default::default() });
        m.add_monster(crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![], 
            code: "chicken".to_string(), name: "Chicken".to_string(), level: 1, hp: 60,
            attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            min_gold: 0, max_gold: 5, drops: vec![],
        });
        m
    }

    #[tokio::test]
    async fn cache_miss_fetches_and_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.json");
        let mock = setup_mock();

        let k = load(&mock, &path).await.unwrap();

        assert_eq!(k.resource_tiles("copper_rocks"), &[(2, 0)]);
        assert!(path.exists()); // gravou o cache
        assert!(mock.calls().contains(&"get_resources".to_string()));
    }

    #[tokio::test]
    async fn cache_hit_same_version_skips_fetch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.json");
        // 1º boot: popula o cache
        load(&setup_mock(), &path).await.unwrap();

        // 2º boot: mesma versão → NÃO deve chamar get_resources/get_maps
        let mock2 = MockDataClient::new();
        mock2.set_version("v1");
        let k = load(&mock2, &path).await.unwrap();

        assert_eq!(k.resource_tiles("copper_rocks"), &[(2, 0)]);
        assert!(!mock2.calls().contains(&"get_resources".to_string()));
        assert!(mock2.calls().contains(&"get_server_version".to_string()));
    }

    #[tokio::test]
    async fn cache_miss_fetches_and_indexes_monsters() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.json");
        let k = load(&setup_mock(), &path).await.unwrap();
        // objetivo do teste: o ciclo busca→cacheia→indexa também cobre monstros.
        assert_eq!(k.monster_tiles("chicken"), &[(4, 4)]);
        assert_eq!(k.monster("chicken").unwrap().hp, 60);
    }

    #[tokio::test]
    async fn cache_miss_fetches_and_caches_items() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.json");
        let mock = setup_mock();
        mock.add_item(crate::world::models::Item { conditions: vec![],  effects: vec![],
            code: "copper_dagger".to_string(), name: "Copper Dagger".to_string(), level: 1,
            type_: "weapon".to_string(), subtype: "dagger".to_string(), craft: None,
        });

        let k = load(&mock, &path).await.unwrap();
        assert!(k.recipe("copper_dagger").is_none()); // craft: None neste item de teste
        assert!(mock.calls().contains(&"get_items".to_string()));

        // 2º boot, mesma versão: não deve rechamar get_items (cache-hit).
        let mock2 = MockDataClient::new();
        mock2.set_version("v1");
        load(&mock2, &path).await.unwrap();
        assert!(!mock2.calls().contains(&"get_items".to_string()));
    }

    #[tokio::test]
    async fn cache_stale_version_refetches() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.json");
        load(&setup_mock(), &path).await.unwrap();

        let mock2 = setup_mock();
        mock2.set_version("v2"); // season nova
        let k = load(&mock2, &path).await.unwrap();

        assert_eq!(k.resource_tiles("copper_rocks"), &[(2, 0)]);
        assert!(mock2.calls().contains(&"get_resources".to_string())); // re-buscou
    }

    #[tokio::test]
    async fn version_check_fails_falls_back_to_cache_when_present() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.json");
        // 1º boot saudável: popula o cache em disco.
        load(&setup_mock(), &path).await.unwrap();

        // 2º boot: get_server_version falha, mas o cache do passo anterior existe.
        let failing = setup_mock();
        failing.fail_version();
        let k = load(&failing, &path).await.unwrap();

        assert_eq!(k.resource_tiles("copper_rocks"), &[(2, 0)]);
        // Não deveria ter tentado buscar dados frescos — usou o cache.
        assert!(!failing.calls().contains(&"get_resources".to_string()));
    }

    #[tokio::test]
    async fn version_check_fails_and_no_cache_propagates_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.json"); // nunca gravado — sem cache algum
        let failing = setup_mock();
        failing.fail_version();

        let res = load(&failing, &path).await;

        assert!(res.is_err());
    }
}
