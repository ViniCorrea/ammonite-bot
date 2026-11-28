use artifactsmmo_bot::brain::profile::{parse_characters, CharacterProfile, CharacterSpec, Role};
use artifactsmmo_bot::client::{HttpGameClient, RateBudget};
use artifactsmmo_bot::live_log;
use artifactsmmo_bot::repl;
use artifactsmmo_bot::world::loader;
use artifactsmmo_bot::supervisor::{self, RestartPolicy};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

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
    let args: Vec<String> = std::env::args().collect();
    let boot_mode = parse_boot_mode(&args);
    let is_verify = args.get(1).map(String::as_str) == Some("verify");
    if matches!(boot_mode, BootMode::Live { .. }) {
        // Trava provisória (até a revisão da Task 6): checada ANTES de qualquer rede.
        let allow_unsafe = std::env::var("ARTIFACTSMMO_ALLOW_UNSAFE_MULTI").as_deref() == Ok("1");
        if let Err(e) = check_multi_allowed(&specs, allow_unsafe) {
            live_log::log_line(&format!("live: erro de boot — {}", e));
            std::process::exit(1);
        }
    } else if let Some(n) = ignored_extra_notice(&specs, if is_verify { "verify" } else { "REPL" }) {
        live_log::log_line(&n);
    }
    // REPL e verify usam o PRIMEIRO (ou único) personagem.
    let character_name = specs[0].name.clone();
    // Especialidade do personagem: tipos de task aceitos (CSV, ordem = preferência). Só no modo
    // de UM personagem (ARTIFACTSMMO_CHARACTER): definida → sobrepõe o perfil (comportamento de
    // sempre); inválida → erro de boot logado. No modo multi-personagem cada um usa o perfil do
    // SEU papel e a variável é ignorada (aviso de uma linha). Ver task_types_override.
    let multi_mode = is_multi_mode(std::env::var("ARTIFACTSMMO_CHARACTERS").ok().as_deref());
    let task_types = match task_types_override(multi_mode, std::env::var("ARTIFACTSMMO_TASK_TYPES").ok().as_deref()) {
        Ok((p, notice)) => {
            if let Some(n) = notice { live_log::log_line(&n); }
            p
        }
        Err(e) => {
            live_log::log_line(&format!("live: erro de boot — {}", e));
            std::process::exit(1);
        }
    };
    let profile_for = move |role: Role| task_types.clone().unwrap_or_else(|| CharacterProfile::for_role(role));
    // Um único cliente HTTP (um pool de conexões, um token) compartilhado por todos os
    // personagens via Arc: as tasks do supervisor precisam de dados 'static, e `&*client`
    // dá o `&HttpGameClient` que o live_loop genérico já aceita — sem mexer nas traits.
    // PERF: Arc = 1 contador atômico por clone (1 por (re)início de personagem); irrelevante.
    // Estado de CONTA (banco, ordens do GE, snapshot do mercado, teto diário, reserva): criado
    // 1x por processo, FORA da closure reiniciável do supervisor — um reinício continua o mesmo
    // teto, e todos os personagens dividem o mesmo estado (ver brain::account).
    let account = artifactsmmo_bot::brain::account::AccountHandle::new();
    // Orçamento de taxa do PROCESSO: os limites da API são por IP, então UM RateBudget para todos
    // os personagens (e para o boot/refresh do mercado), preso ao cliente compartilhado.
    let budget = Arc::new(RateBudget::new());
    let client = Arc::new(HttpGameClient::new(API_BASE_URL, token).with_capture("logs/api-capture.jsonl").with_limiter(budget));

    // `verify`: checagem de contrato somente-leitura (Slice 1). Roda ANTES de carregar o
    // Knowledge — não depende do cache e não envia nenhuma ação.
    if is_verify {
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

    match boot_mode {
        BootMode::Live { max_ticks } => {
            // Folga de taxa no início (best-effort): só observabilidade — falha vira 1 linha de log.
            match client.get_raw_data("my/rates").await {
                Ok(v) => live_log::log_line(&format!("live: taxas da API (GET /my/rates): {}", rates_summary(&v))),
                Err(e) => live_log::log_line(&format!("live: GET /my/rates falhou (segue sem) — {}", e)),
            }
            // Uma task por personagem sob o supervisor (reinício com backoff, desiste após o
            // teto/hora). O future do live_loop é Send com o cliente concreto (HttpGameClient):
            // as traits usam `async fn` sem bound de Send, mas o auto-trait é checado no tipo
            // concreto — então `tokio::spawn` no runtime multi-thread compila sem LocalSet.
            // Parada limpa: SIGINT/SIGTERM ligam a flag; cada loop sai no próximo limite de tick
            // (o passo em voo — inclusive compra/venda — completa e é lançado no livro), o
            // supervisor para de reiniciar e `main` retorna (código 0).
            let stop = Arc::new(AtomicBool::new(false));
            tokio::spawn(watch_signals(stop.clone()));
            let account_for_give_up = account.clone();
            let account_for_report = account.clone();
            let stop_for_loops = stop.clone();
            let run_one = move |spec: CharacterSpec| {
                let (client, knowledge, account, stop) = (client.clone(), knowledge.clone(), account.clone(), stop_for_loops.clone());
                let profile = profile_for(spec.role);
                async move { repl::live_loop_until(&*client, &spec.name, &knowledge, &profile, max_ticks, &account, &stop).await }
            };
            // Personagem parado (dormindo pelo teto de reinícios ou de vez — não existe): o que ele
            // deixou reservado em voo sai da riqueza prometida da conta (o custo fica no teto) e o
            // quadro solta os claims/pedidos dele — sem ouro fantasma nem pedido travando os outros.
            let forget = move |name: String| {
                let account = account_for_give_up.clone();
                async move {
                    let lost = account.with(|a| a.forget_character(&name)).await;
                    if lost > 0 {
                        live_log::log_line_for(&name, &format!("economia: reserva de {lost} ouro largada (personagem parado; fica no gasto do dia)"));
                    }
                }
            };
            // Relatório da frota (review final, I1): 1 linha a cada 30 min com o estado de cada
            // personagem (rodando / dormindo / parado de vez) e o último tick dele.
            let report = move |states: Vec<(String, supervisor::CharState)>| {
                let account = account_for_report.clone();
                async move {
                    let ticks = account.with(|a| a.last_ticks()).await;
                    live_log::log_line(&supervisor::fleet_line(&states, &ticks));
                }
            };
            supervisor::supervise_fleet(specs, run_one, RestartPolicy::default(), forget, stop.clone(), report).await;
            if stop.load(Ordering::SeqCst) {
                live_log::log_line("live: parada limpa concluída — todos os personagens pararam no limite do tick; saindo");
            }
        }
        BootMode::Interactive => {
            let profile = profile_for(specs[0].role);
            repl::run(&*client, &character_name, &knowledge, &profile).await;
        }
    }
}

