//! Telemetria somente-leitura para a UI: estado atual, anel de eventos recentes e broadcast.
//!
//! Os produtores (as tasks dos personagens) só tomam um lock curto e nunca esperam por um
//! cliente: um consumidor lento perde eventos (`Lagged`) e se recupera com um snapshot novo.

pub(crate) mod convert;

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use protocol::{
    AccountView, CharacterView, ControlState, CooldownView, ErrorCount, Event, EventPayload,
    GoalView, HealthView, PlannerView, RateView, RunState, Snapshot, StepInfo, SupervisorView,
};
use tokio::sync::broadcast;

/// Eventos de atividade recentes guardados para quem conecta depois (ver `is_activity`).
pub const RING_CAPACITY: usize = 20_000;
/// Folga de um receptor antes de começar a perder eventos.
pub const BUS_CAPACITY: usize = 1_024;
/// Quantos planos entram em `PlannerView.trend`.
pub const PLANNER_TREND_LEN: usize = 24;

/// Handle barato de clonar; `Default` é a telemetria desligada (todo método vira no-op).
#[derive(Debug, Clone, Default)]
pub struct Telemetry(Option<Arc<Inner>>);

#[derive(Debug)]
struct Inner {
    // PERF: um único lock para estado, anel e envio. É o que torna snapshot + inscrição
    // atômicos; locks separados por personagem reduziriam a disputa, mas com 5 tasks e poucos
    // eventos por cooldown ela é desprezível. Mutex std: seção curta, nunca atravessa .await.
    state: Mutex<State>,
}

#[derive(Debug)]
struct State {
    seq: u64,
    account: AccountView,
    characters: Vec<CharacterView>,
    planner: PlannerView,
    health: HealthView,
    control: ControlState,
    // Duas fontes de `CharacterView.stuck`: o live_loop (passo da meta fixada falhando) e o
    // planejador (pin sem caminho no plano). Separadas para um não apagar o motivo do outro; a
    // vista mostra a do loop na frente (é a mais recente e concreta) e cai na do plano.
    // PERF: HashMap com ≤ 5 entradas; Vec linear daria no mesmo.
    loop_stuck: HashMap<String, String>,
    planner_stuck: HashMap<String, String>,
    // PERF: anel `VecDeque`: descartar o mais antigo é O(1), sem deslocar os demais. Cresce
    // sob demanda até RING_CAPACITY e depois não realoca mais.
    ring: VecDeque<Event>,
    tx: broadcast::Sender<Event>,
}

// Sem braço `_`: um payload novo obriga a decidir se é histórico ou estado.
// PERF: teste de discriminante; zero alocação.
fn is_activity(payload: &EventPayload) -> bool {
    match payload {
        EventPayload::StepStarted { .. }
        | EventPayload::StepFinished { .. }
        | EventPayload::Log { .. }
        | EventPayload::AchievementEarned { .. } => true,
        EventPayload::CharacterUpdated { .. }
        | EventPayload::AccountUpdated { .. }
        | EventPayload::PlanUpdated { .. }
        | EventPayload::HealthUpdated { .. }
        | EventPayload::ControlChanged { .. } => false,
    }
}

impl State {
    fn emit(&mut self, payload: EventPayload) {
        self.seq += 1;
        let event = Event { seq: self.seq as f64, at: chrono::Utc::now().to_rfc3339(), payload };
        // O anel é histórico de ATIVIDADE. Eventos de estado continuam indo ao vivo (com o seu
        // `seq`), mas não entram nele: o snapshot já traz o estado atual, e guardá-los só
        // empurraria a atividade para fora do anel (o `seq` do anel fica com buracos).
        if is_activity(&event.payload) {
            if self.ring.len() == RING_CAPACITY {
                self.ring.pop_front();
            }
            // PERF: uma cópia para o anel e o `broadcast` ainda clona uma vez por receptor.
            // `Arc<Event>` trocaria isso por contadores atômicos, mas o tipo do fio é `Event` e
            // há no máximo um punhado de clientes.
            self.ring.push_back(event.clone());
        }
        // `send` nunca bloqueia; o erro só significa que não há ninguém ouvindo.
        let _ = self.tx.send(event);
    }

