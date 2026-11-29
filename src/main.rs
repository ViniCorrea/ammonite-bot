use artifactsmmo_bot::brain::profile::{parse_characters, CharacterProfile, CharacterSpec, Role};
use artifactsmmo_bot::brain::account::AccountHandle;
use artifactsmmo_bot::brain::control::CONTROL_PATH;
use artifactsmmo_bot::client::{Bucket, HttpGameClient, RateBudget};
use artifactsmmo_bot::live_log;
use artifactsmmo_bot::repl;
use artifactsmmo_bot::server::{self, ServerConfig};
use artifactsmmo_bot::telemetry::Telemetry;
use artifactsmmo_bot::world::knowledge::Knowledge;
use artifactsmmo_bot::world::loader;
use artifactsmmo_bot::supervisor::{self, RestartPolicy};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use protocol::RateView;
use tokio::task::JoinHandle;

const API_BASE_URL: &str = "https://api.artifactsmmo.com";
/// Ritmo da amostra de uso do limitador publicada na UI.
const RATE_SAMPLE_EVERY: Duration = Duration::from_secs(5);

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();

    // Boot desatendido (`nohup cargo run -- live &`): qualquer falha aqui, antes
    // do primeiro tick do live_loop, precisa cair em logs/live.log — é o único
    // lugar que o operador vai olhar ao voltar depois. Um `.expect()` cru
    // panicaria pro stderr, que pode nem estar redirecionado. Mesmo espírito do
    // tratamento de erro já usado no início do `live_loop` (ver src/repl.rs).
    let args: Vec<String> = std::env::args().collect();
    let boot_mode = match parse_boot_mode(&args) {
        Ok(m) => m,
        Err(e) => {
            live_log::log_line(&format!("live: erro de boot — {e}"));
            std::process::exit(1);
        }
    };
    let token = match std::env::var("ARTIFACTSMMO_TOKEN") {
        Ok(t) => t,
        Err(_) => {
            live_log::log_line("live: erro de boot — variável de ambiente ARTIFACTSMMO_TOKEN não definida");
            std::process::exit(1);
        }
    };
    // `plan`: relatório somente-leitura (só GETs) — antes da lista de personagens (usa todos os
    // da conta) e sem escrever em logs/. Limitador próprio: o IP é dividido com o bot rodando.
    if boot_mode == BootMode::Plan {
        let client = HttpGameClient::new(API_BASE_URL, token).with_limiter(Arc::new(RateBudget::new()));
        if let Err(e) = run_plan(&client).await {
            eprintln!("plan: {e}");
            std::process::exit(1);
        }
        return;
    }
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
    let is_verify = args.get(1).map(String::as_str) == Some("verify");
    // `live` roda TODOS os personagens (estado de conta compartilhado e revisado — a trava
    // provisória ARTIFACTSMMO_ALLOW_UNSAFE_MULTI saiu na review final da slice 5); REPL e verify
    // avisam que usam só o primeiro.
    if !matches!(boot_mode, BootMode::Live { .. })
        && let Some(n) = ignored_extra_notice(&specs, if is_verify { "verify" } else { "REPL" })
    {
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
    // Orçamento de taxa do PROCESSO: os limites da API são por IP, então UM RateBudget para todos
    // os personagens (e para o boot/refresh do mercado), preso ao cliente compartilhado.
    let budget = Arc::new(RateBudget::new());
    let client = Arc::new(HttpGameClient::new(API_BASE_URL, token).with_capture("logs/api-capture.jsonl").with_limiter(budget.clone()));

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
            // UI (opcional): qualquer falha aqui só desliga a interface; o bot segue igual.
            // Estado de CONTA (banco, ordens do GE, snapshot do mercado, teto diário, reserva,
            // controle do operador): criado 1x por processo, FORA da closure reiniciável do
            // supervisor — um reinício continua o mesmo teto, e todos os personagens dividem o
            // mesmo estado (ver brain::account). Nasce ANTES do servidor, que o comanda; o
            // control.json é carregado com ou sem UI (uma pausa persistida vale sempre).
            let ui_addr = ui_addr(&args, std::env::var("ARTIFACTSMMO_UI_ADDR").ok().as_deref());
            let (account, ui) = start_account_and_ui(ui_addr.as_deref(), &specs, &knowledge, Path::new(CONTROL_PATH)).await;
            let telemetry = account.telemetry().clone();
            // Tasks da UI, abortadas quando a frota termina.
            let ui_tasks = ui.map(|ui| {
                let sink = ui.telemetry.clone();
                live_log::set_sink(move |character, line| sink.log(character, line));
                let sampler = tokio::spawn(sample_rates(ui.telemetry, budget.clone()));
                live_log::log_line(&format!("ui: ouvindo em {}", ui.addr));
                [ui.server, sampler]
            });
            // Folga de taxa no início (best-effort): só observabilidade — falha vira 1 linha de log.
            match client.get_raw_data("my/rates").await {
                Ok(v) => live_log::log_line(&format!("live: taxas da API (GET /my/rates): {}", rates_summary(&v))),
                Err(e) => live_log::log_line(&format!("live: GET /my/rates falhou (segue sem) — {}", e)),
            }
            // Só com UI há quem mande comandos para um personagem que nasceu pausado.
            if telemetry.is_enabled() {
                let names: Vec<String> = specs.iter().map(|s| s.name.clone()).collect();
                account.seed_paused(&*client, &knowledge, &names).await;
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
            let account_for_pause = account.clone();
            let pause_notify = account.pause_notify();
            let account_for_release = account.clone();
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
            // Pausa cooperativa: o supervisor consulta a MESMA conta que o live_loop; sem isto um
            // `RunEnd::Paused` reiniciaria o personagem em laço.
            let is_paused = move |name: String| {
                let account = account_for_pause.clone();
                async move { account.is_paused(&name).await }
            };
            // Pausa que pega o personagem dormindo (ou já no boot) não passa pelo live_loop: o
            // supervisor libera o quadro (idempotente; pin e chars_seen ficam).
            let on_pause = move |name: String| {
                let account = account_for_release.clone();
                async move { account.release_for_pause(&name).await }
            };
            supervisor::supervise_fleet_controlled(specs, run_one, RestartPolicy::default(), forget, stop.clone(), report, telemetry, is_paused, pause_notify, on_pause).await;
            for task in ui_tasks.into_iter().flatten() {
                task.abort();
            }
            if stop.load(Ordering::SeqCst) {
                live_log::log_line("live: parada limpa concluída — todos os personagens pararam no limite do tick; saindo");
            }
        }
        BootMode::Plan => unreachable!("tratado antes do boot dos personagens"),
        BootMode::Interactive => {
            let profile = profile_for(specs[0].role);
            repl::run(&*client, &character_name, &knowledge, &profile).await;
        }
    }
}