// Espera o próximo SIGINT (Ctrl-C) ou SIGTERM (`kill <pid>`). Devolve o nome do sinal. Sem
// conseguir instalar o handler de SIGTERM (raro), fica só no Ctrl-C — e diz no log.
async fn next_signal() -> &'static str {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => tokio::select! {
                _ = tokio::signal::ctrl_c() => "SIGINT",
                _ = term.recv() => "SIGTERM",
            },
            Err(e) => {
                live_log::log_line(&format!("live: sem handler de SIGTERM ({e}) — só Ctrl-C para a parada limpa"));
                let _ = tokio::signal::ctrl_c().await;
                "SIGINT"
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        "Ctrl-C"
    }
}

// 1º sinal: liga a flag (parada limpa). 2º sinal: o operador insiste — sai na hora (130), sabendo
// que um passo em voo pode ficar sem lançamento no livro (mesmo efeito de um kill -9 de antes).
async fn watch_signals(stop: Arc<AtomicBool>) {
    let first = next_signal().await;
    stop.store(true, Ordering::SeqCst);
    live_log::log_line(&format!("live: {first} recebido — parada limpa: cada personagem termina o passo em curso; outro sinal força a saída"));
    let second = next_signal().await;
    live_log::log_line(&format!("live: {second} de novo — saída forçada sem esperar os passos em curso"));
    std::process::exit(130);
}