    /// Aplica `change` ao personagem e emite só se algo mudou. Nome desconhecido é ignorado.
    fn update_character(&mut self, name: &str, change: impl FnOnce(&mut CharacterView)) {
        // PERF: busca linear e clone para comparar. Com 5 personagens um mapa não ganha nada;
        // comparar campo a campo evitaria o clone, ao custo de repetir a lista de campos.
        let Some(slot) = self.characters.iter_mut().find(|c| c.name == name) else { return };
        let mut next = slot.clone();
        change(&mut next);
        if next == *slot {
            return;
        }
        *slot = next.clone();
        self.emit(EventPayload::CharacterUpdated { character: Box::new(next) });
    }

    fn emit_health(&mut self) {
        let health = self.health.clone();
        self.emit(EventPayload::HealthUpdated { health });
    }

    // Recalcula `stuck` a partir das duas fontes e emite se mudou.
    fn refresh_stuck(&mut self, name: &str) {
        let stuck = self.loop_stuck.get(name).or_else(|| self.planner_stuck.get(name)).cloned();
        self.update_character(name, |c| c.stuck = stuck);
    }

    fn knows(&self, name: &str) -> bool {
        self.characters.iter().any(|c| c.name == name)
    }

    fn snapshot(&self) -> Snapshot {
        // PERF: clona o estado e o anel inteiro (até RING_CAPACITY eventos) segurando o lock.
        // Só acontece quando um cliente conecta ou pede resync; se pesar, guardar `Arc<Event>`
        // no anel encurta bastante a seção crítica.
        Snapshot {
            seq: self.seq as f64,
            account: self.account.clone(),
            characters: self.characters.clone(),
            planner: self.planner.clone(),
            health: self.health.clone(),
            control: self.control.clone(),
            recent_events: self.ring.iter().cloned().collect(),
        }
    }
}

impl Telemetry {
    pub fn disabled() -> Self {
        Self(None)
    }

    /// `characters` são pares (nome, papel); começam com `loaded: false`.
    pub fn enabled(characters: &[(String, String)]) -> Self {
        let characters = characters
            .iter()
            .map(|(name, role)| CharacterView { name: name.clone(), role: role.clone(), ..Default::default() })
            .collect();
        // O receptor inicial é descartado: cada cliente cria o seu em `subscribe`.
        let (tx, _) = broadcast::channel(BUS_CAPACITY);
        let state = State {
            seq: 0,
            account: AccountView::default(),
            characters,
            planner: PlannerView::default(),
            health: HealthView::default(),
            control: ControlState::default(),
            loop_stuck: HashMap::new(),
            planner_stuck: HashMap::new(),
            ring: VecDeque::new(),
            tx,
        };
        Self(Some(Arc::new(Inner { state: Mutex::new(state) })))
    }

    pub fn is_enabled(&self) -> bool {
        self.0.is_some()
    }

