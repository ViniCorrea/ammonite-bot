// Supervisor multi-personagem (slice 5): uma task tokio por personagem, reinício com backoff
// exponencial para fins anormais (pânico ou circuit-breaker) e desistência após um teto de
// reinícios por hora. Genérico sobre `run_one` para ser testável com closures e tempo pausado.
use crate::brain::profile::CharacterSpec;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::telemetry::Telemetry;
use protocol::{RunState, SupervisorReason, SupervisorView};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartPolicy {
    pub max_restarts_per_hour: u32,
    pub base_backoff_secs: u64,
}

impl Default for RestartPolicy {
    fn default() -> Self { RestartPolicy { max_restarts_per_hour: 5, base_backoff_secs: 30 } }
}

// Como uma execução de um personagem terminou.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunEnd {
    // Fim normal (limite de ticks, parada pedida): nunca reinicia.
    Finished,
    // Parada do circuit-breaker (ou erro de leitura inicial): reinicia após backoff.
    Stopped,
    // Idle esgotado (nada a fazer agora): reinicia depois de IDLE_RESTART (o mundo muda — HP,
    // eventos, banco, outros personagens), nunca desiste.
    Idle,
    // O personagem não existe na conta (498 na leitura inicial: nome errado/apagado): para de vez,
    // sem reinícios — repetir não muda nada.
    NotFound,
}

// Estado de cada personagem para o relatório da frota.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharState { Running, Sleeping, GivenUp, Finished }

impl CharState {
    fn label(self) -> &'static str {
        match self { CharState::Running => "rodando", CharState::Sleeping => "dormindo", CharState::GivenUp => "parado de vez", CharState::Finished => "terminado" }
    }
}

/// Intervalo do relatório da frota.
pub const FLEET_REPORT_EVERY: Duration = Duration::from_secs(30 * 60);
/// Teto de reinícios/hora batido: dorme isto, zera a janela e tenta de novo (nunca desiste de vez).
pub const CAP_SLEEP: Duration = Duration::from_secs(30 * 60);
/// Idle esgotado: dorme isto e reinicia.
pub const IDLE_RESTART: Duration = Duration::from_secs(10 * 60);

/// Linha do relatório: estado e último tick (do relógio da conta) de cada personagem.
pub fn fleet_line(states: &[(String, CharState)], ticks: &std::collections::HashMap<String, usize>) -> String {
    let parts: Vec<String> = states.iter()
        .map(|(n, st)| format!("{n} {} (tick {})", st.label(), ticks.get(n).map_or("?".to_string(), |t| t.to_string())))
        .collect();
    format!("frota: {}", parts.join("; "))
}

type Fleet = Arc<std::sync::Mutex<Vec<(String, CharState)>>>;

fn set_state(fleet: &Fleet, name: &str, st: CharState) {
    // Mutex std: seção curtíssima, nunca atravessa .await.
    if let Some(e) = fleet.lock().unwrap_or_else(|p| p.into_inner()).iter_mut().find(|(n, _)| n == name) { e.1 = st; }
}

// Estado de um personagem no relatório da frota E na telemetria (uma mudança, os dois lugares).
struct Status<'a> {
    fleet: &'a Fleet,
    telemetry: &'a Telemetry,
    name: String,
}

impl Status<'_> {
    // `wake` = quanto falta para o próximo reinício (só dormindo); `reason` = por que não está
    // rodando (None rodando ou terminado).
    fn set(&self, st: CharState, restarts: &[tokio::time::Instant], wake: Option<Duration>, reason: Option<SupervisorReason>) {
        set_state(self.fleet, &self.name, st);
        // PERF: a vista (e a data em RFC 3339) só é montada com a telemetria ligada.
        if !self.telemetry.is_enabled() {
            return;
        }
        let now = tokio::time::Instant::now();
        let in_window = restarts.iter().filter(|t| now.duration_since(**t) < RESTART_WINDOW).count();
        // Relógio de parede: a UI mostra a hora. `from_std` só falha para durações absurdas.
        let next_restart_at = wake
            .and_then(|w| chrono::Duration::from_std(w).ok())
            .map(|w| (chrono::Utc::now() + w).to_rfc3339());
        let state = match st {
            CharState::Running => RunState::Running,
            CharState::Sleeping => RunState::Sleeping,
            CharState::GivenUp => RunState::GivenUp,
            CharState::Finished => RunState::Finished,
        };
        let restarts_last_hour = u32::try_from(in_window).unwrap_or(u32::MAX);
        self.telemetry.supervisor(&self.name, SupervisorView { state, restarts_last_hour, next_restart_at, reason });
    }
}

