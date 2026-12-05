use ammonite_bot::brain::profile::{parse_characters, CharacterProfile, CharacterSpec, Role};
use ammonite_bot::brain::account::AccountHandle;
use ammonite_bot::brain::control::CONTROL_PATH;
use ammonite_bot::client::{Bucket, HttpGameClient, RateBudget};
use ammonite_bot::fleet::{self, BotSwitch};
use ammonite_bot::logging;
use ammonite_bot::repl;
use ammonite_bot::server::{self, ServerConfig};
use ammonite_bot::telemetry::Telemetry;
use ammonite_bot::history::History;
use ammonite_bot::world::effects::{EffectBook, EFFECTS_PATH};
use ammonite_bot::world::knowledge::Knowledge;
use ammonite_bot::world::loader;
use ammonite_bot::supervisor::RestartPolicy;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use protocol::RateView;
use tokio::task::JoinHandle;

const API_BASE_URL: &str = "https://api.artifactsmmo.com";
/// Ritmo da amostra de uso do limitador publicada na UI.
const RATE_SAMPLE_EVERY: Duration = Duration::from_secs(5);

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();
    // Antes de qualquer coisa que logue (e depois do .env, que pode trazer RUST_LOG).
    logging::init(Path::new(logging::LOG_DIR));

    // `vars_os`: uma variável alheia fora de UTF-8 não pode derrubar o boot (`vars` entraria em pânico).
    if let Some(e) = legacy_env_error(std::env::vars_os().map(|(k, _)| k.to_string_lossy().into_owned())) {
        tracing::error!(event = "boot", error = %e, "live: erro de boot — {e}");
        std::process::exit(1);
    }

    // Boot desatendido (`nohup cargo run -- live &`): qualquer falha aqui, antes
    // do primeiro tick do live_loop, precisa cair no log em logs/diario/ — é o único
    // lugar que o operador vai olhar ao voltar depois. Um `.expect()` cru
    // panicaria pro stderr, que pode nem estar redirecionado. Mesmo espírito do
    // tratamento de erro já usado no início do `live_loop` (ver src/repl.rs).
    let args: Vec<String> = std::env::args().collect();
    let boot_mode = match parse_boot_mode(&args) {
        Ok(m) => m,
        Err(e) => {
            tracing::error!(event = "boot", error = %e, "live: erro de boot — {e}");
            std::process::exit(1);
        }
    };
    let token = match std::env::var("AMMONITE_TOKEN") {
        Ok(t) => t,
        Err(_) => {
            tracing::error!(event = "boot", "live: erro de boot — variável de ambiente AMMONITE_TOKEN não definida");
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
    // Multi-personagem (slice 5): AMMONITE_CHARACTERS="Nome:papel,..." tem precedência;
    // sem ela, o AMMONITE_CHARACTER único de sempre (papel generalist).
    let specs = match character_specs(
        std::env::var("AMMONITE_CHARACTERS").ok().as_deref(),
        std::env::var("AMMONITE_CHARACTER").ok().as_deref(),
    ) {
        Ok(v) => v,
        Err(e) => {
            tracing::error!(event = "boot", error = %e, "live: erro de boot — {}", e);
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
        tracing::info!(event = "boot", "{n}");
    }
    // REPL e verify usam o PRIMEIRO (ou único) personagem.
    let character_name = specs[0].name.clone();
    // Especialidade do personagem: tipos de task aceitos (CSV, ordem = preferência). Só no modo
    // de UM personagem (AMMONITE_CHARACTER): definida → sobrepõe o perfil (comportamento de
    // sempre); inválida → erro de boot logado. No modo multi-personagem cada um usa o perfil do
    // SEU papel e a variável é ignorada (aviso de uma linha). Ver task_types_override.
    let multi_mode = is_multi_mode(std::env::var("AMMONITE_CHARACTERS").ok().as_deref());
    let task_types = match task_types_override(multi_mode, std::env::var("AMMONITE_TASK_TYPES").ok().as_deref()) {
        Ok((p, notice)) => {
            if let Some(n) = notice { tracing::info!(event = "boot", "{n}"); }
            p
        }
        Err(e) => {
            tracing::error!(event = "boot", error = %e, "live: erro de boot — {}", e);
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
        let report = ammonite_bot::verify::run(&client, &character_name).await;
        println!("{report}");
        let _ = std::fs::create_dir_all("logs");
        let _ = std::fs::write("logs/contract-report.txt", &report);
        return;
    }

    // PERF: boot cold path — blocking load once at startup is fine.
    let knowledge = match loader::load(&*client, Path::new("cache/world.json")).await {
        // O estado dos efeitos de combate vive junto do mundo (REPL e `live` usam o mesmo).
        Ok(k) => Arc::new(k.with_effect_book(EffectBook::load(Path::new(EFFECTS_PATH)))),
        Err(e) => {
            tracing::error!(event = "boot", error = %e, "live: erro de boot — falha ao carregar world knowledge: {}", e);
            std::process::exit(1);
        }
    };

    match boot_mode {
        BootMode::Live { max_ticks, idle } => {
            // UI (opcional): sem `--idle`, qualquer falha aqui só desliga a interface e o bot segue.
            // Estado de CONTA (banco, ordens do GE, snapshot do mercado, teto diário, reserva,
            // controle do operador): criado 1x por processo, FORA da closure reiniciável do
            // supervisor — um reinício continua o mesmo teto, e todos os personagens dividem o
            // mesmo estado (ver brain::account). Nasce ANTES do servidor, que o comanda; o
            // control.json é carregado com ou sem UI (uma pausa persistida vale sempre).
            let ui_addr = ui_addr(&args, std::env::var("AMMONITE_UI_ADDR").ok().as_deref());
            if let Err(e) = check_idle(&BootMode::Live { max_ticks, idle }, ui_addr.as_deref()) {
                tracing::error!(event = "boot", error = %e, "live: erro de boot — {e}");
                std::process::exit(1);
            }
            let (account, switch, ui) = start_account_and_ui(ui_addr.as_deref(), &specs, &knowledge, Path::new(CONTROL_PATH)).await;
            // Parado e sem interface ninguém conseguiria dar Start: sai para o systemd tentar de novo.
            if idle && ui.is_none() {
                tracing::error!(event = "boot", "live: erro de boot — --idle precisa da interface no ar (ver a linha 'ui: desligada' acima)");
                std::process::exit(1);
            }
            let has_ui = ui.is_some();
            // Aba Economia: registro ao lado do control.json, um por season.
            let season = ammonite_bot::client::DataClient::get_server_version(client.as_ref()).await.ok()
                .and_then(|v| ammonite_bot::brain::ledger::season_of(&v));
            let roster: Vec<String> = specs.iter().map(|s| s.name.clone()).collect();
            let dir = Path::new(CONTROL_PATH).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            account.load_economy(dir, season, &roster);
            // Histórico (SQLite), um arquivo por season ao lado do control.json. Se não abrir,
            // o bot joga sem ele e /api/health diz "unavailable".
            account.install_history(History::open(dir, season));
            let history = account.history();
            // Tasks da UI, abortadas quando o processo termina.
            let ui_tasks = ui.map(|ui| {
                let sink = ui.telemetry.clone();
                logging::set_ui_sink(move |character, line| sink.log(character, line));
                let sampler = tokio::spawn(sample_rates(ui.telemetry, budget.clone(), account.clone()));
                tracing::info!(event = "ui", addr = %ui.addr, "ui: ouvindo em {}", ui.addr);
                [ui.server, sampler]
            });
            // Folga de taxa no início (best-effort): só observabilidade — falha vira 1 linha de log.
            match client.get_raw_data("my/rates").await {
                Ok(v) => tracing::info!(event = "live", "live: taxas da API (GET /my/rates): {}", rates_summary(&v)),
                Err(e) => tracing::warn!(event = "live", error = %e, "live: GET /my/rates falhou (segue sem) — {}", e),
            }
            // Parada limpa: SIGINT/SIGTERM pedem o desligamento; cada loop sai no próximo limite
            // de tick (o passo em voo — inclusive compra/venda — completa e é lançado no livro),
            // o supervisor para de reiniciar e `main` retorna (código 0).
            tokio::spawn(watch_signals(switch.clone()));
            if idle {
                tracing::info!(event = "live", "live: modo ocioso — parado, esperando o Start pela interface");
            } else if let Err(r) = switch.request_start() {
                log_refused_start(r.code());
            }
            // Uma execução por Start. O future do live_loop é Send com o cliente concreto
            // (HttpGameClient): as traits usam `async fn` sem bound de Send, mas o auto-trait é
            // checado no tipo concreto — então `tokio::spawn` compila sem LocalSet.
            let runner = switch.clone();
            switch
                .drive(!has_ui, move |stop| {
                    let (client, knowledge, account, switch) = (client.clone(), knowledge.clone(), account.clone(), runner.clone());
                    let (specs, profile_for) = (specs.clone(), profile_for.clone());
                    async move {
                        tracing::info!(event = "fleet", "live: frota iniciando");
                        // Só com UI há quem mande comandos para um personagem que nasceu pausado.
                        let prepare = {
                            let (client, knowledge, account) = (client.clone(), knowledge.clone(), account.clone());
                            let names: Vec<String> = specs.iter().map(|s| s.name.clone()).collect();
                            async move {
                                if account.telemetry().is_enabled() {
                                    account.seed_paused(&*client, &knowledge, &names).await;
                                }
                            }
                        };
                        let run_one = {
                            let (account, stop) = (account.clone(), stop.clone());
                            move |spec: CharacterSpec| {
                                let (client, knowledge, account, stop) = (client.clone(), knowledge.clone(), account.clone(), stop.clone());
                                let profile = profile_for(spec.role);
                                async move { repl::live_loop_until(&*client, &spec.name, &knowledge, &profile, max_ticks, &account, &stop).await }
                            }
                        };
                        let ended = fleet::run_once(&switch, account, specs, stop, RestartPolicy::default(), prepare, run_one).await;
                        tracing::info!(event = "fleet", "live: frota parada");
                        ended
                    }
                })
                .await;
            for task in ui_tasks.into_iter().flatten() {
                task.abort();
            }
            // Parada limpa: grava o que ficou na fila. A saída forçada (2º sinal, 130) não passa
            // por aqui e perde esses registros.
            // PERF: bloqueia a thread do runtime por até 5 s, só na saída do processo.
            if !history.close(Duration::from_secs(5)) {
                tracing::warn!(event = "history", "histórico: não terminou de gravar em 5 s — saindo assim mesmo");
            }
            // Sem UI a frota também sai sozinha (fim normal): aí não houve parada a anunciar.
            if switch.shutting_down() {
                tracing::info!(event = "fleet", "live: parada limpa concluída — todos os personagens pararam no limite do tick; saindo");
            }
        }
        BootMode::Plan => unreachable!("tratado antes do boot dos personagens"),
        BootMode::Interactive => {
            let profile = profile_for(specs[0].role);
            repl::run(&*client, &character_name, &knowledge, &profile).await;
        }
    }
}

/// `--ui`, `--ui=IP:porta` ou AMMONITE_UI_ADDR (flag vence). None = UI desligada. Só IP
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
) -> (AccountHandle, BotSwitch, Option<Ui>) {
    if let Some(addr) = addr {
        match start_ui(addr, specs, knowledge, control_path).await {
            Ok((account, switch, ui)) => return (account, switch, Some(ui)),
            Err(e) => tracing::warn!(event = "ui", error = %e, "ui: desligada — {e}"),
        }
    }
    let account = boot_account(Telemetry::disabled(), control_path).await;
    (account, BotSwitch::new(Telemetry::disabled()), None)
}

// Resolve a configuração (token e origens extras vêm do ambiente), cria a telemetria e a conta e
// sobe o servidor. O Err é o motivo para o log; nenhuma mensagem carrega o token.
async fn start_ui(
    addr: &str,
    specs: &[CharacterSpec],
    knowledge: &Arc<Knowledge>,
    control_path: &Path,
) -> Result<(AccountHandle, BotSwitch, Ui), String> {
    let origins = std::env::var("AMMONITE_UI_ORIGINS")
        .map(|csv| csv.split(',').map(str::to_string).collect())
        .unwrap_or_default();
    let config = ServerConfig::new(addr, std::env::var("AMMONITE_UI_TOKEN").ok(), origins)?;
    let characters: Vec<(String, String)> = specs.iter().map(|s| (s.name.clone(), s.role.as_str().to_string())).collect();
    let telemetry = Telemetry::enabled(&characters);
    telemetry.set_scenery(knowledge.scenery());
    let account = boot_account(telemetry.clone(), control_path).await;
    let switch = BotSwitch::new(telemetry.clone());
    let control = Some((account.clone(), knowledge.clone(), switch.clone()));
    let (addr, server) = server::start(telemetry.clone(), config, control).await?;
    Ok((account, switch, Ui { telemetry, addr, server }))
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
// Também publica o estado do histórico, no mesmo ritmo e mesmo com o bot parado.
async fn sample_rates(telemetry: Telemetry, budget: Arc<RateBudget>, account: AccountHandle) {
    let mut every = tokio::time::interval(RATE_SAMPLE_EVERY);
    loop {
        every.tick().await;
        telemetry.rate(rate_views(&budget));
        telemetry.history(account.history().status().map(Into::into));
    }
}

// Carrega o mundo (cache de disco, mesma regra do boot normal) e imprime o relatório.
async fn run_plan(client: &HttpGameClient) -> Result<(), ammonite_bot::client::GameError> {
    let knowledge = loader::load(client, Path::new("cache/world.json")).await?
        .with_effect_book(EffectBook::load(Path::new(EFFECTS_PATH)));
    print!("{}", ammonite_bot::plan_report::run(client, &knowledge).await?);
    Ok(())
}

fn log_refused_start(code: impl std::fmt::Display) {
    tracing::warn!(event = "live", error_code = %code, "live: partida recusada ({})", code);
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
                tracing::warn!(event = "live", error = %e, "live: sem handler de SIGTERM ({e}) — só Ctrl-C para a parada limpa");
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

// 1º sinal: pede o desligamento (parada limpa). 2º sinal: o operador insiste — sai na hora
// (130), sabendo que um passo em voo pode ficar sem lançamento no livro (como um kill -9).
async fn watch_signals(switch: BotSwitch) {
    let first = next_signal().await;
    switch.request_shutdown();
    tracing::info!(event = "live", "live: {first} recebido — parada limpa: cada personagem termina o passo em curso; outro sinal força a saída");
    let second = next_signal().await;
    tracing::warn!(event = "live", "live: {second} de novo — saída forçada sem esperar os passos em curso");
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

// Nomes de antes da troca de nome do projeto. Não há fallback: ignorar em silêncio um
// `..._UI_TOKEN` antigo deixaria o controle sem token, e um `..._CHARACTERS` antigo trocaria a
// frota. Por isso o boot recusa e cita os nomes (nunca os valores).
// PERF: roda uma vez no boot; o Vec + sort não justificam nada melhor.
fn legacy_env_error(keys: impl IntoIterator<Item = String>) -> Option<String> {
    let mut old: Vec<String> = keys.into_iter().filter(|k| k.starts_with("ARTIFACTSMMO_")).collect();
    if old.is_empty() {
        return None;
    }
    old.sort();
    Some(format!("variáveis com o prefixo antigo: {} — renomeie para AMMONITE_* no .env", old.join(", ")))
}

// Lista de personagens do boot: AMMONITE_CHARACTERS (CSV) tem precedência; senão o
// AMMONITE_CHARACTER único (generalist). Nenhuma das duas → erro pronto para o log.
fn character_specs(multi: Option<&str>, single: Option<&str>) -> Result<Vec<CharacterSpec>, String> {
    match (multi, single) {
        // Vazia/só espaços = não definida (cai no AMMONITE_CHARACTER).
        (Some(csv), _) if !csv.trim().is_empty() => parse_characters(csv).map_err(|e| format!("AMMONITE_CHARACTERS inválido: {}", e)),
        (_, Some(name)) => Ok(vec![CharacterSpec { name: name.to_string(), role: Role::Generalist }]),
        (_, None) => Err("variável de ambiente AMMONITE_CHARACTERS ou AMMONITE_CHARACTER não definida".to_string()),
    }
}

// Modo multi-personagem = AMMONITE_CHARACTERS definida e não vazia (mesma regra de
// character_specs: vazia/só espaços cai no AMMONITE_CHARACTER único).
fn is_multi_mode(multi: Option<&str>) -> bool {
    multi.is_some_and(|csv| !csv.trim().is_empty())
}

// AMMONITE_TASK_TYPES → (perfil que sobrepõe o do papel, aviso a logar). Multi-personagem:
// ignorada (cada personagem usa o perfil do papel) com um aviso — nem é validada, para um valor
// antigo no .env não derrubar o boot. Um personagem: o comportamento de sempre (sobrepõe;
// inválida → Err pronto para o log de boot).
fn task_types_override(multi_mode: bool, env: Option<&str>) -> Result<(Option<CharacterProfile>, Option<String>), String> {
    match (multi_mode, env) {
        (_, None) => Ok((None, None)),
        (true, Some(_)) => Ok((None, Some(
            "live: AMMONITE_TASK_TYPES ignorada no modo multi-personagem — cada personagem usa os tipos de task do seu papel".to_string(),
        ))),
        (false, Some(csv)) => CharacterProfile::from_csv(csv)
            .map(|p| (Some(p), None))
            .map_err(|e| format!("AMMONITE_TASK_TYPES inválido: {}", e)),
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
    /// `idle`: sobe a UI e espera o Start em vez de jogar (modo serviço).
    Live { max_ticks: Option<usize>, idle: bool },
    /// Relatório somente-leitura do planejador de conquistas.
    Plan,
}

/// Primeira porta que não exige privilégio: um número a partir daqui logo depois de `--ui` é
/// lido como porta (ambíguo), não como contagem de ticks.
const FIRST_UNPRIVILEGED_PORT: usize = 1024;

const LIVE_USAGE: &str = "uso: live [ticks] [--ui | --ui=IP:porta] [--idle]";

// `--idle` sem interface seria um processo que ninguém consegue acordar.
fn check_idle(mode: &BootMode, ui_addr: Option<&str>) -> Result<(), String> {
    match (mode, ui_addr) {
        (BootMode::Live { idle: true, .. }, None) => {
            Err("--idle precisa da interface: use --ui (ou AMMONITE_UI_ADDR)".to_string())
        }
        _ => Ok(()),
    }
}

// Err = linha pronta para o log de boot. Depois de `live` só valem uma contagem de ticks e
// `--ui`/`--ui=…`, em qualquer ordem; o resto é erro, nunca ignorado em silêncio (antes
// `--ui 9000` virava max_ticks=9000 na porta padrão e `--ui 127.0.0.1:9000` perdia o endereço).
// O valor de `--ui=` não é validado aqui: endereço ruim só desliga a UI (ver start_ui).
fn parse_boot_mode(args: &[String]) -> Result<BootMode, String> {
    match args.get(1).map(String::as_str) {
        Some("plan") => Ok(BootMode::Plan),
        Some("live") => {
            let mut max_ticks = None;
            let mut idle = false;
            let mut after_bare_ui = false;
            for a in args.iter().skip(2) {
                let follows_ui = std::mem::take(&mut after_bare_ui);
                if a == "--idle" {
                    idle = true;
                } else if a == "--ui" {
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
            Ok(BootMode::Live { max_ticks, idle })
        }
        _ => Ok(BootMode::Interactive),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }

    #[test]
    fn legacy_env_vars_are_a_boot_error_naming_them() {
        let keys = ["PATH", "ARTIFACTSMMO_UI_TOKEN", "AMMONITE_TOKEN", "ARTIFACTSMMO_CHARACTERS"];
        let e = legacy_env_error(keys.map(String::from)).expect("deve recusar");
        assert!(e.contains("ARTIFACTSMMO_CHARACTERS, ARTIFACTSMMO_UI_TOKEN"), "{e}");
        assert!(e.contains("AMMONITE_"), "{e}");
        assert_eq!(legacy_env_error(["AMMONITE_TOKEN".to_string()]), None);
    }

    #[test]
    fn a_refused_start_is_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        tracing::subscriber::with_default(logging::subscriber(dir.path(), None), || log_refused_start("boot_failed"));
        let text = std::fs::read_to_string(dir.path().join("atual.log")).unwrap();
        assert!(text.contains("] WARN live: partida recusada (boot_failed)"), "{text}");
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
            assert_eq!(parse_boot_mode(&args(&v)), Ok(live(Some(50), false)), "{v:?}");
        }
        assert_eq!(parse_boot_mode(&args(&["prog", "live", "--ui=127.0.0.1:9"])), Ok(live(None, false)));
        assert_eq!(parse_boot_mode(&args(&["prog", "live", "9000", "--ui"])), Ok(live(Some(9000), false)));
    }

    #[test]
    fn a_port_or_address_after_bare_ui_is_a_boot_error() {
        // Antes: `--ui 9000` ligava a porta padrão e virava max_ticks=9000; `--ui 127.0.0.1:9000`
        // ignorava o endereço. Ambíguo → erro que manda usar a forma com `=`.
        for v in [["prog", "live", "--ui", "9000"], ["prog", "live", "--ui", "1024"], ["prog", "live", "--ui", "127.0.0.1:9000"]] {
            let e = parse_boot_mode(&args(&v)).unwrap_err();
            assert!(e.contains("--ui=IP:porta") && e.contains(v[3]), "{v:?}: {e}");
        }
        assert_eq!(parse_boot_mode(&args(&["prog", "live", "--ui", "1023"])), Ok(live(Some(1023), false)));
    }

    fn live(max_ticks: Option<usize>, idle: bool) -> BootMode {
        BootMode::Live { max_ticks, idle }
    }

    #[test]
    fn idle_flag_is_parsed_in_any_order() {
        for v in [&["prog", "live", "--ui", "--idle"][..], &["prog", "live", "--idle", "--ui"], &["prog", "live", "--idle", "--ui=127.0.0.1:9"]] {
            assert_eq!(parse_boot_mode(&args(v)), Ok(live(None, true)), "{v:?}");
        }
        assert_eq!(parse_boot_mode(&args(&["prog", "live", "--ui", "--idle", "50"])), Ok(live(Some(50), true)));
        assert!(LIVE_USAGE.contains("[--idle]"));
    }

    #[test]
    fn idle_without_ui_is_a_boot_error() {
        let bare = args(&["prog", "live", "--idle"]);
        let e = check_idle(&live(None, true), ui_addr(&bare, None).as_deref()).unwrap_err();
        assert!(e.contains("--ui") && e.contains("--idle") && !e.contains('\n'), "{e}");
        // A env também liga a UI.
        assert!(check_idle(&live(None, true), ui_addr(&bare, Some("127.0.0.1:9")).as_deref()).is_ok());
        assert!(check_idle(&live(None, false), None).is_ok());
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
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.json");
        std::fs::write(&path, r#"{"paused":["Aaa"]}"#).unwrap();
        let knowledge = Arc::new(Knowledge::build(vec![], vec![], vec![], vec![]));
        let who = specs("Aaa");

        // Sem UI, e com UI que não sobe: a pausa persistida vale do mesmo jeito.
        for addr in [None, Some("nada")] {
            let (account, _, ui) = start_account_and_ui(addr, &who, &knowledge, &path).await;
            assert!(ui.is_none() && !account.telemetry().is_enabled(), "{addr:?}");
            assert!(account.is_paused("Aaa").await, "{addr:?}");
        }

        // Com UI: o comando HTTP chega NESTA conta.
        let (account, switch, ui) = start_account_and_ui(Some("127.0.0.1:0"), &who, &knowledge, &path).await;
        let ui = ui.expect("ui no ar");
        assert!(account.is_paused("Aaa").await);
        let mut req = reqwest::Client::new()
            .post(format!("http://{}/api/control/resume", ui.addr))
            .json(&serde_json::json!({"character": "Aaa"}));
        // O ambiente do teste pode ter um token da UI definido.
        if let Ok(token) = std::env::var("AMMONITE_UI_TOKEN") {
            req = req.bearer_auth(token);
        }
        assert_eq!(req.send().await.unwrap().status(), 200);
        assert!(!account.is_paused("Aaa").await);
        // E o Start HTTP chega no MESMO interruptor que `main` vai executar.
        let mut start = reqwest::Client::new().post(format!("http://{}/api/control/start", ui.addr));
        if let Ok(token) = std::env::var("AMMONITE_UI_TOKEN") {
            start = start.bearer_auth(token);
        }
        assert_eq!(start.send().await.unwrap().status(), 200);
        assert_eq!(switch.state(), protocol::BotRunState::Starting);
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
        assert!(character_specs(Some("Aaa,Aaa"), Some("Solo")).unwrap_err().contains("AMMONITE_CHARACTERS"));
    }

    #[test]
    fn env_task_types_ignored_in_multi_character_mode() {
        use ammonite_bot::models::TaskKind;
        assert!(is_multi_mode(Some("Aaa:miner")) && !is_multi_mode(Some("  ")) && !is_multi_mode(None));
        // Multi: ignorada (mesmo inválida) com aviso; cada personagem fica com o perfil do papel.
        let (p, notice) = task_types_override(true, Some("items")).unwrap();
        assert_eq!(p, None);
        let n = notice.expect("aviso de uma linha");
        assert!(n.contains("AMMONITE_TASK_TYPES") && n.contains("ignorad"), "{n}");
        assert!(!n.contains('\n'));
        assert_eq!(task_types_override(true, Some("bogus")).unwrap().0, None);
        assert_eq!(task_types_override(true, None).unwrap(), (None, None));
        // Um personagem: comportamento de sempre (sobrepõe; inválida = erro de boot).
        let (p, notice) = task_types_override(false, Some("items,monsters")).unwrap();
        assert_eq!(p.unwrap().task_kinds(), &[TaskKind::Items, TaskKind::Monsters]);
        assert_eq!(notice, None);
        assert!(task_types_override(false, Some("bogus")).unwrap_err().contains("AMMONITE_TASK_TYPES"));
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
            Ok(BootMode::Live { max_ticks: None, idle: false })
        );
    }

    #[test]
    fn live_with_count() {
        assert_eq!(
            parse_boot_mode(&["prog".to_string(), "live".to_string(), "50".to_string()]),
            Ok(BootMode::Live { max_ticks: Some(50), idle: false })
        );
    }

}