    // `None` se desligada. Um lock envenenado é recuperado: telemetria não derruba o bot.
    fn lock(&self) -> Option<MutexGuard<'_, State>> {
        self.0.as_ref().map(|inner| inner.state.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// Snapshot + receiver, atômicos: nenhum evento perdido nem repetido entre os dois.
    pub fn subscribe(&self) -> Option<(Snapshot, broadcast::Receiver<Event>)> {
        let state = self.lock()?;
        let rx = state.tx.subscribe();
        Some((state.snapshot(), rx))
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        self.lock().map(|s| s.snapshot())
    }

    /// Atualiza o que vem do jogo; cooldown, supervisor, goal, step, stuck e role são de outros
    /// produtores e ficam como estavam.
    pub fn character(&self, view: CharacterView) {
        let Some(mut state) = self.lock() else { return };
        let name = view.name.clone();
        state.update_character(&name, |c| {
            *c = CharacterView {
                loaded: true,
                role: std::mem::take(&mut c.role),
                cooldown: c.cooldown.take(),
                supervisor: std::mem::take(&mut c.supervisor),
                goal: c.goal.take(),
                step: c.step.take(),
                stuck: c.stuck.take(),
                ..view
            };
        });
    }

    /// Motivo de travamento vindo do live_loop (None limpa só o que o loop marcou).
    pub fn character_stuck(&self, name: &str, stuck: Option<String>) {
        let Some(mut state) = self.lock() else { return };
        match stuck {
            Some(s) => state.loop_stuck.insert(name.to_string(), s),
            None => state.loop_stuck.remove(name),
        };
        state.refresh_stuck(name);
    }

    /// Motivo de travamento vindo do planejador (pin sem caminho no plano); o loop não o apaga.
    pub fn planner_stuck(&self, name: &str, stuck: Option<String>) {
        let Some(mut state) = self.lock() else { return };
        match stuck {
            Some(s) => state.planner_stuck.insert(name.to_string(), s),
            None => state.planner_stuck.remove(name),
        };
        state.refresh_stuck(name);
    }

    pub fn goal(&self, name: &str, goal: Option<GoalView>) {
        let Some(mut state) = self.lock() else { return };
        state.update_character(name, |c| c.goal = goal);
    }

    pub fn cooldown(&self, name: &str, cooldown: CooldownView, latency_ms: u32) {
        let Some(mut state) = self.lock() else { return };
        if !state.knows(name) {
            return;
        }
        state.update_character(name, |c| c.cooldown = Some(cooldown));
        if state.health.latency_ms != Some(latency_ms) {
            state.health.latency_ms = Some(latency_ms);
            state.emit_health();
        }
    }

    pub fn step_started(&self, name: &str, step: StepInfo) {
        let Some(mut state) = self.lock() else { return };
        let Some(c) = state.characters.iter_mut().find(|c| c.name == name) else { return };
        c.step = Some(step.clone());
        state.emit(EventPayload::StepStarted { character: name.to_string(), step });
    }

    /// O step guardado continua até o próximo `step_started`.
    pub fn step_finished(&self, name: &str, ok: bool, error_code: Option<u32>, message: Option<String>) {
        let Some(mut state) = self.lock() else { return };
        let Some(step) = state.characters.iter().find(|c| c.name == name).and_then(|c| c.step.clone()) else {
            return;
        };
        state.emit(EventPayload::StepFinished { character: name.to_string(), step, ok, error_code, message });
        let Some(code) = error_code else { return };
        // Ordenado por código: a saída não depende da ordem em que os erros chegaram.
        let errors = &mut state.health.errors_by_code;
        match errors.binary_search_by_key(&code, |e| e.code) {
            Ok(i) => errors[i].count += 1,
            Err(i) => errors.insert(i, ErrorCount { code, count: 1 }),
        }
        state.emit_health();
    }

    /// Fora de `Running` não há ação em andamento: cooldown e step são limpos. Parado de vez
    /// (`GivenUp`/`Finished`) ou pausado (`Paused`) também não persegue meta nem fica travado;
    /// dormindo, volta à mesma depois.
    pub fn supervisor(&self, name: &str, view: SupervisorView) {
        let Some(mut state) = self.lock() else { return };
        if matches!(view.state, RunState::Paused | RunState::GivenUp | RunState::Finished) {
            state.loop_stuck.remove(name);
            state.planner_stuck.remove(name);
        }
        state.update_character(name, |c| {
            if view.state != RunState::Running {
                c.cooldown = None;
                c.step = None;
            }
            if matches!(view.state, RunState::Paused | RunState::GivenUp | RunState::Finished) {
                c.goal = None;
                c.stuck = None;
            }
            c.supervisor = view;
        });
    }

    pub fn account(&self, view: AccountView) {
        let Some(mut state) = self.lock() else { return };
        if state.account == view {
            return;
        }
        state.account = view.clone();
        state.emit(EventPayload::AccountUpdated { account: view });
    }

    /// `trend` é daqui (o que vier em `view` é descartado): cada plano novo acrescenta o seu
    /// `planned_points_per_hour`; plano igual ao guardado não acrescenta nem emite.
    pub fn planner(&self, mut view: PlannerView) {
        let Some(mut state) = self.lock() else { return };
        // PERF: copia a tendência (até 24 f64) para comparar o resto, mesmo sem mudança.
        view.trend.clone_from(&state.planner.trend);
        if state.planner == view {
            return;
        }
        view.trend.push(view.planned_points_per_hour);
        // PERF: `drain` do início desloca os demais; com 24 itens um `VecDeque` não ganha nada.
        let excess = view.trend.len().saturating_sub(PLANNER_TREND_LEN);
        view.trend.drain(..excess);
        // PERF: o ranking inteiro é clonado para o estado e para o evento; só muda quando o
        // planner recalcula, então não compensa compartilhar via `Arc`.
        state.planner = view.clone();
        state.emit(EventPayload::PlanUpdated { planner: Box::new(view) });
    }

    pub fn rate(&self, rate: Vec<RateView>) {
        let Some(mut state) = self.lock() else { return };
        if state.health.rate == rate {
            return;
        }
        state.health.rate = rate;
        state.emit_health();
    }

    pub fn log(&self, character: Option<&str>, line: &str) {
        let Some(mut state) = self.lock() else { return };
        // PERF: aloca duas Strings dentro do lock; montá-las antes encurtaria a seção, mas
        // obrigaria a alocar mesmo com a telemetria desligada ou a checar duas vezes.
        state.emit(EventPayload::Log { character: character.map(str::to_string), line: line.to_string() });
    }

    pub fn achievement(&self, code: &str, points: u32) {
        let Some(mut state) = self.lock() else { return };
        state.emit(EventPayload::AchievementEarned { code: code.to_string(), points });
    }

    pub fn control_changed(&self, control: ControlState) {
        let Some(mut state) = self.lock() else { return };
        if state.control == control {
            return;
        }
        state.control = control.clone();
        state.emit(EventPayload::ControlChanged { control });
    }
}

// Mesmo mecanismo do `live_log::with_character`: o par vive num `task_local`, então o código
// fundo da pilha emite telemetria sem recebê-la por parâmetro.
tokio::task_local! {
    static CURRENT: (Telemetry, String);
}

/// Roda `fut` com (telemetria, personagem) correntes.
pub async fn scope<F: Future>(t: Telemetry, name: &str, fut: F) -> F::Output {
    CURRENT.scope((t, name.to_string()), fut).await
}

/// Chama `f` se houver escopo; fora dele, nada.
pub fn current(f: impl FnOnce(&Telemetry, &str)) {
    // PERF: `try_with` só empresta o par, sem clonar o Arc nem o nome.
    let _ = CURRENT.try_with(|(t, name)| f(t, name));
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::*;
    use tokio::sync::broadcast::error::TryRecvError;

    fn fleet() -> Telemetry {
        Telemetry::enabled(&[("A".into(), "fighter".into()), ("B".into(), "miner".into())])
    }

    fn step() -> StepInfo {
        StepInfo { tick: 1, kind: StepKind::Fight, label: "lutar".into(), decision: "d".into() }
    }

    fn cooldown() -> CooldownView {
        CooldownView { expires_at: "2026-11-28T00:00:00Z".into(), total_seconds: 5, reason: "fight".into() }
    }

    #[test]
    fn disabled_telemetry_is_noop_and_has_no_snapshot() {
        let t = Telemetry::disabled();
        t.log(None, "x");
        assert!(!t.is_enabled());
        assert!(!Telemetry::default().is_enabled());
        assert_eq!(t.snapshot(), None);
        assert!(t.subscribe().is_none());
    }

    #[test]
    fn fresh_snapshot_lists_configured_characters_unloaded() {
        let snap = fleet().snapshot().unwrap();
        let names: Vec<_> = snap.characters.iter().map(|c| (c.name.as_str(), c.role.as_str())).collect();
        assert_eq!(names, [("A", "fighter"), ("B", "miner")]);
        for c in &snap.characters {
            assert!(!c.loaded);
            assert!(c.goal.is_none() && c.step.is_none() && c.cooldown.is_none());
        }
        assert!(snap.planner.ranked.is_empty());
        assert_eq!(snap.seq, 0.0);
    }

    #[test]
    fn events_are_sequenced_and_follow_the_snapshot_without_gaps() {
        let t = fleet();
        t.log(None, "1");
        let (snap, mut rx) = t.subscribe().unwrap();
        t.log(Some("A"), "2");
        assert_eq!(snap.seq, 1.0);
        assert_eq!(snap.recent_events.len(), 1);
        let ev = rx.try_recv().unwrap();
        assert_eq!(ev.seq, 2.0);
        assert_eq!(ev.payload, EventPayload::Log { character: Some("A".into()), line: "2".into() });
        assert!(chrono::DateTime::parse_from_rfc3339(&ev.at).is_ok(), "{}", ev.at);
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn unchanged_updates_emit_nothing() {
        let t = fleet();
        let seq = || t.snapshot().unwrap().seq;

        let account = AccountView { account: "acc".into(), ..Default::default() };
        t.account(account.clone());
        t.account(account);
        assert_eq!(seq(), 1.0);

        let goal = GoalView { achievement: "g".into(), ..Default::default() };
        t.goal("A", Some(goal.clone()));
        t.goal("A", Some(goal));
        assert_eq!(seq(), 2.0);

        let view = CharacterView { name: "A".into(), level: 3, ..Default::default() };
        t.character(view.clone());
        t.character(view);
        assert_eq!(seq(), 3.0);

        let planner = PlannerView { plan_ms: 7, ..Default::default() };
        t.planner(planner.clone());
        t.planner(planner);
        assert_eq!(seq(), 4.0);

        let rate = vec![RateView { bucket: "action".into(), used: 1, limit: 2 }];
        t.rate(rate.clone());
        t.rate(rate);
        assert_eq!(seq(), 5.0);

        let sup = SupervisorView { restarts_last_hour: 1, ..Default::default() };
        t.supervisor("A", sup.clone());
        t.supervisor("A", sup);
        assert_eq!(seq(), 6.0);
    }

    #[test]
    fn planner_trend_appends_per_new_plan_and_is_bounded() {
        let plan = |i: u32| PlannerView { generation: i.into(), planned_points_per_hour: i.into(), ..Default::default() };

        let t = fleet();
        let (_, mut rx) = t.subscribe().unwrap();
        t.planner(plan(1));
        t.planner(plan(1));
        assert_eq!(t.snapshot().unwrap().planner.trend, [1.0]);
        assert!(rx.try_recv().is_ok());
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));

        for i in 2..=30 {
            t.planner(plan(i));
        }
        let trend = t.snapshot().unwrap().planner.trend;
        assert_eq!(trend.len(), PLANNER_TREND_LEN);
        assert_eq!((trend[0], trend[PLANNER_TREND_LEN - 1]), (7.0, 30.0));
    }