/// Como `supervise_until`, com o relatório da frota: a cada FLEET_REPORT_EVERY chama `report` com o
/// estado de cada personagem (o chamador junta o último tick e loga).
pub async fn supervise_fleet<F, Fut, G, GFut, R, RFut>(specs: Vec<CharacterSpec>, run_one: F, policy: RestartPolicy, on_give_up: G, stop: Arc<AtomicBool>, report: R)
where
    F: Fn(CharacterSpec) -> Fut + Send + Sync + Clone + 'static,
    Fut: Future<Output = RunEnd> + Send + 'static,
    G: Fn(String) -> GFut + Send + Sync + Clone + 'static,
    GFut: Future<Output = ()> + Send + 'static,
    R: Fn(Vec<(String, CharState)>) -> RFut + Send + Sync + 'static,
    RFut: Future<Output = ()> + Send + 'static,
{
    supervise_fleet_observed(specs, run_one, policy, on_give_up, stop, report, Telemetry::disabled()).await
}

/// Como `supervise_fleet`, publicando cada mudança de estado de cada personagem na telemetria.
pub async fn supervise_fleet_observed<F, Fut, G, GFut, R, RFut>(
    specs: Vec<CharacterSpec>, run_one: F, policy: RestartPolicy, on_give_up: G, stop: Arc<AtomicBool>, report: R, telemetry: Telemetry,
)
where
    F: Fn(CharacterSpec) -> Fut + Send + Sync + Clone + 'static,
    Fut: Future<Output = RunEnd> + Send + 'static,
    G: Fn(String) -> GFut + Send + Sync + Clone + 'static,
    GFut: Future<Output = ()> + Send + 'static,
    R: Fn(Vec<(String, CharState)>) -> RFut + Send + Sync + 'static,
    RFut: Future<Output = ()> + Send + 'static,
{
    let fleet: Fleet = Arc::new(std::sync::Mutex::new(specs.iter().map(|s| (s.name.clone(), CharState::Running)).collect()));
    let (f2, stop2) = (fleet.clone(), stop.clone());
    let reporter = tokio::spawn(async move {
        loop {
            if sleep_unless_stopped(FLEET_REPORT_EVERY, &stop2).await { return; }
            let snap = f2.lock().unwrap_or_else(|p| p.into_inner()).clone();
            report(snap).await;
        }
    });
    let handles: Vec<_> = specs.into_iter()
        .map(|spec| (spec.name.clone(), tokio::spawn(supervise_one(spec, run_one.clone(), policy, on_give_up.clone(), stop.clone(), fleet.clone(), telemetry.clone()))))
        .collect();
    for (name, h) in handles {
        // O laço por personagem não deveria falhar (o pânico da execução é pego dentro dele);
        // se falhar mesmo assim, fica no log em vez de sumir.
        if let Err(e) = h.await {
            crate::live_log::log_line_for(&name, &format!("supervisor: o laço de supervisão falhou — {}; personagem parado", join_error_text(e)));
        }
    }
    reporter.abort();
}

// Teto do backoff entre reinícios.
const MAX_BACKOFF_SECS: u64 = 10 * 60;
const RESTART_WINDOW: Duration = Duration::from_secs(60 * 60);

// Espera antes do reinício nº `n` (0-based): base·2ⁿ, com teto de 10 min.
fn backoff_secs(base: u64, n: u32) -> u64 {
    // `checked_shl`/`saturating_mul` evitam overflow do 2ⁿ; qualquer estouro cai no teto.
    base.saturating_mul(1u64.checked_shl(n).unwrap_or(u64::MAX)).min(MAX_BACKOFF_SECS)
}

// Texto do log para uma execução que não terminou com valor: pânico (com a mensagem, se for
// texto — `panic!` com formato vira String, com literal vira &str) ou cancelamento.
fn join_error_text(e: tokio::task::JoinError) -> String {
    if !e.is_panic() {
        return format!("task abortada ({e})");
    }
    let payload = e.into_panic();
    let msg = payload.downcast_ref::<String>().map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("(mensagem não textual)");
    format!("entrou em pânico: {msg}")
}