// Resumo de uma linha do `GET /my/rates`. O formato exato não é contrato nosso: uma lista vira um
// item compacto por janela (separados por " | "), qualquer outra coisa o JSON compacto. Teto de
// 1000 caracteres para uma resposta inesperada não inundar o log.
// PERF: serializa o Value de novo só para logar — 1x por boot.
fn rates_summary(v: &serde_json::Value) -> String {
    let s = match v {
        serde_json::Value::Array(items) => items.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(" | "),
        other => other.to_string(),
    };
    if s.chars().count() > 1000 { format!("{}…", s.chars().take(1000).collect::<String>()) } else { s }
}

// Lista de personagens do boot: ARTIFACTSMMO_CHARACTERS (CSV) tem precedência; senão o
// ARTIFACTSMMO_CHARACTER único (generalist). Nenhuma das duas → erro pronto para o log.
fn character_specs(multi: Option<&str>, single: Option<&str>) -> Result<Vec<CharacterSpec>, String> {
    match (multi, single) {
        // Vazia/só espaços = não definida (cai no ARTIFACTSMMO_CHARACTER).
        (Some(csv), _) if !csv.trim().is_empty() => parse_characters(csv).map_err(|e| format!("ARTIFACTSMMO_CHARACTERS inválido: {}", e)),
        (_, Some(name)) => Ok(vec![CharacterSpec { name: name.to_string(), role: Role::Generalist }]),
        (_, None) => Err("variável de ambiente ARTIFACTSMMO_CHARACTERS ou ARTIFACTSMMO_CHARACTER não definida".to_string()),
    }
}

// Trava PROVISÓRIA do modo live com mais de 1 personagem. Desde a Task 2 o estado de conta é
// compartilhado (teto e reserva atômicos, banco único), mas a trava só sai na Task 6, depois da
// revisão e da subida ao vivo controlada. `ARTIFACTSMMO_ALLOW_UNSAFE_MULTI=1` libera — SÓ para
// teste manual consciente (os testes do supervisor não passam por aqui). A mensagem cita a
// Task 2 (o teste de boot a confere); o motivo hoje é a revisão pendente.
fn check_multi_allowed(specs: &[CharacterSpec], allow_unsafe: bool) -> Result<(), String> {
    if specs.len() > 1 && !allow_unsafe {
        return Err("multi-personagem desligado até o estado de conta compartilhado (Task 2): configure apenas 1 personagem".to_string());
    }
    Ok(())
}

// Modo multi-personagem = ARTIFACTSMMO_CHARACTERS definida e não vazia (mesma regra de
// character_specs: vazia/só espaços cai no ARTIFACTSMMO_CHARACTER único).
fn is_multi_mode(multi: Option<&str>) -> bool {
    multi.is_some_and(|csv| !csv.trim().is_empty())
}

// ARTIFACTSMMO_TASK_TYPES → (perfil que sobrepõe o do papel, aviso a logar). Multi-personagem:
// ignorada (cada personagem usa o perfil do papel) com um aviso — nem é validada, para um valor
// antigo no .env não derrubar o boot. Um personagem: o comportamento de sempre (sobrepõe;
// inválida → Err pronto para o log de boot).
fn task_types_override(multi_mode: bool, env: Option<&str>) -> Result<(Option<CharacterProfile>, Option<String>), String> {
    match (multi_mode, env) {
        (_, None) => Ok((None, None)),
        (true, Some(_)) => Ok((None, Some(
            "live: ARTIFACTSMMO_TASK_TYPES ignorada no modo multi-personagem — cada personagem usa os tipos de task do seu papel".to_string(),
        ))),
        (false, Some(csv)) => CharacterProfile::from_csv(csv)
            .map(|p| (Some(p), None))
            .map_err(|e| format!("ARTIFACTSMMO_TASK_TYPES inválido: {}", e)),
    }
}