    #[test]
    fn character_keeps_fields_owned_by_other_producers() {
        let t = fleet();
        t.goal("A", Some(GoalView::default()));
        t.cooldown("A", cooldown(), 40);
        t.step_started("A", step());
        t.supervisor("A", SupervisorView { restarts_last_hour: 2, ..Default::default() });
        t.character(CharacterView { name: "A".into(), level: 9, ..Default::default() });

        let snap = t.snapshot().unwrap();
        let a = &snap.characters[0];
        assert!(a.loaded);
        assert_eq!((a.level, a.role.as_str()), (9, "fighter"));
        assert_eq!(a.cooldown, Some(cooldown()));
        assert_eq!(a.goal, Some(GoalView::default()));
        assert_eq!(a.step, Some(step()));
        assert_eq!(a.supervisor.restarts_last_hour, 2);
        assert_eq!(snap.health.latency_ms, Some(40));
    }

    #[test]
    fn health_changes_are_broadcast() {
        let t = fleet();
        t.step_started("A", step());
        let (_, mut rx) = t.subscribe().unwrap();
        t.step_finished("A", false, Some(499), Some("cooldown".into()));

        assert_eq!(
            rx.try_recv().unwrap().payload,
            EventPayload::StepFinished {
                character: "A".into(),
                step: step(),
                ok: false,
                error_code: Some(499),
                message: Some("cooldown".into()),
            }
        );
        let health = t.snapshot().unwrap().health;
        assert_eq!(rx.try_recv().unwrap().payload, EventPayload::HealthUpdated { health });
    }

