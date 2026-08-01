use artifactsmmo_bot::client::HttpGameClient;
use artifactsmmo_bot::repl;
use artifactsmmo_bot::world::loader;
use std::path::Path;

const API_BASE_URL: &str = "https://api.artifactsmmo.com";

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();
    let token = std::env::var("ARTIFACTSMMO_TOKEN").expect("ARTIFACTSMMO_TOKEN environment variable not set");
    let character_name = std::env::var("ARTIFACTSMMO_CHARACTER").expect("ARTIFACTSMMO_CHARACTER environment variable not set");
    let client = HttpGameClient::new(API_BASE_URL, token);

    // PERF: boot cold path — blocking load once at startup is fine.
    let knowledge = loader::load(&client, Path::new("cache/world.json"))
        .await
        .expect("failed to load world knowledge");

    let args: Vec<String> = std::env::args().collect();
    match parse_boot_mode(&args) {
        BootMode::Live { max_ticks } => {
            repl::live_loop(&client, &character_name, &knowledge, max_ticks).await;
        }
        BootMode::Interactive => {
            repl::run(&client, &character_name, &knowledge).await;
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