// REPL e verify só usam o 1º personagem: avisa (uma linha) quais foram ignorados.
fn ignored_extra_notice(specs: &[CharacterSpec], mode: &str) -> Option<String> {
    if specs.len() <= 1 {
        return None;
    }
    let rest: Vec<&str> = specs[1..].iter().map(|s| s.name.as_str()).collect();
    Some(format!("{}: usando só o personagem {}; ignorados: {}", mode, specs[0].name, rest.join(", ")))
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

    fn specs(csv: &str) -> Vec<CharacterSpec> { parse_characters(csv).unwrap() }

    #[test]
    fn multi_character_live_is_refused_without_the_unsafe_flag() {
        assert!(check_multi_allowed(&specs("Solo"), false).is_ok());
        let err = check_multi_allowed(&specs("Aaa,Bbb"), false).unwrap_err();
        assert!(err.contains("multi-personagem desligado"), "{err}");
        assert!(err.contains("Task 2"), "{err}");
        assert!(check_multi_allowed(&specs("Aaa,Bbb"), true).is_ok(), "ARTIFACTSMMO_ALLOW_UNSAFE_MULTI=1 libera");
    }

    #[test]
    fn blank_characters_env_falls_back_to_single_character() {
        let v = character_specs(Some("  "), Some("Solo")).unwrap();
        assert_eq!(v, vec![CharacterSpec { name: "Solo".to_string(), role: Role::Generalist }]);
        assert!(character_specs(Some(""), None).is_err(), "vazia sem fallback = nenhuma definida");
    }

    #[test]
    fn repl_and_verify_announce_ignored_extra_characters() {
        assert_eq!(ignored_extra_notice(&specs("Solo"), "REPL"), None);
        let n = ignored_extra_notice(&specs("Aaa,Bbb,Ccc"), "verify").unwrap();
        assert!(n.contains("verify") && n.contains("Aaa") && n.contains("Bbb, Ccc"), "{n}");
    }

    #[test]
    fn missing_or_invalid_character_env_is_a_boot_error() {
        assert!(character_specs(None, None).is_err());
        assert!(character_specs(Some("Aaa,Aaa"), Some("Solo")).unwrap_err().contains("ARTIFACTSMMO_CHARACTERS"));
    }

    #[test]
    fn env_task_types_ignored_in_multi_character_mode() {
        use artifactsmmo_bot::models::TaskKind;
        assert!(is_multi_mode(Some("Aaa:miner")) && !is_multi_mode(Some("  ")) && !is_multi_mode(None));
        // Multi: ignorada (mesmo inválida) com aviso; cada personagem fica com o perfil do papel.
        let (p, notice) = task_types_override(true, Some("items")).unwrap();
        assert_eq!(p, None);
        let n = notice.expect("aviso de uma linha");
        assert!(n.contains("ARTIFACTSMMO_TASK_TYPES") && n.contains("ignorad"), "{n}");
        assert!(!n.contains('\n'));
        assert_eq!(task_types_override(true, Some("bogus")).unwrap().0, None);
        assert_eq!(task_types_override(true, None).unwrap(), (None, None));
        // Um personagem: comportamento de sempre (sobrepõe; inválida = erro de boot).
        let (p, notice) = task_types_override(false, Some("items,monsters")).unwrap();
        assert_eq!(p.unwrap().task_kinds(), &[TaskKind::Items, TaskKind::Monsters]);
        assert_eq!(notice, None);
        assert!(task_types_override(false, Some("bogus")).unwrap_err().contains("ARTIFACTSMMO_TASK_TYPES"));
        assert_eq!(task_types_override(false, None).unwrap(), (None, None));
    }

    #[test]
    fn rates_summary_is_one_line_and_bounded() {
        let v = serde_json::json!([{ "type": "action", "remaining": 99 }, { "type": "data", "remaining": 190 }]);
        let s = rates_summary(&v);
        assert!(s.contains("action") && s.contains("data") && s.contains(" | "), "{s}");
        assert!(!s.contains('\n'));
        assert_eq!(rates_summary(&serde_json::json!({ "a": 1 })), r#"{"a":1}"#);
        let big = serde_json::Value::String("x".repeat(5000));
        assert!(rates_summary(&big).chars().count() <= 1001);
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