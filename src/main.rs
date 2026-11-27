use artifactsmmo_bot::brain::profile::{parse_characters, CharacterProfile, CharacterSpec, Role};
use artifactsmmo_bot::client::HttpGameClient;
use artifactsmmo_bot::live_log;
use artifactsmmo_bot::repl;
use artifactsmmo_bot::world::loader;
use artifactsmmo_bot::supervisor::{self, RestartPolicy};
use std::path::Path;
use std::sync::Arc;

const API_BASE_URL: &str = "https://api.artifactsmmo.com";

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();

    // Boot desatendido (`nohup cargo run -- live &`): qualquer falha aqui, antes
    // do primeiro tick do live_loop, precisa cair em logs/live.log — é o único
    // lugar que o operador vai olhar ao voltar depois. Um `.expect()` cru
    // panicaria pro stderr, que pode nem estar redirecionado. Mesmo espírito do
    // tratamento de erro já usado no início do `live_loop` (ver src/repl.rs).
    let token = match std::env::var("ARTIFACTSMMO_TOKEN") {
        Ok(t) => t,
        Err(_) => {
            live_log::log_line("live: erro de boot — variável de ambiente ARTIFACTSMMO_TOKEN não definida");
            std::process::exit(1);
        }
    };
    // Multi-personagem (slice 5): ARTIFACTSMMO_CHARACTERS="Nome:papel,..." tem precedência;
    // sem ela, o ARTIFACTSMMO_CHARACTER único de sempre (papel generalist).
    let specs = match character_specs(
        std::env::var("ARTIFACTSMMO_CHARACTERS").ok().as_deref(),
        std::env::var("ARTIFACTSMMO_CHARACTER").ok().as_deref(),
    ) {
        Ok(v) => v,
        Err(e) => {
            live_log::log_line(&format!("live: erro de boot — {}", e));
            std::process::exit(1);
        }
    };
    // REPL e verify usam o PRIMEIRO (ou único) personagem.
    let character_name = specs[0].name.clone();
    // Especialidade do personagem: tipos de task aceitos (CSV, ordem = preferência).
    // Definida → vale para TODOS os personagens (sobrepõe o perfil do papel; a Task 3 revisa).
    // Ausente → perfil do papel (hoje: só monsters para todos). Inválido → erro de boot logado.
    let task_types = match std::env::var("ARTIFACTSMMO_TASK_TYPES") {
        Ok(csv) => match CharacterProfile::from_csv(&csv) {
            Ok(p) => Some(p),
            Err(e) => {
                live_log::log_line(&format!("live: erro de boot — ARTIFACTSMMO_TASK_TYPES inválido: {}", e));
                std::process::exit(1);
            }
        },
        Err(_) => None,
    };
    let profile_for = move |role: Role| task_types.clone().unwrap_or_else(|| CharacterProfile::for_role(role));
    // Um único cliente HTTP (um pool de conexões, um token) compartilhado por todos os
    // personagens via Arc: as tasks do supervisor precisam de dados 'static, e `&*client`
    // dá o `&HttpGameClient` que o live_loop genérico já aceita — sem mexer nas traits.
    // PERF: Arc = 1 contador atômico por clone (1 por (re)início de personagem); irrelevante.
    let client = Arc::new(HttpGameClient::new(API_BASE_URL, token).with_capture("logs/api-capture.jsonl"));

    // `verify`: checagem de contrato somente-leitura (Slice 1). Roda ANTES de carregar o
    // Knowledge — não depende do cache e não envia nenhuma ação.
    if std::env::args().nth(1).as_deref() == Some("verify") {
        let report = artifactsmmo_bot::verify::run(&client, &character_name).await;
        println!("{report}");
        let _ = std::fs::create_dir_all("logs");
        let _ = std::fs::write("logs/contract-report.txt", &report);
        return;
    }

    // PERF: boot cold path — blocking load once at startup is fine.
    let knowledge = match loader::load(&*client, Path::new("cache/world.json")).await {
        Ok(k) => Arc::new(k),
        Err(e) => {
            live_log::log_line(&format!("live: erro de boot — falha ao carregar world knowledge: {}", e));
            std::process::exit(1);
        }
    };

    let args: Vec<String> = std::env::args().collect();
    match parse_boot_mode(&args) {
        BootMode::Live { max_ticks } => {
            // Uma task por personagem sob o supervisor (reinício com backoff, desiste após o
            // teto/hora). O future do live_loop é Send com o cliente concreto (HttpGameClient):
            // as traits usam `async fn` sem bound de Send, mas o auto-trait é checado no tipo
            // concreto — então `tokio::spawn` no runtime multi-thread compila sem LocalSet.
            let run_one = move |spec: CharacterSpec| {
                let (client, knowledge) = (client.clone(), knowledge.clone());
                let profile = profile_for(spec.role);
                async move { repl::live_loop(&*client, &spec.name, &knowledge, &profile, max_ticks).await }
            };
            supervisor::supervise(specs, run_one, RestartPolicy::default()).await;
        }
        BootMode::Interactive => {
            let profile = profile_for(specs[0].role);
            repl::run(&*client, &character_name, &knowledge, &profile).await;
        }
    }
}

