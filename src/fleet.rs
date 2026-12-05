//! Interruptor da frota: o processo do bot pode estar no ar sem jogar. `BotSwitch` guarda o
//! estado (`stopped → starting → running → stopping → stopped`), o servidor da UI o comanda,
//! os sinais do SO o desligam e `drive` executa uma frota por vez.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use protocol::{BotEndReason, BotRunState, BotView, RunState};
use tokio::sync::Notify;

use crate::brain::account::AccountHandle;
use crate::brain::profile::CharacterSpec;
use crate::supervisor::{self, CharState, RestartPolicy, RunEnd};
use crate::telemetry::Telemetry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    AlreadyRunning,
    Stopping,
    NotRunning,
    ShuttingDown,
}

impl Refusal {
    /// Código estável do `CommandError` (a UI traduz).
    pub fn code(&self) -> &'static str {
        match self {
            Refusal::AlreadyRunning => "already_running",
            Refusal::Stopping => "stopping",
            Refusal::NotRunning => "not_running",
            Refusal::ShuttingDown => "shutting_down",
        }
    }
}

#[derive(Debug)]
struct Switch {
    state: BotRunState,
    // Flag de parada da execução atual; uma nova a cada Start, para um Stop antigo não vazar.
    run_stop: Arc<AtomicBool>,
    shutdown: bool,
}

#[derive(Debug)]
struct Inner {
    // Mutex std: seções curtas, nunca atravessa .await. A telemetria é publicada DENTRO dele
    // (ordem fixa interruptor → telemetria), então os eventos saem na ordem das transições.
    switch: Mutex<Switch>,
    wake: Notify,
    telemetry: Telemetry,
}

/// Handle barato de clonar do interruptor.
#[derive(Debug, Clone)]
pub struct BotSwitch(Arc<Inner>);

impl BotSwitch {
    /// Nasce parado e já publica o estado.
    pub fn new(telemetry: Telemetry) -> Self {
        let switch = Switch { state: BotRunState::Stopped, run_stop: Arc::default(), shutdown: false };
        let this = Self(Arc::new(Inner { switch: Mutex::new(switch), wake: Notify::new(), telemetry }));
        let mut s = this.lock();
        this.publish(&mut s, BotRunState::Stopped, None);
        drop(s);
        this
    }