    #[test]
    fn updates_for_unknown_names_and_finish_without_step_are_ignored() {
        let t = fleet();
        t.character(CharacterView { name: "Z".into(), ..Default::default() });
        t.goal("Z", Some(GoalView::default()));
        t.cooldown("Z", cooldown(), 40);
        t.step_started("Z", step());
        t.step_finished("Z", false, Some(499), None);
        t.supervisor("Z", SupervisorView { state: RunState::Sleeping, ..Default::default() });
        t.step_finished("A", false, Some(499), None);

        let snap = t.snapshot().unwrap();
        assert_eq!(snap.seq, 0.0);
        assert_eq!(snap.characters.len(), 2);
        assert_eq!(snap.health, HealthView::default());
    }

    #[test]
    fn ring_is_bounded() {
        let t = fleet();
        for i in 0..RING_CAPACITY + 5 {
            t.log(None, &i.to_string());
        }
        let snap = t.snapshot().unwrap();
        assert_eq!(snap.recent_events.len(), RING_CAPACITY);
        assert_eq!(snap.recent_events[0].seq, 6.0);
    }

    #[test]
    fn lagged_receiver_errors_instead_of_blocking_producer() {
        let t = fleet();
        let (_, mut rx) = t.subscribe().unwrap();
        for _ in 0..BUS_CAPACITY + 10 {
            t.log(None, "x");
        }
        assert!(matches!(rx.try_recv(), Err(TryRecvError::Lagged(_))));
    }

