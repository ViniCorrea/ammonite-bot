use artifactsmmo_bot::brain::profile::CharacterProfile;
use artifactsmmo_bot::client::HttpGameClient;
use artifactsmmo_bot::live_log;
use artifactsmmo_bot::repl;
use artifactsmmo_bot::world::loader;
use std::path::Path;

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
    let character_name = match std::env::var("ARTIFACTSMMO_CHARACTER") {
        Ok(c) => c,
        Err(_) => {
            live_log::log_line("live: erro de boot — variável de ambiente ARTIFACTSMMO_CHARACTER não definida");
            std::process::exit(1);
        }
    };
    // Especialidade do personagem: tipos de task aceitos (CSV, ordem = preferência).
    // Ausente → só monsters (comportamento atual). Inválido → erro de boot logado.
    let profile = match std::env::var("ARTIFACTSMMO_TASK_TYPES") {
        Ok(csv) => match CharacterProfile::from_csv(&csv) {
            Ok(p) => p,
            Err(e) => {
                live_log::log_line(&format!("live: erro de boot — ARTIFACTSMMO_TASK_TYPES inválido: {}", e));
                std::process::exit(1);
            }
        },
        Err(_) => CharacterProfile::default(),
    };
    let client = HttpGameClient::new(API_BASE_URL, token).with_capture("logs/api-capture.jsonl");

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
    let knowledge = match loader::load(&client, Path::new("cache/world.json")).await {
        Ok(k) => k,
        Err(e) => {
            live_log::log_line(&format!("live: erro de boot — falha ao carregar world knowledge: {}", e));
            std::process::exit(1);
        }
    };

    let args: Vec<String> = std::env::args().collect();
    match parse_boot_mode(&args) {
        BootMode::Live { max_ticks } => {
            repl::live_loop(&client, &character_name, &knowledge, &profile, max_ticks).await;
        }
        BootMode::Interactive => {
            repl::run(&client, &character_name, &knowledge, &profile).await;
        }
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