    fn lock(&self) -> MutexGuard<'_, Switch> {
        self.0.switch.lock().unwrap_or_else(|p| p.into_inner())
    }

    // PERF: uma String RFC 3339 por transição — são manuais e raras.
    fn publish(&self, s: &mut Switch, state: BotRunState, ended: Option<BotEndReason>) {
        s.state = state;
        self.0.telemetry.bot(BotView { state, since: chrono::Utc::now().to_rfc3339(), ended });
    }

    /// Houve pedido de desligamento do processo?
    pub fn shutting_down(&self) -> bool {
        self.lock().shutdown
    }

    pub fn state(&self) -> BotRunState {
        self.lock().state
    }

    pub fn request_start(&self) -> Result<(), Refusal> {
        let mut s = self.lock();
        if s.shutdown {
            return Err(Refusal::ShuttingDown);
        }
        match s.state {
            BotRunState::Stopped => {
                s.run_stop = Arc::default();
                self.publish(&mut s, BotRunState::Starting, None);
                // `notify_one` guarda a permissão: um pedido antes de `drive` esperar não se perde.
                self.0.wake.notify_one();
                Ok(())
            }
            BotRunState::Starting | BotRunState::Running => Err(Refusal::AlreadyRunning),
            BotRunState::Stopping => Err(Refusal::Stopping),
        }
    }

    pub fn request_stop(&self) -> Result<(), Refusal> {
        self.stop_locked(&mut self.lock())
    }

    fn stop_locked(&self, s: &mut Switch) -> Result<(), Refusal> {
        match s.state {
            BotRunState::Starting | BotRunState::Running => {
                // Publica `Stopping` ANTES de ligar a flag: a UI usa essa ordem para não tratar o
                // fim de cada personagem como parada inesperada.
                self.publish(s, BotRunState::Stopping, None);
                s.run_stop.store(true, Ordering::SeqCst);
                Ok(())
            }
            BotRunState::Stopping => Err(Refusal::Stopping),
            BotRunState::Stopped => Err(Refusal::NotRunning),
        }
    }

    /// Sinal do SO: para a execução atual (se houver) e faz `drive` retornar.
    pub fn request_shutdown(&self) {
        // Num lock só: um Start entre parar e marcar o desligamento seria aceito e rodaria.
        let mut s = self.lock();
        s.shutdown = true;
        // Ignora a recusa: parado ou já parando, não há execução a parar.
        let _ = self.stop_locked(&mut s);
        drop(s);
        self.0.wake.notify_one();
    }

    /// Fim do preparo: `Starting → Running`. Se um Stop chegou no meio, fica `Stopping`.
    pub fn mark_running(&self) {
        let mut s = self.lock();
        if s.state == BotRunState::Starting {
            self.publish(&mut s, BotRunState::Running, None);
        }
    }

    /// Executa uma frota por pedido de Start até um desligamento (ou até a primeira acabar, com
    /// `exit_after_first` — modo sem UI, em que ninguém poderia pedir outra).
    pub async fn drive<F, Fut>(&self, exit_after_first: bool, mut run: F)
    where
        F: FnMut(Arc<AtomicBool>) -> Fut,
        Fut: Future<Output = Option<BotEndReason>> + Send + 'static,
    {
        loop {
            let next = {
                let mut s = self.lock();
                match s.state {
                    BotRunState::Starting => Some(s.run_stop.clone()),
                    // Parado antes mesmo de começar: nada a executar (e nada a apagar).
                    BotRunState::Stopping => {
                        self.publish(&mut s, BotRunState::Stopped, None);
                        None
                    }
                    BotRunState::Stopped if s.shutdown => return,
                    _ => None,
                }
            };
            let Some(stop) = next else {
                if !self.lock().shutdown {
                    self.0.wake.notified().await;
                }
                continue;
            };
            // Task própria: um pânico na execução vira estado `Failed`, não derruba o processo.
            let outcome = tokio::spawn(run(stop.clone())).await;
            let requested = stop.load(Ordering::SeqCst);
            let ended = match outcome {
                Ok(ended) => ended,
                Err(e) => {
                    // Tasks de personagem que tenham ficado órfãs param no próximo tick.
                    stop.store(true, Ordering::SeqCst);
                    tracing::error!(event = "fleet", error = %e, "live: a execução da frota falhou — {e}");
                    Some(BotEndReason::Failed)
                }
            };
            let mut s = self.lock();
            self.publish(&mut s, BotRunState::Stopped, if requested { None } else { ended });
            if exit_after_first || s.shutdown {
                return;
            }
        }
    }
}