    #[test]
    fn leaving_running_clears_cooldown_and_step() {
        let t = fleet();
        t.cooldown("A", cooldown(), 40);
        t.step_started("A", step());
        t.supervisor("A", SupervisorView { state: RunState::Sleeping, ..Default::default() });

        let a = &t.snapshot().unwrap().characters[0];
        assert_eq!(a.supervisor.state, RunState::Sleeping);
        assert!(a.cooldown.is_none() && a.step.is_none());
    }

    #[test]
    fn stopping_for_good_also_clears_the_goal() {
        let t = fleet();
        t.goal("A", Some(GoalView::default()));
        t.supervisor("A", SupervisorView { state: RunState::Sleeping, ..Default::default() });
        assert!(t.snapshot().unwrap().characters[0].goal.is_some(), "dormindo volta à mesma meta");
        for state in [RunState::GivenUp, RunState::Finished] {
            t.goal("A", Some(GoalView::default()));
            t.supervisor("A", SupervisorView { state, ..Default::default() });
            assert!(t.snapshot().unwrap().characters[0].goal.is_none(), "{state:?}");
        }
    }

    #[test]
    fn ring_keeps_only_activity_but_state_events_are_still_broadcast() {
        let t = fleet();
        let (_, mut rx) = t.subscribe().unwrap();
        t.log(None, "1");
        t.account(AccountView { account: "acc".into(), ..Default::default() });
        t.character(CharacterView { name: "A".into(), level: 2, ..Default::default() });
        t.planner(PlannerView { plan_ms: 3, ..Default::default() });
        t.rate(vec![RateView { bucket: "action".into(), used: 1, limit: 2 }]);
        t.step_started("A", step());
        t.step_finished("A", true, None, None);
        t.achievement("x", 1);

        let snap = t.snapshot().unwrap();
        assert_eq!(snap.seq, 8.0, "seq continua sendo o último emitido");
        let kept: Vec<f64> = snap.recent_events.iter().map(|e| e.seq).collect();
        assert_eq!(kept, [1.0, 6.0, 7.0, 8.0]);
        let live: Vec<f64> = std::iter::from_fn(|| rx.try_recv().ok()).map(|e| e.seq).collect();
        assert_eq!(live, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
    }

    #[test]
    fn failed_steps_are_counted_by_code() {
        let t = fleet();
        t.step_started("A", step());
        t.step_finished("A", false, Some(499), None);
        t.step_finished("A", false, Some(499), Some("de novo".into()));

        let snap = t.snapshot().unwrap();
        assert_eq!(snap.health.errors_by_code, [ErrorCount { code: 499, count: 2 }]);
        assert_eq!(snap.characters[0].step, Some(step()));
    }

    #[test]
    fn control_changed_updates_snapshot_and_is_not_activity() {
        let t = fleet();
        let (initial, mut rx) = t.subscribe().unwrap();
        assert_eq!(initial.control, ControlState::default());

        let control = ControlState {
            pins: vec![PinView { character: "A".into(), achievement: "hunter".into(), objective: 0 }],
            skips: vec![],
            paused: vec!["B".into()],
        };
        t.control_changed(control.clone());
        // Sem mudança não emite novamente.
        t.control_changed(control.clone());

        let snap = t.snapshot().unwrap();
        assert_eq!(snap.control, control);
        assert_eq!(snap.seq, 1.0);
        assert!(snap.recent_events.is_empty(), "ControlChanged é estado, não atividade");
        assert_eq!(rx.try_recv().unwrap().payload, EventPayload::ControlChanged { control });
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn character_stuck_updates_and_survives_character_refresh() {
        let t = fleet();
        let (_, mut rx) = t.subscribe().unwrap();

        t.character_stuck("A", Some("sem progresso".into()));
        t.character_stuck("A", Some("sem progresso".into()));
        assert_eq!(t.snapshot().unwrap().characters[0].stuck.as_deref(), Some("sem progresso"));
        assert!(matches!(rx.try_recv().unwrap().payload, EventPayload::CharacterUpdated { .. }));
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));

        // Atualização vinda do jogo não pode apagar `stuck`.
        t.character(CharacterView { name: "A".into(), level: 5, ..Default::default() });
        assert_eq!(t.snapshot().unwrap().characters[0].stuck.as_deref(), Some("sem progresso"));

        t.character_stuck("A", None);
        assert_eq!(t.snapshot().unwrap().characters[0].stuck, None);
    }