/// `--ui`, `--ui=IP:porta` ou ARTIFACTSMMO_UI_ADDR (flag vence). None = UI desligada. Só IP
/// literal: nome de host (`localhost:7878`) não é resolvido e desliga a UI no `start_ui`.
fn ui_addr(args: &[String], env: Option<&str>) -> Option<String> {
    args.iter()
        .skip(1)
        .find_map(|a| if a == "--ui" { Some(server::DEFAULT_ADDR) } else { a.strip_prefix("--ui=") })
        .or_else(|| env.map(str::trim).filter(|v| !v.is_empty()))
        .map(str::to_string)
}

struct Ui {
    telemetry: Telemetry,
    addr: std::net::SocketAddr,
    server: JoinHandle<()>,
}

// Conta com a telemetria dada e o controle do operador já carregado de `control_path`.
async fn boot_account(telemetry: Telemetry, control_path: &Path) -> AccountHandle {
    let account = AccountHandle::with_telemetry(telemetry);
    account.load_control(control_path.to_path_buf()).await;
    account
}

// Cria a conta e, com `addr`, sobe a UI ligada a ela. O controle é carregado ANTES do servidor
// aceitar conexões, para um comando nunca ser sobrescrito pela carga. UI que falha = conta sem
// telemetria (refeita, para não publicar num barramento que ninguém lê).
async fn start_account_and_ui(
    addr: Option<&str>,
    specs: &[CharacterSpec],
    knowledge: &Arc<Knowledge>,
    control_path: &Path,
) -> (AccountHandle, Option<Ui>) {
    if let Some(addr) = addr {
        match start_ui(addr, specs, knowledge, control_path).await {
            Ok((account, ui)) => return (account, Some(ui)),
            Err(e) => live_log::log_line(&format!("ui: desligada — {e}")),
        }
    }
    (boot_account(Telemetry::disabled(), control_path).await, None)
}