/// Uma execução completa da frota: estado de conta limpo, preparo, personagens sob o supervisor.
/// Devolve None quando a parada foi pedida; senão, por que acabou sozinha.
pub async fn run_once<P, F, Fut>(
    switch: &BotSwitch,
    account: AccountHandle,
    specs: Vec<CharacterSpec>,
    stop: Arc<AtomicBool>,
    policy: RestartPolicy,
    prepare: P,
    run_one: F,
) -> Option<BotEndReason>
where
    P: Future<Output = ()>,
    F: Fn(CharacterSpec) -> Fut + Send + Sync + Clone + 'static,
    Fut: Future<Output = RunEnd> + Send + 'static,
{
    account.reset_for_new_run().await;
    prepare.await;
    switch.mark_running();

    // Personagem parado (dormindo pelo teto de reinícios ou de vez — não existe): o que ele
    // deixou reservado em voo sai da riqueza prometida da conta (o custo fica no teto) e o
    // quadro solta os claims/pedidos dele — sem ouro fantasma nem pedido travando os outros.
    let for_give_up = account.clone();
    let forget = move |name: String| {
        let account = for_give_up.clone();
        async move {
            let lost = account.with(|a| a.forget_character(&name)).await;
            if lost > 0 {
                tracing::info!(event = "economy", character = %name, released_gold = lost, "economia: reserva de {lost} ouro largada (personagem parado; fica no gasto do dia)");
            }
        }
    };
    // Relatório da frota (review final, I1): 1 linha a cada 30 min com o estado de cada
    // personagem (rodando / dormindo / parado de vez) e o último tick dele.
    let for_report = account.clone();
    let report = move |states: Vec<(String, CharState)>| {
        let account = for_report.clone();
        async move {
            let ticks = account.with(|a| a.last_ticks()).await;
            tracing::info!(event = "fleet", "{}", supervisor::fleet_line(&states, &ticks));
        }
    };
    // Pausa cooperativa: o supervisor consulta a MESMA conta que o live_loop; sem isto um
    // `RunEnd::Paused` reiniciaria o personagem em laço.
    let for_pause = account.clone();
    let is_paused = move |name: String| {
        let account = for_pause.clone();
        async move { account.is_paused(&name).await }
    };
    // Pausa que pega o personagem dormindo (ou já no boot) não passa pelo live_loop: o
    // supervisor libera o quadro (idempotente; pin e chars_seen ficam).
    let for_release = account.clone();
    let on_pause = move |name: String| {
        let account = for_release.clone();
        async move { account.release_for_pause(&name).await }
    };
    let telemetry = account.telemetry().clone();
    supervisor::supervise_fleet_controlled(
        specs, run_one, policy, forget, stop.clone(), report, telemetry.clone(), is_paused, account.pause_notify(), on_pause,
        account.history(),
    )
    .await;

    if stop.load(Ordering::SeqCst) {
        return None;
    }
    let gave_up = telemetry
        .snapshot()
        .is_some_and(|s| !s.characters.is_empty() && s.characters.iter().all(|c| c.supervisor.state == RunState::GivenUp));
    Some(if gave_up { BotEndReason::GaveUp } else { BotEndReason::Finished })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::profile::Role;
    use crate::world::knowledge::Knowledge;
    use protocol::{CharacterRequest, EventPayload};
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;
    use tokio::sync::broadcast::Receiver;
    use tokio::task::JoinHandle;

    // O que cada execução de personagem faz no teste.
    #[derive(Clone, Copy)]
    enum Behaviour { UntilStopped, Finish, NotFound, AlwaysFails }

    struct Rig {
        switch: BotSwitch,
        account: AccountHandle,
        runs: Arc<AtomicUsize>,
        events: Receiver<protocol::Event>,
        telemetry: Telemetry,
        driver: JoinHandle<()>,
    }

    fn specs() -> Vec<CharacterSpec> {
        ["Ana", "Bia"].map(|n| CharacterSpec { name: n.into(), role: Role::Generalist }).into()
    }

    // `slow_start`: quanto o preparo demora (para pegar a frota ainda em `starting`).
    fn rig(behaviour: Behaviour, exit_after_first: bool, slow_start: Duration) -> Rig {
        let telemetry = Telemetry::enabled(&[("Ana".into(), "g".into()), ("Bia".into(), "g".into())]);
        let account = AccountHandle::with_telemetry(telemetry.clone());
        let switch = BotSwitch::new(telemetry.clone());
        let (_, events) = telemetry.subscribe().unwrap();
        let runs = Arc::new(AtomicUsize::new(0));
        let (s, a, r) = (switch.clone(), account.clone(), runs.clone());
        let driver = tokio::spawn(async move {
            let inner = s.clone();
            s.drive(exit_after_first, move |stop| {
                let (switch, account, runs) = (inner.clone(), a.clone(), r.clone());
                async move {
                    let flag = stop.clone();
                    let run_one = move |_: CharacterSpec| {
                        let (flag, runs) = (flag.clone(), runs.clone());
                        async move {
                            runs.fetch_add(1, Ordering::SeqCst);
                            match behaviour {
                                Behaviour::Finish => RunEnd::Finished,
                                Behaviour::NotFound => RunEnd::NotFound,
                                Behaviour::AlwaysFails => RunEnd::Stopped,
                                Behaviour::UntilStopped => {
                                    while !flag.load(Ordering::SeqCst) {
                                        tokio::time::sleep(Duration::from_millis(100)).await;
                                    }
                                    RunEnd::Finished
                                }
                            }
                        }
                    };
                    run_once(&switch, account, specs(), stop, RestartPolicy::default(), tokio::time::sleep(slow_start), run_one).await
                }
            })
            .await;
        });
        Rig { switch, account, runs, events, telemetry, driver }
    }

    async fn reaches(switch: &BotSwitch, want: BotRunState) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while switch.state() != want {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("não chegou a {want:?}; está em {:?}", switch.state()));
    }

    // Deixa as tasks de personagem começarem.
    async fn settle() {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    fn states(events: &mut Receiver<protocol::Event>) -> Vec<BotRunState> {
        std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|e| match e.payload {
                EventPayload::BotChanged { bot } => Some(bot.state),
                _ => None,
            })
            .collect()
    }

    fn view(r: &Rig) -> protocol::BotView {
        r.telemetry.snapshot().unwrap().bot
    }

    #[tokio::test(start_paused = true)]
    async fn idle_switch_runs_nothing_until_start() {
        let r = rig(Behaviour::UntilStopped, false, Duration::ZERO);
        tokio::time::sleep(Duration::from_secs(3600)).await;
        assert_eq!((r.switch.state(), r.runs.load(Ordering::SeqCst)), (BotRunState::Stopped, 0));
        assert_eq!(view(&r).state, BotRunState::Stopped);
        assert!(!view(&r).since.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn start_stop_start_goes_through_the_states_twice() {
        let mut r = rig(Behaviour::UntilStopped, false, Duration::ZERO);
        for round in 1..=2 {
            r.switch.request_start().unwrap();
            reaches(&r.switch, BotRunState::Running).await;
            settle().await;
            r.switch.request_stop().unwrap();
            reaches(&r.switch, BotRunState::Stopped).await;
            assert_eq!(r.runs.load(Ordering::SeqCst), 2 * round);
            use BotRunState::*;
            assert_eq!(states(&mut r.events), vec![Starting, Running, Stopping, Stopped]);
            assert_eq!(view(&r).ended, None, "parada pedida não tem motivo");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn double_start_and_double_stop_are_refused() {
        let r = rig(Behaviour::UntilStopped, false, Duration::ZERO);
        assert_eq!(r.switch.request_stop().unwrap_err().code(), "not_running");
        r.switch.request_start().unwrap();
        assert_eq!(r.switch.request_start().unwrap_err().code(), "already_running");
        reaches(&r.switch, BotRunState::Running).await;
        settle().await;
        assert_eq!(r.switch.request_start().unwrap_err().code(), "already_running");
        r.switch.request_stop().unwrap();
        assert_eq!(r.switch.request_stop().unwrap_err().code(), "stopping");
        assert_eq!(r.switch.request_start().unwrap_err().code(), "stopping");
        reaches(&r.switch, BotRunState::Stopped).await;
        assert_eq!(r.runs.load(Ordering::SeqCst), 2, "nunca duas frotas");
    }

    #[tokio::test(start_paused = true)]
    async fn stop_before_the_fleet_comes_up_starts_no_character() {
        // Parada antes de o laço pegar o pedido, e parada no meio do preparo.
        for delay in [Duration::ZERO, Duration::from_millis(500)] {
            let r = rig(Behaviour::UntilStopped, false, Duration::from_secs(2));
            r.switch.request_start().unwrap();
            tokio::time::sleep(delay).await;
            r.switch.request_stop().unwrap();
            reaches(&r.switch, BotRunState::Stopped).await;
            assert_eq!(r.runs.load(Ordering::SeqCst), 0, "{delay:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn stop_with_all_characters_paused_or_backing_off_reaches_stopped() {
        // Pausados.
        let r = rig(Behaviour::UntilStopped, false, Duration::ZERO);
        r.account.register_characters(&["Ana".into(), "Bia".into()]).await;
        let k = Knowledge::build(vec![], vec![], vec![], vec![]);
        for name in ["Ana", "Bia"] {
            assert!(r.account.cmd_pause(&k, CharacterRequest { character: name.into() }).await.ok);
        }
        r.switch.request_start().unwrap();
        reaches(&r.switch, BotRunState::Running).await;
        settle().await;
        assert_eq!(r.runs.load(Ordering::SeqCst), 0, "a pausa persistida vale no Start");
        r.switch.request_stop().unwrap();
        reaches(&r.switch, BotRunState::Stopped).await;

        // Dormindo no backoff.
        let r = rig(Behaviour::AlwaysFails, false, Duration::ZERO);
        r.switch.request_start().unwrap();
        reaches(&r.switch, BotRunState::Running).await;
        settle().await;
        r.switch.request_stop().unwrap();
        reaches(&r.switch, BotRunState::Stopped).await;
    }

    #[tokio::test(start_paused = true)]
    async fn fleet_ending_on_its_own_returns_to_stopped_with_a_reason() {
        for (behaviour, reason) in [(Behaviour::Finish, BotEndReason::Finished), (Behaviour::NotFound, BotEndReason::GaveUp)] {
            let r = rig(behaviour, false, Duration::ZERO);
            r.switch.request_start().unwrap();
            settle().await;
            reaches(&r.switch, BotRunState::Stopped).await;
            assert_eq!(view(&r).ended, Some(reason));
            // E dá para partir de novo, sem o motivo antigo.
            r.switch.request_start().unwrap();
            assert_eq!(view(&r).ended, None);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_panicking_run_returns_to_stopped_failed_and_can_start_again() {
        let telemetry = Telemetry::enabled(&[]);
        let switch = BotSwitch::new(telemetry.clone());
        let calls = Arc::new(AtomicUsize::new(0));
        let (s, c) = (switch.clone(), calls.clone());
        tokio::spawn(async move {
            s.drive(false, move |_stop| {
                let first = c.fetch_add(1, Ordering::SeqCst) == 0;
                async move {
                    assert!(!first, "pânico de teste");
                    None
                }
            })
            .await;
        });
        for (call, ended) in [(1, Some(BotEndReason::Failed)), (2, None)] {
            switch.request_start().unwrap();
            settle().await;
            reaches(&switch, BotRunState::Stopped).await;
            assert_eq!(calls.load(Ordering::SeqCst), call);
            assert_eq!(telemetry.snapshot().unwrap().bot.ended, ended);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_ends_drive_while_idle_starting_running_and_stopping() {
        for phase in ["idle", "starting", "running", "stopping"] {
            let r = rig(Behaviour::UntilStopped, false, Duration::from_secs(1));
            if phase != "idle" {
                r.switch.request_start().unwrap();
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            if phase == "running" || phase == "stopping" {
                reaches(&r.switch, BotRunState::Running).await;
                settle().await;
            }
            if phase == "stopping" {
                r.switch.request_stop().unwrap();
            }
            r.switch.request_shutdown();
            tokio::time::timeout(Duration::from_secs(5), r.driver).await.unwrap_or_else(|_| panic!("{phase}: não saiu")).unwrap();
            assert_eq!(r.switch.state(), BotRunState::Stopped, "{phase}");
            assert_eq!(r.switch.request_start().unwrap_err().code(), "shutting_down", "{phase}");
        }
    }

    #[test]
    fn a_start_racing_the_shutdown_never_leaves_a_fleet_to_run() {
        use std::sync::Barrier;
        for round in 0..20_000 {
            let switch = BotSwitch::new(Telemetry::disabled());
            let gate = Arc::new(Barrier::new(2));
            let (s, g) = (switch.clone(), gate.clone());
            let starter = std::thread::spawn(move || {
                g.wait();
                for _ in 0..50 {
                    let _ = s.request_start();
                }
            });
            gate.wait();
            switch.request_shutdown();
            starter.join().unwrap();
            // Aceito antes do desligamento → já parando; depois dele → recusado.
            let state = switch.state();
            assert!(matches!(state, BotRunState::Stopped | BotRunState::Stopping), "rodada {round}: {state:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_requested_shutdown_counts_as_shutting_down() {
        let r = rig(Behaviour::Finish, true, Duration::ZERO);
        r.switch.request_start().unwrap();
        tokio::time::timeout(Duration::from_secs(5), r.driver).await.unwrap().unwrap();
        assert!(!r.switch.shutting_down(), "a frota acabou sozinha");
        r.switch.request_shutdown();
        assert!(r.switch.shutting_down());
    }

    #[tokio::test(start_paused = true)]
    async fn exit_after_first_returns_when_the_run_ends() {
        let r = rig(Behaviour::Finish, true, Duration::ZERO);
        r.switch.request_start().unwrap();
        tokio::time::timeout(Duration::from_secs(5), r.driver).await.unwrap().unwrap();
        assert_eq!(r.runs.load(Ordering::SeqCst), 2);
    }
}