// Roda todos os personagens em paralelo e só retorna quando cada um terminou normal ou
// esgotou os reinícios. Um personagem nunca derruba outro: cada execução é uma task própria
// e um pânico vira um `JoinError` tratado aqui.
pub async fn supervise<F, Fut>(specs: Vec<CharacterSpec>, run_one: F, policy: RestartPolicy)
where
    F: Fn(CharacterSpec) -> Fut + Send + Sync + Clone + 'static,
    Fut: Future<Output = RunEnd> + Send + 'static,
{
    supervise_with_give_up(specs, run_one, policy, |_: String| std::future::ready(())).await
}

// Como `supervise`, chamando `on_give_up(nome)` quando o supervisor DESISTE de um personagem
// (teto de reinícios): o estado de conta larga o que ele deixou em voo (ver
// AccountState::forget_character). Fim normal não chama.
pub async fn supervise_with_give_up<F, Fut, G, GFut>(specs: Vec<CharacterSpec>, run_one: F, policy: RestartPolicy, on_give_up: G)
where
    F: Fn(CharacterSpec) -> Fut + Send + Sync + Clone + 'static,
    Fut: Future<Output = RunEnd> + Send + 'static,
    G: Fn(String) -> GFut + Send + Sync + Clone + 'static,
    GFut: Future<Output = ()> + Send + 'static,
{
    supervise_until(specs, run_one, policy, on_give_up, Arc::new(AtomicBool::new(false))).await
}

// Versão com parada cooperativa (sinal SIGINT/SIGTERM em `main`): com `stop` ligada, nenhum
// personagem é reiniciado nem iniciado, e um backoff em curso acorda em ≤ 1 s. A execução em
// andamento NÃO é abortada daqui — `run_one` recebe a mesma flag e termina no limite do tick
// (o passo em voo, inclusive de mercado, completa e é lançado no livro).
pub async fn supervise_until<F, Fut, G, GFut>(specs: Vec<CharacterSpec>, run_one: F, policy: RestartPolicy, on_give_up: G, stop: Arc<AtomicBool>)
where
    F: Fn(CharacterSpec) -> Fut + Send + Sync + Clone + 'static,
    Fut: Future<Output = RunEnd> + Send + 'static,
    G: Fn(String) -> GFut + Send + Sync + Clone + 'static,
    GFut: Future<Output = ()> + Send + 'static,
{
    supervise_fleet(specs, run_one, policy, on_give_up, stop, |_| std::future::ready(())).await
}

// Dorme `total`, acordando a cada ≤ 1 s para olhar a flag. Devolve true se a parada chegou.
// PERF: até 600 timers de 1 s num backoff de 10 min — irrelevante (é um personagem parado). Um
// `Notify` acordaria na hora, mas a flag fica um AtomicBool simples, lido também pelo live_loop.
pub(crate) async fn sleep_unless_stopped(total: Duration, stop: &AtomicBool) -> bool {
    let deadline = tokio::time::Instant::now() + total;
    loop {
        if stop.load(Ordering::SeqCst) { return true; }
        let now = tokio::time::Instant::now();
        if now >= deadline { return false; }
        tokio::time::sleep((deadline - now).min(Duration::from_secs(1))).await;
    }
}