// Resolve a configuração (token e origens extras vêm do ambiente), cria a telemetria e a conta e
// sobe o servidor. O Err é o motivo para o log; nenhuma mensagem carrega o token.
async fn start_ui(
    addr: &str,
    specs: &[CharacterSpec],
    knowledge: &Arc<Knowledge>,
    control_path: &Path,
) -> Result<(AccountHandle, Ui), String> {
    let origins = std::env::var("ARTIFACTSMMO_UI_ORIGINS")
        .map(|csv| csv.split(',').map(str::to_string).collect())
        .unwrap_or_default();
    let config = ServerConfig::new(addr, std::env::var("ARTIFACTSMMO_UI_TOKEN").ok(), origins)?;
    let characters: Vec<(String, String)> = specs.iter().map(|s| (s.name.clone(), s.role.as_str().to_string())).collect();
    let telemetry = Telemetry::enabled(&characters);
    let account = boot_account(telemetry.clone(), control_path).await;
    let control = Some((account.clone(), knowledge.clone()));
    let (addr, server) = server::start(telemetry.clone(), config, control).await?;
    Ok((account, Ui { telemetry, addr, server }))
}

// Uso das janelas de 1 h do limitador (os baldes que têm janela horária: ação e dados).
// PERF: aloca um Vec e duas Strings por amostra; a cada 5 s é irrelevante, e a telemetria já
// descarta amostra igual à anterior.
fn rate_views(budget: &RateBudget) -> Vec<RateView> {
    [Bucket::Action, Bucket::Data]
        .into_iter()
        .filter_map(|b| {
            let (used, limit) = budget.hourly_used(b)?;
            Some(RateView { bucket: b.id().to_string(), used: used as u32, limit: limit as u32 })
        })
        .collect()
}

// O 1º tick do interval é imediato: a UI já nasce com os números. Roda até ser abortada.
async fn sample_rates(telemetry: Telemetry, budget: Arc<RateBudget>) {
    let mut every = tokio::time::interval(RATE_SAMPLE_EVERY);
    loop {
        every.tick().await;
        telemetry.rate(rate_views(&budget));
    }
}

// Carrega o mundo (cache de disco, mesma regra do boot normal) e imprime o relatório.
async fn run_plan(client: &HttpGameClient) -> Result<(), artifactsmmo_bot::client::GameError> {
    let knowledge = loader::load(client, Path::new("cache/world.json")).await?;
    print!("{}", artifactsmmo_bot::plan_report::run(client, &knowledge).await?);
    Ok(())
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
    /// Relatório somente-leitura do planejador de conquistas.
    Plan,
}

/// Primeira porta que não exige privilégio: um número a partir daqui logo depois de `--ui` é
/// lido como porta (ambíguo), não como contagem de ticks.
const FIRST_UNPRIVILEGED_PORT: usize = 1024;

const LIVE_USAGE: &str = "uso: live [ticks] [--ui | --ui=IP:porta]";