// Lista de personagens do boot: ARTIFACTSMMO_CHARACTERS (CSV) tem precedência; senão o
// ARTIFACTSMMO_CHARACTER único (generalist). Nenhuma das duas → erro pronto para o log.
fn character_specs(multi: Option<&str>, single: Option<&str>) -> Result<Vec<CharacterSpec>, String> {
    match (multi, single) {
        (Some(csv), _) => parse_characters(csv).map_err(|e| format!("ARTIFACTSMMO_CHARACTERS inválido: {}", e)),
        (None, Some(name)) => Ok(vec![CharacterSpec { name: name.to_string(), role: Role::Generalist }]),
        (None, None) => Err("variável de ambiente ARTIFACTSMMO_CHARACTERS ou ARTIFACTSMMO_CHARACTER não definida".to_string()),
    }
}

#[derive(Debug, PartialEq)]
enum BootMode {
    Interactive,
    Live { max_ticks: Option<usize> },
}

fn parse_boot_mode(args: &[String]) -> BootMode {
    match args.get(1).map(String::as_str) {
        Some("live") => {
            let max_ticks = args.get(2).and_then(|s| s.parse::<usize>().ok());
            BootMode::Live { max_ticks }
        }
        _ => BootMode::Interactive,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_env_takes_precedence_over_single_character() {
        let v = character_specs(Some("Aaa:miner,Bbb"), Some("Solo")).unwrap();
        assert_eq!(v.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["Aaa", "Bbb"]);
        assert_eq!(v[0].role, Role::Miner);
    }

    #[test]
    fn single_character_fallback_is_generalist() {
        // Nome cru, sem validação de formato: mantém exatamente o comportamento de antes.
        let v = character_specs(None, Some("Solo")).unwrap();
        assert_eq!(v, vec![CharacterSpec { name: "Solo".to_string(), role: Role::Generalist }]);
    }

    #[test]
    fn missing_or_invalid_character_env_is_a_boot_error() {
        assert!(character_specs(None, None).is_err());
        assert!(character_specs(Some("Aaa,Aaa"), Some("Solo")).unwrap_err().contains("ARTIFACTSMMO_CHARACTERS"));
    }

    #[test]
    fn no_args_is_interactive() {
        assert_eq!(parse_boot_mode(&["prog".to_string()]), BootMode::Interactive);
    }

    #[test]
    fn unknown_first_arg_is_interactive() {
        assert_eq!(
            parse_boot_mode(&["prog".to_string(), "bogus".to_string()]),
            BootMode::Interactive
        );
    }

    #[test]
    fn live_without_count() {
        assert_eq!(
            parse_boot_mode(&["prog".to_string(), "live".to_string()]),
            BootMode::Live { max_ticks: None }
        );
    }

    #[test]
    fn live_with_count() {
        assert_eq!(
            parse_boot_mode(&["prog".to_string(), "live".to_string(), "50".to_string()]),
            BootMode::Live { max_ticks: Some(50) }
        );
    }

    #[test]
    fn live_with_non_numeric_count_ignores_the_count() {
        // Espelha o REPL: um valor não-numérico não é erro de parse aqui (não há
        // onde reportar um erro num boot não-interativo) — cai em None, mesmo
        // efeito de "live" sozinho.
        assert_eq!(
            parse_boot_mode(&["prog".to_string(), "live".to_string(), "abc".to_string()]),
            BootMode::Live { max_ticks: None }
        );
    }
}