async fn supervise_one<F, Fut, G, GFut>(spec: CharacterSpec, run_one: F, policy: RestartPolicy, on_give_up: G, stop: Arc<AtomicBool>, fleet: Fleet, telemetry: Telemetry)
where
    F: Fn(CharacterSpec) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = RunEnd> + Send + 'static,
    G: Fn(String) -> GFut + Send + Sync + 'static,
    GFut: Future<Output = ()> + Send + 'static,
{
    let name = spec.name.clone();
    // Instantes dos reinícios recentes (janela deslizante de 1 h). Relógio do tokio: os
    // testes avançam o tempo virtual com `start_paused`.
    // PERF: Vec pequeno (≤ teto/h, 5) com `retain` por fim anormal — mais simples que um VecDeque.
    let mut restarts: Vec<tokio::time::Instant> = Vec::new();
    let status = Status { fleet: &fleet, telemetry: &telemetry, name: name.clone() };
    loop {
        if stop.load(Ordering::SeqCst) {
            crate::live_log::log_line_for(&name, "supervisor: parada pedida — não inicia");
            status.set(CharState::Finished, &restarts, None, None);
            return;
        }
        status.set(CharState::Running, &restarts, None, None);
        let end = tokio::spawn(run_one(spec.clone())).await;
        let why = match end {
            Ok(RunEnd::Finished) => {
                let msg = if stop.load(Ordering::SeqCst) {
                    "supervisor: parada pedida — personagem parou limpo, sem reinício"
                } else {
                    "supervisor: terminou normalmente — sem reinício"
                };
                crate::live_log::log_line_for(&name, msg);
                status.set(CharState::Finished, &restarts, None, None);
                return;
            }
            // Nome errado/apagado: repetir não muda nada — 1 linha e para de vez (review final, item 4).
            Ok(RunEnd::NotFound) => {
                crate::live_log::log_line_for(&name, "supervisor: personagem não existe na conta (498) — parado de vez, sem reinícios");
                status.set(CharState::GivenUp, &restarts, None, Some(SupervisorReason::NotFound));
                on_give_up(name).await;
                return;
            }
            // Idle esgotado não é falha: dorme e volta (o mundo muda); não gasta o teto de reinícios.
            Ok(RunEnd::Idle) => {
                if stop.load(Ordering::SeqCst) { status.set(CharState::Finished, &restarts, None, None); return; }
                crate::live_log::log_line_for(&name, &format!("supervisor: idle esgotado — reinicia em {}s", IDLE_RESTART.as_secs()));
                status.set(CharState::Sleeping, &restarts, Some(IDLE_RESTART), Some(SupervisorReason::Idle));
                if sleep_unless_stopped(IDLE_RESTART, &stop).await {
                    crate::live_log::log_line_for(&name, "supervisor: parada pedida durante a espera do idle — sem reinício");
                    status.set(CharState::Finished, &restarts, None, None);
                    return;
                }
                continue;
            }
            Ok(RunEnd::Stopped) => "parou (circuit-breaker / erro)".to_string(),
            Err(e) => join_error_text(e),
        };
        if stop.load(Ordering::SeqCst) {
            crate::live_log::log_line_for(&name, &format!("supervisor: {why}; parada pedida — sem reinício"));
            status.set(CharState::Finished, &restarts, None, None);
            return;
        }
        let now = tokio::time::Instant::now();
        restarts.retain(|t| now.duration_since(*t) < RESTART_WINDOW);
        if restarts.len() as u32 >= policy.max_restarts_per_hour {
            status.set(CharState::Sleeping, &restarts, Some(CAP_SLEEP), Some(SupervisorReason::RestartCap));
            // Teto batido: não desiste para sempre (review final, I1) — solta o estado de conta dele
            // (claims, reservas em voo: não travam os outros enquanto dorme), dorme, zera a janela.
            crate::live_log::log_line_for(&name, &format!(
                "supervisor: {why}; {} reinícios na última hora (teto {}) — dormindo {} min e tentando de novo",
                restarts.len(), policy.max_restarts_per_hour, CAP_SLEEP.as_secs() / 60
            ));
            on_give_up(name.clone()).await;
            if sleep_unless_stopped(CAP_SLEEP, &stop).await {
                crate::live_log::log_line_for(&name, "supervisor: parada pedida durante a espera do teto — sem reinício");
                status.set(CharState::Finished, &restarts, None, None);
                return;
            }
            restarts.clear();
            continue;
        }
        let wait = backoff_secs(policy.base_backoff_secs, restarts.len() as u32);
        crate::live_log::log_line_for(&name, &format!(
            "supervisor: {why}; reinício {}/{} da última hora em {wait}s",
            restarts.len() + 1, policy.max_restarts_per_hour
        ));
        status.set(CharState::Sleeping, &restarts, Some(Duration::from_secs(wait)), Some(SupervisorReason::Failure));
        if sleep_unless_stopped(Duration::from_secs(wait), &stop).await {
            crate::live_log::log_line_for(&name, "supervisor: parada pedida durante o backoff — sem reinício");
            status.set(CharState::Finished, &restarts, None, None);
            return;
        }
        // Marca o reinício no instante em que ele acontece (depois do backoff).
        restarts.push(tokio::time::Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::profile::Role;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn specs(names: &[&str]) -> Vec<CharacterSpec> {
        names.iter().map(|n| CharacterSpec { name: n.to_string(), role: Role::Generalist }).collect()
    }

    fn count(log: &Mutex<Vec<String>>, name: &str) -> usize {
        log.lock().unwrap().iter().filter(|n| *n == name).count()
    }

    #[tokio::test(start_paused = true)]
    async fn supervisor_one_panic_does_not_stop_others() {
        // "Boom" entra em pânico na 1ª execução e termina normal na 2ª; os outros dois
        // terminam normal de primeira e NÃO são afetados pelo pânico do vizinho.
        let runs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let r = runs.clone();
        let run_one = move |spec: CharacterSpec| {
            let r = r.clone();
            async move {
                let first = {
                    let mut g = r.lock().unwrap();
                    g.push(spec.name.clone());
                    g.iter().filter(|n| **n == spec.name).count() == 1
                };
                // Os vizinhos levam "tempo" (virtual) para terminar: o pânico acontece com eles vivos.
                tokio::time::sleep(Duration::from_secs(5)).await;
                if spec.name == "Boom" && first {
                    panic!("pânico de teste");
                }
                RunEnd::Finished
            }
        };
        supervise(specs(&["Aaa", "Boom", "Ccc"]), run_one, RestartPolicy::default()).await;
        assert_eq!(count(&runs, "Aaa"), 1);
        assert_eq!(count(&runs, "Ccc"), 1);
        assert_eq!(count(&runs, "Boom"), 2, "pânico conta como fim anormal e reinicia");
    }

    #[tokio::test(start_paused = true)]
    async fn supervisor_restarts_with_backoff_then_sleeps_at_cap() {
        // Stopped nas 6 primeiras: 1 execução + 5 reinícios (teto/hora), com espera 30,60,120,240,480 s;
        // no teto dorme CAP_SLEEP (não desiste de vez) e a 7ª termina normal.
        let starts: Arc<Mutex<Vec<tokio::time::Instant>>> = Arc::new(Mutex::new(Vec::new()));
        let s = starts.clone();
        let run_one = move |_spec: CharacterSpec| {
            let s = s.clone();
            async move {
                let n = { let mut g = s.lock().unwrap(); g.push(tokio::time::Instant::now()); g.len() };
                if n >= 7 { RunEnd::Finished } else { RunEnd::Stopped }
            }
        };
        supervise(specs(&["Flaky"]), run_one, RestartPolicy { max_restarts_per_hour: 5, base_backoff_secs: 30 }).await;
        let starts = starts.lock().unwrap().clone();
        assert_eq!(starts.len(), 7);
        let gaps: Vec<u64> = starts.windows(2).map(|w| (w[1] - w[0]).as_secs()).collect();
        assert_eq!(gaps, vec![30, 60, 120, 240, 480, CAP_SLEEP.as_secs()]);
    }

    #[tokio::test(start_paused = true)]
    async fn supervisor_backoff_is_capped_at_ten_minutes() {
        // Teto alto de reinícios: a espera dobra até 600 s e para aí.
        let starts: Arc<Mutex<Vec<tokio::time::Instant>>> = Arc::new(Mutex::new(Vec::new()));
        let s = starts.clone();
        let run_one = move |_spec: CharacterSpec| {
            let s = s.clone();
            async move {
                let n = { let mut g = s.lock().unwrap(); g.push(tokio::time::Instant::now()); g.len() };
                if n >= 7 { RunEnd::Finished } else { RunEnd::Stopped }
            }
        };
        supervise(specs(&["Flaky"]), run_one, RestartPolicy { max_restarts_per_hour: 6, base_backoff_secs: 100 }).await;
        let starts = starts.lock().unwrap().clone();
        let gaps: Vec<u64> = starts.windows(2).map(|w| (w[1] - w[0]).as_secs()).collect();
        assert_eq!(gaps, vec![100, 200, 400, 600, 600, 600]);
    }

    #[tokio::test(start_paused = true)]
    async fn supervisor_restart_window_slides_after_an_hour() {
        // Execuções longas (40 min): os reinícios antigos saem da janela de 1 h, então
        // o teto (2/h) não é atingido tão cedo — roda mais de 1 + 2 vezes.
        let runs = Arc::new(Mutex::new(0u32));
        let r = runs.clone();
        let run_one = move |_spec: CharacterSpec| {
            let r = r.clone();
            async move {
                let n = { let mut g = r.lock().unwrap(); *g += 1; *g };
                tokio::time::sleep(Duration::from_secs(40 * 60)).await;
                if n >= 6 { RunEnd::Finished } else { RunEnd::Stopped }
            }
        };
        supervise(specs(&["Slow"]), run_one, RestartPolicy { max_restarts_per_hour: 2, base_backoff_secs: 1 }).await;
        assert_eq!(*runs.lock().unwrap(), 6);
    }

    #[tokio::test]
    async fn join_error_text_carries_the_panic_message() {
        let e = tokio::spawn(async { panic!("estourou: {}", 42) }).await.unwrap_err();
        assert_eq!(join_error_text(e), "entrou em pânico: estourou: 42");
        let e = tokio::spawn(async { std::panic::panic_any("literal") }).await.unwrap_err();
        assert_eq!(join_error_text(e), "entrou em pânico: literal");
        let e = tokio::spawn(async { std::panic::panic_any(7u8) }).await.unwrap_err();
        assert_eq!(join_error_text(e), "entrou em pânico: (mensagem não textual)");
    }

    #[tokio::test(start_paused = true)]
    async fn supervisor_does_not_restart_normal_completion() {
        let runs = Arc::new(Mutex::new(0u32));
        let r = runs.clone();
        let run_one = move |_spec: CharacterSpec| {
            let r = r.clone();
            async move {
                *r.lock().unwrap() += 1;
                RunEnd::Finished
            }
        };
        let t0 = tokio::time::Instant::now();
        supervise(specs(&["Aaa", "Bbb"]), run_one, RestartPolicy::default()).await;
        assert_eq!(*runs.lock().unwrap(), 2);
        assert_eq!(t0.elapsed().as_secs(), 0, "fim normal não espera backoff");
    }

    #[tokio::test(start_paused = true)]
    async fn give_up_hook_called_once_with_the_name_only_on_give_up() {
        let gave_up: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let g = gave_up.clone();
        let hook = move |name: String| {
            let g = g.clone();
            async move { g.lock().unwrap().push(name); }
        };
        // Flaky: Stopped até depois do 1º teto (1 + 2 reinícios), depois termina normal.
        let n = Arc::new(Mutex::new(0u32));
        let run_one = move |spec: CharacterSpec| {
            let n = n.clone();
            async move {
                if spec.name != "Flaky" { return RunEnd::Finished; }
                let k = { let mut g = n.lock().unwrap(); *g += 1; *g };
                if k <= 3 { RunEnd::Stopped } else { RunEnd::Finished }
            }
        };
        supervise_with_give_up(specs(&["Flaky", "Fine"]), run_one,
            RestartPolicy { max_restarts_per_hour: 2, base_backoff_secs: 1 }, hook).await;
        assert_eq!(*gave_up.lock().unwrap(), vec!["Flaky".to_string()]);
    }

    #[tokio::test(start_paused = true)]
    async fn supervisor_stops_restarting_when_stop_flag_set() {
        use std::sync::atomic::{AtomicBool, Ordering};
        crate::live_log::take_captured();
        // Sempre Stopped (reiniciaria com backoff de 30 s). A parada chega aos 10 s, NO MEIO do
        // backoff: o supervisor não reinicia e retorna já (não espera os 30 s).
        let stop = Arc::new(AtomicBool::new(false));
        let runs = Arc::new(Mutex::new(0u32));
        let r = runs.clone();
        let run_one = move |_spec: CharacterSpec| {
            let r = r.clone();
            async move { *r.lock().unwrap() += 1; RunEnd::Stopped }
        };
        let s = stop.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(10)).await;
            s.store(true, Ordering::SeqCst);
        });
        let t0 = tokio::time::Instant::now();
        supervise_until(specs(&["Flaky", "Other"]), run_one, RestartPolicy::default(), |_: String| std::future::ready(()), stop.clone()).await;
        assert_eq!(*runs.lock().unwrap(), 2, "1 execução por personagem, nenhum reinício");
        assert!(t0.elapsed() <= Duration::from_secs(11), "acordou do backoff: {:?}", t0.elapsed());
        let logs = crate::live_log::take_captured();
        assert_eq!(logs.iter().filter(|l| l.contains("parada pedida")).count(), 2, "{logs:?}");

        // Flag já ligada quando a execução termina com Stopped: também não reinicia (nem dorme).
        let runs2 = Arc::new(Mutex::new(0u32));
        let r2 = runs2.clone();
        let stop2 = Arc::new(AtomicBool::new(false));
        let s2 = stop2.clone();
        let run_two = move |_spec: CharacterSpec| {
            let (r2, s2) = (r2.clone(), s2.clone());
            async move { *r2.lock().unwrap() += 1; s2.store(true, Ordering::SeqCst); RunEnd::Stopped }
        };
        let t1 = tokio::time::Instant::now();
        supervise_until(specs(&["Flaky"]), run_two, RestartPolicy::default(), |_: String| std::future::ready(()), stop2).await;
        assert_eq!(*runs2.lock().unwrap(), 1);
        assert_eq!(t1.elapsed(), Duration::ZERO);
    }

    // ---------------- review final da slice 5 (I1) ----------------

    #[tokio::test(start_paused = true)]
    async fn supervisor_sleeps_after_cap_and_retries_instead_of_giving_up_forever() {
        // Stopped nas 8 primeiras execuções: 1 + 5 reinícios (30..480 s), teto → solta o estado da
        // conta (hook), dorme 30 min, zera a janela e volta; a 9ª termina normal.
        let starts: Arc<Mutex<Vec<tokio::time::Instant>>> = Arc::new(Mutex::new(Vec::new()));
        let s = starts.clone();
        let run_one = move |_spec: CharacterSpec| {
            let s = s.clone();
            async move {
                let n = { let mut g = s.lock().unwrap(); g.push(tokio::time::Instant::now()); g.len() };
                if n >= 9 { RunEnd::Finished } else { RunEnd::Stopped }
            }
        };
        let hooks = Arc::new(Mutex::new(0u32));
        let h = hooks.clone();
        let hook = move |_: String| { let h = h.clone(); async move { *h.lock().unwrap() += 1; } };
        supervise_with_give_up(specs(&["Flaky"]), run_one, RestartPolicy { max_restarts_per_hour: 5, base_backoff_secs: 30 }, hook).await;
        let starts = starts.lock().unwrap().clone();
        assert_eq!(starts.len(), 9);
        let gaps: Vec<u64> = starts.windows(2).map(|w| (w[1] - w[0]).as_secs()).collect();
        assert_eq!(gaps, vec![30, 60, 120, 240, 480, 30 * 60, 30, 60]);
        assert_eq!(*hooks.lock().unwrap(), 1, "solta o estado de conta ao dormir pelo teto");
    }

    #[tokio::test(start_paused = true)]
    async fn idle_exhausted_restarts_after_ten_minutes() {
        let starts: Arc<Mutex<Vec<tokio::time::Instant>>> = Arc::new(Mutex::new(Vec::new()));
        let s = starts.clone();
        let run_one = move |_spec: CharacterSpec| {
            let s = s.clone();
            async move {
                let n = { let mut g = s.lock().unwrap(); g.push(tokio::time::Instant::now()); g.len() };
                if n < 3 { RunEnd::Idle } else { RunEnd::Finished }
            }
        };
        supervise(specs(&["Idle"]), run_one, RestartPolicy::default()).await;
        let starts = starts.lock().unwrap().clone();
        let gaps: Vec<u64> = starts.windows(2).map(|w| (w[1] - w[0]).as_secs()).collect();
        assert_eq!(gaps, vec![600, 600], "idle não consome o teto de reinícios");
    }

    #[tokio::test(start_paused = true)]
    async fn missing_character_stops_permanently() {
        let runs = Arc::new(Mutex::new(0u32));
        let r = runs.clone();
        let run_one = move |_spec: CharacterSpec| { let r = r.clone(); async move { *r.lock().unwrap() += 1; RunEnd::NotFound } };
        let gave = Arc::new(Mutex::new(Vec::new()));
        let g = gave.clone();
        let hook = move |n: String| { let g = g.clone(); async move { g.lock().unwrap().push(n); } };
        crate::live_log::take_captured();
        supervise_with_give_up(specs(&["Typo"]), run_one, RestartPolicy::default(), hook).await;
        assert_eq!(*runs.lock().unwrap(), 1, "sem reinícios");
        assert_eq!(*gave.lock().unwrap(), vec!["Typo".to_string()]);
        let logs = crate::live_log::take_captured();
        assert_eq!(logs.iter().filter(|l| l.contains("não existe")).count(), 1, "{logs:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn fleet_status_reported_every_thirty_minutes() {
        // Um personagem roda 65 min, o outro termina já: 2 relatórios (30 e 60 min), com os estados.
        let run_one = |spec: CharacterSpec| async move {
            if spec.name == "Long" { tokio::time::sleep(Duration::from_secs(65 * 60)).await; }
            RunEnd::Finished
        };
        type Reports = Arc<Mutex<Vec<Vec<(String, CharState)>>>>;
        let reports: Reports = Arc::new(Mutex::new(Vec::new()));
        let r = reports.clone();
        let report = move |states: Vec<(String, CharState)>| { let r = r.clone(); async move { r.lock().unwrap().push(states); } };
        supervise_fleet(specs(&["Long", "Short"]), run_one, RestartPolicy::default(), |_: String| std::future::ready(()),
            Arc::new(AtomicBool::new(false)), report).await;
        let reports = reports.lock().unwrap().clone();
        assert_eq!(reports.len(), 2, "{reports:?}");
        assert_eq!(reports[0], vec![("Long".to_string(), CharState::Running), ("Short".to_string(), CharState::Finished)]);
    }

    #[tokio::test(start_paused = true)]
    async fn observed_fleet_reports_sleeping_with_next_restart() {
        use protocol::{RunState, SupervisorReason};
        // 1ª execução para (Stopped) → backoff de 30 s; a 2ª termina normal.
        let n = Arc::new(Mutex::new(0u32));
        let run_one = move |_spec: CharacterSpec| {
            let n = n.clone();
            async move {
                let k = { let mut g = n.lock().unwrap(); *g += 1; *g };
                if k == 1 { RunEnd::Stopped } else { RunEnd::Finished }
            }
        };
        let t = crate::telemetry::Telemetry::enabled(&[("Flaky".into(), "generalist".into())]);
        let fleet = tokio::spawn(supervise_fleet_observed(specs(&["Flaky"]), run_one,
            RestartPolicy { max_restarts_per_hour: 5, base_backoff_secs: 30 }, |_: String| std::future::ready(()),
            Arc::new(AtomicBool::new(false)), |_| std::future::ready(()), t.clone()));

        tokio::time::sleep(Duration::from_secs(5)).await;
        let sup = t.snapshot().unwrap().characters[0].supervisor.clone();
        assert_eq!(sup.state, RunState::Sleeping);
        assert_eq!(sup.reason, Some(SupervisorReason::Failure));
        assert_eq!(sup.restarts_last_hour, 0, "nenhum reinício feito ainda");
        let at = sup.next_restart_at.expect("dormindo: quando volta");
        let at = chrono::DateTime::parse_from_rfc3339(&at).unwrap();
        assert!(at > chrono::Utc::now(), "{at}");

        fleet.await.unwrap();
        let sup = t.snapshot().unwrap().characters[0].supervisor.clone();
        assert_eq!((sup.state, sup.restarts_last_hour, sup.next_restart_at), (RunState::Finished, 1, None));
        assert_eq!(sup.reason, None);
    }

    #[tokio::test(start_paused = true)]
    async fn observed_fleet_reports_why_each_character_is_not_running() {
        use protocol::{RunState, SupervisorReason};
        // 1ª: roda 10 s e fica ociosa; 2ª: para com teto 0 → sono do teto; 3ª: personagem sumiu.
        let n = Arc::new(Mutex::new(0u32));
        let run_one = move |_spec: CharacterSpec| {
            let n = n.clone();
            async move {
                let k = { let mut g = n.lock().unwrap(); *g += 1; *g };
                match k {
                    1 => { tokio::time::sleep(Duration::from_secs(10)).await; RunEnd::Idle }
                    2 => RunEnd::Stopped,
                    _ => RunEnd::NotFound,
                }
            }
        };
        let t = crate::telemetry::Telemetry::enabled(&[("Flaky".into(), "generalist".into())]);
        let fleet = tokio::spawn(supervise_fleet_observed(specs(&["Flaky"]), run_one,
            RestartPolicy { max_restarts_per_hour: 0, base_backoff_secs: 30 }, |_: String| std::future::ready(()),
            Arc::new(AtomicBool::new(false)), |_| std::future::ready(()), t.clone()));
        let now = || {
            let sup = t.snapshot().unwrap().characters[0].supervisor.clone();
            (sup.state, sup.reason)
        };

        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(now(), (RunState::Running, None));
        tokio::time::sleep(Duration::from_secs(10)).await;
        assert_eq!(now(), (RunState::Sleeping, Some(SupervisorReason::Idle)));
        tokio::time::sleep(IDLE_RESTART).await;
        assert_eq!(now(), (RunState::Sleeping, Some(SupervisorReason::RestartCap)));
        fleet.await.unwrap();
        assert_eq!(now(), (RunState::GivenUp, Some(SupervisorReason::NotFound)));
    }

    #[test]
    fn fleet_line_lists_state_and_last_tick() {
        let ticks = std::collections::HashMap::from([("A".to_string(), 120usize)]);
        let line = fleet_line(&[("A".into(), CharState::Running), ("B".into(), CharState::Sleeping), ("C".into(), CharState::GivenUp)], &ticks);
        assert_eq!(line, "frota: A rodando (tick 120); B dormindo (tick ?); C parado de vez (tick ?)");
    }
}