// Err = linha pronta para o log de boot. Depois de `live` só valem uma contagem de ticks e
// `--ui`/`--ui=…`, em qualquer ordem; o resto é erro, nunca ignorado em silêncio (antes
// `--ui 9000` virava max_ticks=9000 na porta padrão e `--ui 127.0.0.1:9000` perdia o endereço).
// O valor de `--ui=` não é validado aqui: endereço ruim só desliga a UI (ver start_ui).
fn parse_boot_mode(args: &[String]) -> Result<BootMode, String> {
    match args.get(1).map(String::as_str) {
        Some("plan") => Ok(BootMode::Plan),
        Some("live") => {
            let mut max_ticks = None;
            let mut after_bare_ui = false;
            for a in args.iter().skip(2) {
                let follows_ui = std::mem::take(&mut after_bare_ui);
                if a == "--ui" {
                    after_bare_ui = true;
                } else if a.starts_with("--ui=") {
                    // tratado em ui_addr
                } else if follows_ui && (a.parse::<std::net::SocketAddr>().is_ok()
                    || a.parse::<usize>().is_ok_and(|n| n >= FIRST_UNPRIVILEGED_PORT))
                {
                    return Err(format!(
                        "`--ui {a}` é ambíguo (porta/endereço ou ticks?) — use --ui=IP:porta para o endereço, ou ponha os ticks antes de --ui ({LIVE_USAGE})"
                    ));
                } else if let (Ok(n), None) = (a.parse::<usize>(), max_ticks) {
                    max_ticks = Some(n);
                } else {
                    return Err(format!("argumento desconhecido depois de live: `{a}` ({LIVE_USAGE})"));
                }
            }
            Ok(BootMode::Live { max_ticks })
        }
        _ => Ok(BootMode::Interactive),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }

    // Os testes do binário linkam a lib SEM `cfg(test)`: o log iria para o logs/live.log real
    // (o que o operador lê com o bot rodando). Todo teste que pode logar chama isto antes: o
    // arquivo vai para um diretório temporário do processo de teste.
    fn quiet_logs() -> std::path::PathBuf {
        static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        let dir = DIR.get_or_init(|| tempfile::tempdir().unwrap().keep());
        let path = dir.join("live.log");
        live_log::set_log_file(path.clone());
        path
    }

    #[test]
    fn bin_tests_log_to_a_temp_file_not_the_real_log() {
        let path = quiet_logs();
        let mark = format!("MARCA-BIN-{}", std::process::id());
        live_log::log_line(&mark);
        assert!(std::fs::read_to_string(&path).unwrap().contains(&mark));
        let real = std::fs::read_to_string("logs/live.log").unwrap_or_default();
        assert!(!real.contains(&mark), "não pode escrever no log real");
    }

    #[test]
    fn ui_is_off_without_flag_or_env() {
        assert_eq!(ui_addr(&args(&["prog", "live"]), None), None);
        assert_eq!(ui_addr(&args(&["prog", "live", "50"]), Some("  ")), None);
    }

    #[test]
    fn ui_flag_and_env_resolve_the_address() {
        let default = Some(server::DEFAULT_ADDR.to_string());
        assert_eq!(ui_addr(&args(&["prog", "live", "--ui"]), None), default);
        assert_eq!(ui_addr(&args(&["prog", "live"]), Some(" 127.0.0.1:9000 ")), Some("127.0.0.1:9000".to_string()));
        assert_eq!(ui_addr(&args(&["prog", "live", "--ui=0.0.0.0:9"]), Some("127.0.0.1:1")), Some("0.0.0.0:9".to_string()));
        assert_eq!(ui_addr(&args(&["prog", "live", "--ui"]), Some("127.0.0.1:1")), default, "flag sem valor também vence a env");
    }

    #[test]
    fn max_ticks_survives_the_ui_flag_in_any_order() {
        for v in [["prog", "live", "--ui", "50"], ["prog", "live", "50", "--ui"]] {
            assert_eq!(parse_boot_mode(&args(&v)), Ok(BootMode::Live { max_ticks: Some(50) }), "{v:?}");
        }
        assert_eq!(parse_boot_mode(&args(&["prog", "live", "--ui=127.0.0.1:9"])), Ok(BootMode::Live { max_ticks: None }));
        assert_eq!(parse_boot_mode(&args(&["prog", "live", "9000", "--ui"])), Ok(BootMode::Live { max_ticks: Some(9000) }));
    }

    #[test]
    fn a_port_or_address_after_bare_ui_is_a_boot_error() {
        // Antes: `--ui 9000` ligava a porta padrão e virava max_ticks=9000; `--ui 127.0.0.1:9000`
        // ignorava o endereço. Ambíguo → erro que manda usar a forma com `=`.
        for v in [["prog", "live", "--ui", "9000"], ["prog", "live", "--ui", "1024"], ["prog", "live", "--ui", "127.0.0.1:9000"]] {
            let e = parse_boot_mode(&args(&v)).unwrap_err();
            assert!(e.contains("--ui=IP:porta") && e.contains(v[3]), "{v:?}: {e}");
        }
        assert_eq!(parse_boot_mode(&args(&["prog", "live", "--ui", "1023"])), Ok(BootMode::Live { max_ticks: Some(1023) }));
    }

    #[test]
    fn unknown_live_arguments_are_a_boot_error() {
        for v in [&["prog", "live", "abc"][..], &["prog", "live", "--ui", "localhost:9000"], &["prog", "live", "50", "60"],
            &["prog", "live", "--iu"], &["prog", "live", "-5"]]
        {
            let e = parse_boot_mode(&args(v)).unwrap_err();
            assert!(e.contains(v[v.len() - 1]) && !e.contains('\n'), "{v:?}: {e}");
        }
    }

    #[tokio::test]
    async fn boot_loads_control_with_or_without_ui_and_wires_the_server_to_the_account() {
        quiet_logs();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.json");
        std::fs::write(&path, r#"{"paused":["Aaa"]}"#).unwrap();
        let knowledge = Arc::new(Knowledge::build(vec![], vec![], vec![], vec![]));
        let who = specs("Aaa");

        // Sem UI, e com UI que não sobe: a pausa persistida vale do mesmo jeito.
        for addr in [None, Some("nada")] {
            let (account, ui) = start_account_and_ui(addr, &who, &knowledge, &path).await;
            assert!(ui.is_none() && !account.telemetry().is_enabled(), "{addr:?}");
            assert!(account.is_paused("Aaa").await, "{addr:?}");
        }

        // Com UI: o comando HTTP chega NESTA conta.
        let (account, ui) = start_account_and_ui(Some("127.0.0.1:0"), &who, &knowledge, &path).await;
        let ui = ui.expect("ui no ar");
        assert!(account.is_paused("Aaa").await);
        let mut req = reqwest::Client::new()
            .post(format!("http://{}/api/control/resume", ui.addr))
            .json(&serde_json::json!({"character": "Aaa"}));
        // O ambiente do teste pode ter um token da UI definido.
        if let Ok(token) = std::env::var("ARTIFACTSMMO_UI_TOKEN") {
            req = req.bearer_auth(token);
        }
        assert_eq!(req.send().await.unwrap().status(), 200);
        assert!(!account.is_paused("Aaa").await);
        ui.server.abort();
    }

    #[test]
    fn rate_views_report_the_hourly_action_and_data_windows() {
        let v = rate_views(&RateBudget::new());
        let got: Vec<_> = v.iter().map(|r| (r.bucket.as_str(), r.used, r.limit)).collect();
        assert_eq!(got, [("action", 0, 3950), ("data", 0, 1580)], "id estável, não o rótulo do log");
    }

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
        assert_eq!(parse_boot_mode(&["prog".to_string()]), Ok(BootMode::Interactive));
    }

    #[test]
    fn unknown_first_arg_is_interactive() {
        assert_eq!(
            parse_boot_mode(&["prog".to_string(), "bogus".to_string()]),
            Ok(BootMode::Interactive)
        );
    }

    #[test]
    fn plan_is_a_boot_mode() {
        assert_eq!(parse_boot_mode(&["prog".to_string(), "plan".to_string()]), Ok(BootMode::Plan));
    }

    #[test]
    fn live_without_count() {
        assert_eq!(
            parse_boot_mode(&["prog".to_string(), "live".to_string()]),
            Ok(BootMode::Live { max_ticks: None })
        );
    }

    #[test]
    fn live_with_count() {
        assert_eq!(
            parse_boot_mode(&["prog".to_string(), "live".to_string(), "50".to_string()]),
            Ok(BootMode::Live { max_ticks: Some(50) })
        );
    }

}