    #[test]
    fn planner_stuck_is_a_separate_source_the_loop_cannot_wipe() {
        let t = fleet();
        let stuck = |t: &Telemetry| t.snapshot().unwrap().characters[0].stuck.clone();
        t.planner_stuck("A", Some("fixação sem caminho no plano: x".into()));
        assert_eq!(stuck(&t).as_deref(), Some("fixação sem caminho no plano: x"));
        // O loop limpa o que ELE marcou (ex.: no início da execução): o motivo do plano fica.
        t.character_stuck("A", None);
        assert_eq!(stuck(&t).as_deref(), Some("fixação sem caminho no plano: x"));
        // Motivo do loop, quando há, aparece na frente; ao limpar, volta o do plano.
        t.character_stuck("A", Some("recusado".into()));
        assert_eq!(stuck(&t).as_deref(), Some("recusado"));
        t.character_stuck("A", None);
        assert_eq!(stuck(&t).as_deref(), Some("fixação sem caminho no plano: x"));
        t.planner_stuck("A", None);
        assert_eq!(stuck(&t), None);
        // Pausa limpa as duas fontes.
        t.planner_stuck("A", Some("p".into()));
        t.character_stuck("A", Some("l".into()));
        t.supervisor("A", SupervisorView { state: RunState::Paused, ..Default::default() });
        assert_eq!(stuck(&t), None);
        t.character_stuck("A", None);
        assert_eq!(stuck(&t), None, "pausa esqueceu também o motivo do plano");
    }

    #[test]
    fn pausing_clears_cooldown_step_goal_and_stuck() {
        let t = fleet();
        t.cooldown("A", cooldown(), 40);
        t.step_started("A", step());
        t.goal("A", Some(GoalView::default()));
        t.character_stuck("A", Some("sem passo possível".into()));

        t.supervisor("A", SupervisorView { state: RunState::Paused, ..Default::default() });

        let a = &t.snapshot().unwrap().characters[0];
        assert_eq!(a.supervisor.state, RunState::Paused);
        assert!(a.cooldown.is_none());
        assert!(a.step.is_none());
        assert!(a.goal.is_none(), "personagem pausado não persegue meta");
        assert!(a.stuck.is_none(), "personagem pausado não fica marcado como travado");
    }

    #[test]
    fn achievements_are_events() {
        let t = fleet();
        let (_, mut rx) = t.subscribe().unwrap();
        t.achievement("first_blood", 5);
        assert_eq!(
            rx.try_recv().unwrap().payload,
            EventPayload::AchievementEarned { code: "first_blood".into(), points: 5 }
        );
    }

    #[tokio::test]
    async fn scope_makes_telemetry_current_only_inside() {
        let t = fleet();
        let mut calls = 0;
        current(|_, _| calls += 1);
        scope(t.clone(), "A", async {
            tokio::task::yield_now().await;
            current(|t, name| {
                calls += 1;
                t.log(Some(name), "dentro");
            });
        })
        .await;
        current(|_, _| calls += 1);

        assert_eq!(calls, 1);
        let events = t.snapshot().unwrap().recent_events;
        assert_eq!(events[0].payload, EventPayload::Log { character: Some("A".into()), line: "dentro".into() });
    }
}
