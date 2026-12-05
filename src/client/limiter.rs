// Limitador de taxa do PROCESSO (slice 5). Os limites da API são POR IP e valem para todos os
// personagens juntos (ação 100/min e 5000/h; dados 200/min, 2000/h e 10/s; conta 10/s). Um único
// `RateBudget` (via Arc) é dividido por todo o processo; cada request pega uma ficha antes de sair.
//
// Regra do plano: uso SUSTENTADO < 80% de cada limite. Por isso tudo fica em 79%:
//   1. token bucket (rajada curta + ritmo suave): Action 79 de capacidade, recarga 79/min; Data
//      158, 158/min; Account 7, 7/s.
//   2. guardas de janela deslizante (o teto duro): Action 7/s, 79/min, 3950/h; Data 7/s, 158/min,
//      1580/h; Account 7/s. Motivo: um token bucket sozinho deixa passar capacidade + recarga numa
//      mesma janela; a guarda garante "nunca mais que N em QUALQUER intervalo da janela", o que
//      nenhuma janela fixa do servidor consegue estourar.
//
// Justiça: cada balde tem uma fila FIFO (`tokio::sync::Mutex`, que é justa por construção) — quem
// chegou antes é servido antes; um personagem não fura a fila de outro. O estado das fichas fica
// num `std::sync::Mutex` que NUNCA atravessa um `.await` (só aritmética). A fila de um balde só
// segura quem espera NAQUELE balde: Data parado não trava Action.
//
// Ordem de locks fixa (primário → Account, nunca o inverso) em `acquire_request`: sem ciclo, sem
// deadlock. Cancelar um future que espera (timeout do refresh) só larga a vez na fila; uma ficha
// já concedida a uma request que depois é cancelada fica gasta (conservador: conta a mais).
use std::collections::VecDeque;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bucket { Action, Data, Account }

impl Bucket {
    fn idx(self) -> usize { self as usize }
    pub fn label(self) -> &'static str {
        match self { Bucket::Action => "ação", Bucket::Data => "dados", Bucket::Account => "conta" }
    }
    /// Identificador estável (ASCII) para máquinas, como `RateView.bucket`; o `label` é só do log
    /// e pode mudar de texto sem quebrar a UI.
    pub fn id(self) -> &'static str {
        match self { Bucket::Action => "action", Bucket::Data => "data", Bucket::Account => "account" }
    }
}

// Margem contra arredondamento de ponto flutuante na recarga (evita micro-sonos em laço).
const EPS: f64 = 1e-6;
// Espera acima disto vira uma linha de log (no máx. 1x/min por balde): observabilidade da folga.
const WAIT_LOG_THRESHOLD: Duration = Duration::from_secs(5);
const LOG_EVERY: Duration = Duration::from_secs(60);
// Resumo de uso (última hora + maior espera): 1x a cada 10 min.
const USAGE_LOG_EVERY: Duration = Duration::from_secs(10 * 60);
// Teto do bloqueio por Retry-After de um 429 (valor vindo de fora: não confiar sem limite).
const MAX_RETRY_AFTER_BLOCK: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3600);

// "No máximo `limit` concessões em qualquer intervalo de `span`."
struct Window {
    limit: usize,
    span: Duration,
    // PERF: VecDeque de Instants (8–16 bytes cada); a guarda de 1 h guarda até 3950 → ~60 KB no
    // pior caso. Um contador por sub-janela (aproximado) caberia em bytes, mas a exatidão vale
    // mais que memória aqui (o bot é I/O-bound; ver ADR-0004).
    grants: VecDeque<Instant>,
}

impl Window {
    fn new(limit: usize, span: Duration) -> Self { Window { limit, span, grants: VecDeque::new() } }
    fn prune(&mut self, now: Instant) {
        while self.grants.front().is_some_and(|t| now.duration_since(*t) >= self.span) {
            self.grants.pop_front();
        }
    }
    // Quanto falta até caber mais uma concessão (ZERO = cabe agora).
    fn wait(&mut self, now: Instant) -> Duration {
        self.prune(now);
        if self.grants.len() < self.limit { return Duration::ZERO; }
        // Cheia: a mais antiga sai em t+span.
        (self.grants[0] + self.span).saturating_duration_since(now)
    }
}

struct Lane {
    capacity: f64,
    per_sec: f64,
    tokens: f64,
    last: Instant,
    windows: Vec<Window>,
    // Retry-After de um 429 real: ninguém usa este balde antes disto.
    blocked_until: Option<Instant>,
    last_429_log: Option<Instant>,
    last_wait_log: Option<Instant>,
}

impl Lane {
    fn new(capacity: f64, per_sec: f64, windows: Vec<Window>) -> Self {
        Lane { capacity, per_sec, tokens: capacity, last: Instant::now(), windows, blocked_until: None, last_429_log: None, last_wait_log: None }
    }
    fn refill(&mut self, now: Instant) {
        let dt = now.duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + dt * self.per_sec).min(self.capacity);
        self.last = now;
    }
    fn hourly(&mut self, now: Instant) -> Option<&mut Window> {
        let w = self.windows.iter_mut().find(|w| w.span == HOUR)?;
        w.prune(now);
        Some(w)
    }
    // Concede (e devolve None) ou diz quanto esperar. Tudo síncrono: o lock nunca dorme.
    fn try_take(&mut self, now: Instant) -> Option<Duration> {
        self.refill(now);
        let blocked = self.blocked_until.map_or(Duration::ZERO, |t| t.saturating_duration_since(now));
        let token_wait = if self.tokens + EPS >= 1.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64((1.0 - self.tokens) / self.per_sec)
        };
        let wait = self.windows.iter_mut().map(|w| w.wait(now)).fold(token_wait.max(blocked), Duration::max);
        if wait.is_zero() {
            self.tokens = (self.tokens - 1.0).max(0.0);
            for w in &mut self.windows { w.grants.push_back(now); }
            None
        } else {
            // Nunca um sono de 0 que vira laço quente.
            Some(wait.max(Duration::from_micros(1)))
        }
    }
}

struct Slot {
    // Fila FIFO de quem espera neste balde. `()` porque o dado mora em `lane`.
    queue: tokio::sync::Mutex<()>,
    lane: std::sync::Mutex<Lane>,
}

// Resumo periódico: quando foi o último e a maior espera desde então.
#[derive(Default)]
struct Usage {
    last_log: Option<Instant>,
    max_wait: Duration,
}

/// Mede quanto do tempo de um future foi FILA do limitador (não HTTP). Uma leitura por vez
/// dentro do escopo (o refresh é sequencial): `since` marca a espera em curso.
#[derive(Default)]
pub struct WaitMeter {
    total_ns: AtomicU64,
    since: std::sync::Mutex<Option<Instant>>,
}

impl WaitMeter {
    /// Espera acumulada até `now`, contando a que ainda está em curso.
    pub fn waited(&self, now: Instant) -> Duration {
        let done = Duration::from_nanos(self.total_ns.load(Ordering::Acquire));
        let open = self.since.lock().expect("medidor envenenado").map_or(Duration::ZERO, |t| now.saturating_duration_since(t));
        done + open
    }
    fn start(&self, now: Instant) { *self.since.lock().expect("medidor envenenado") = Some(now); }
    fn stop(&self, now: Instant) {
        if let Some(t) = self.since.lock().expect("medidor envenenado").take() {
            let ns = u64::try_from(now.saturating_duration_since(t).as_nanos()).unwrap_or(u64::MAX);
            self.total_ns.fetch_add(ns, Ordering::AcqRel);
        }
    }
}

tokio::task_local! {
    static METER: Arc<WaitMeter>;
}

// Fecha a medição mesmo se o future for cancelado no meio da espera.
struct MeterGuard(Option<Arc<WaitMeter>>);
impl Drop for MeterGuard {
    fn drop(&mut self) { if let Some(m) = &self.0 { m.stop(Instant::now()); } }
}

/// Roda `fut` com `meter` medindo as esperas do limitador feitas dentro dele.
pub async fn metered<F: Future>(meter: Arc<WaitMeter>, fut: F) -> F::Output {
    METER.scope(meter, fut).await
}

/// Como `tokio::time::timeout`, mas o teto conta só o tempo FORA da fila do limitador: esperar
/// a vez de ler não é uma leitura pendurada. HTTP parado de verdade ainda estoura em `limit`.
/// Err(()) = estourou (o future é largado, como no timeout do tokio).
pub async fn timeout_excluding_limiter<F: Future>(limit: Duration, fut: F) -> Result<F::Output, ()> {
    let meter = Arc::new(WaitMeter::default());
    let fut = metered(meter.clone(), fut);
    tokio::pin!(fut);
    let start = Instant::now();
    loop {
        let deadline = start + limit + meter.waited(Instant::now());
        tokio::select! {
            out = &mut fut => return Ok(out),
            _ = tokio::time::sleep_until(deadline) => {
                // A fila pode ter crescido enquanto dormíamos: só estoura se o prazo recalculado passou.
                if Instant::now() >= start + limit + meter.waited(Instant::now()) {
                    return Err(());
                }
            }
        }
    }
}

pub struct RateBudget {
    slots: [Slot; 3],
    granted: [AtomicU64; 3],
    drained: [AtomicU64; 3],
    usage: std::sync::Mutex<Usage>,
}

impl Default for RateBudget {
    fn default() -> Self { Self::new() }
}

impl RateBudget {
    pub fn new() -> Self {
        let sec = Duration::from_secs(1);
        let min = Duration::from_secs(60);
        let slot = |lane: Lane| Slot { queue: tokio::sync::Mutex::new(()), lane: std::sync::Mutex::new(lane) };
        RateBudget {
            slots: [
                slot(Lane::new(79.0, 79.0 / 60.0, vec![Window::new(7, sec), Window::new(79, min), Window::new(3950, HOUR)])),
                slot(Lane::new(158.0, 158.0 / 60.0, vec![Window::new(7, sec), Window::new(158, min), Window::new(1580, HOUR)])),
                slot(Lane::new(7.0, 7.0, vec![Window::new(7, sec)])),
            ],
            granted: Default::default(),
            drained: Default::default(),
            usage: std::sync::Mutex::new(Usage::default()),
        }
    }

    fn lane(&self, bucket: Bucket) -> std::sync::MutexGuard<'_, Lane> {
        self.slots[bucket.idx()].lane.lock().expect("lane do limitador envenenada")
    }

    /// Espera a vez (FIFO) e uma ficha do balde `bucket`.
    pub async fn acquire(&self, bucket: Bucket) {
        let slot = &self.slots[bucket.idx()];
        let start = Instant::now();
        let meter = METER.try_with(|m| m.clone()).ok();
        if let Some(m) = &meter { m.start(start); }
        let _measure = MeterGuard(meter);
        // A vez na fila: segurada através do sono DE PROPÓSITO — é ela que dá a ordem FIFO, e só
        // bloqueia quem espera neste mesmo balde.
        let _turn = slot.queue.lock().await;
        loop {
            let wait = self.lane(bucket).try_take(Instant::now());
            match wait {
                None => break,
                Some(d) => tokio::time::sleep(d).await,
            }
        }
        drop(_measure);
        self.granted[bucket.idx()].fetch_add(1, Ordering::Relaxed);
        let now = Instant::now();
        let waited = now.duration_since(start);
        if waited >= WAIT_LOG_THRESHOLD {
            let mut lane = self.lane(bucket);
            if lane.last_wait_log.is_none_or(|t| now.duration_since(t) >= LOG_EVERY) {
                lane.last_wait_log = Some(now);
                drop(lane);
                tracing::info!(event = "rate_wait", bucket = %bucket.label(), waited_s = waited.as_secs_f64(), "limitador: balde de {} esperou {:.1}s por uma ficha", bucket.label(), waited.as_secs_f64());
            }
        }
        self.note_usage(now, waited);
    }

    // Resumo de 10 em 10 min: concessões na última hora (ação/dados, contra a guarda) e a maior
    // espera do período. O 1º acquire só arma o relógio.
    fn note_usage(&self, now: Instant, waited: Duration) {
        let due = {
            let mut u = self.usage.lock().expect("uso do limitador envenenado");
            u.max_wait = u.max_wait.max(waited);
            match u.last_log {
                None => { u.last_log = Some(now); None }
                Some(t) if now.duration_since(t) >= USAGE_LOG_EVERY => {
                    u.last_log = Some(now);
                    Some(std::mem::take(&mut u.max_wait))
                }
                Some(_) => None,
            }
        };
        if let Some(max_wait) = due {
            let (a_used, a_lim) = self.hourly_used(Bucket::Action).unwrap_or((0, 0));
            let (d_used, d_lim) = self.hourly_used(Bucket::Data).unwrap_or((0, 0));
            tracing::info!(
                event = "rate_wait", data_used = d_used, action_used = a_used, max_wait_s = max_wait.as_secs_f64(),
                "limitador: última hora — dados {d_used}/{d_lim}, ação {a_used}/{a_lim}; maior espera {:.1}s nos últimos 10 min",
                max_wait.as_secs_f64());
        }
    }

    /// Fichas de UMA request: a do balde do endpoint e, se ele não for o de conta, mais uma de
    /// Account (o limite de conta vale para toda chamada). Ordem fixa primário → Account.
    pub async fn acquire_request(&self, bucket: Bucket) {
        self.acquire(bucket).await;
        if bucket != Bucket::Account {
            self.acquire(Bucket::Account).await;
        }
    }

    /// Um 429 real sem Retry-After: zera o balde (sem rajada até recarregar).
    pub fn on_429(&self, bucket: Bucket) { self.on_429_retry_after(bucket, None) }

    /// Um 429 real: zera o balde e, com Retry-After, BLOQUEIA o balde compartilhado (todos os
    /// personagens) por esse tempo, com teto de 60 s. Loga no máx. 1x/min por balde.
    pub fn on_429_retry_after(&self, bucket: Bucket, retry_after: Option<Duration>) {
        self.drained[bucket.idx()].fetch_add(1, Ordering::Relaxed);
        let now = Instant::now();
        let log = {
            let mut lane = self.lane(bucket);
            lane.refill(now);
            lane.tokens = 0.0;
            if let Some(d) = retry_after {
                let until = now + d.min(MAX_RETRY_AFTER_BLOCK);
                lane.blocked_until = Some(lane.blocked_until.map_or(until, |t| t.max(until)));
            }
            let log = lane.last_429_log.is_none_or(|t| now.duration_since(t) >= LOG_EVERY);
            if log { lane.last_429_log = Some(now); }
            log
        };
        if log {
            let block = retry_after.map_or(String::new(), |d| format!(", bloqueado {}s (Retry-After)", d.min(MAX_RETRY_AFTER_BLOCK).as_secs()));
            tracing::warn!(event = "rate_wait", bucket = %bucket.label(), "limitador: 429 no balde de {} — balde zerado{block}, ritmo reduzido até recarregar", bucket.label());
        }
    }

    /// (usadas, guarda) da janela de 1 h do balde; None se o balde não tem janela horária.
    pub fn hourly_used(&self, bucket: Bucket) -> Option<(usize, usize)> {
        let mut lane = self.lane(bucket);
        let w = lane.hourly(Instant::now())?;
        Some((w.grants.len(), w.limit))
    }

    /// Menos de 10% da guarda horária sobrando: leituras OPCIONAIS (refresh do mercado) pulam
    /// a rodada para o essencial (estado, banco) não ficar sem ficha.
    pub fn nearly_exhausted(&self, bucket: Bucket) -> bool {
        self.hourly_used(bucket).is_some_and(|(used, limit)| (limit - used.min(limit)) * 10 < limit)
    }

    /// Parâmetros do balde: (capacidade, recarga por minuto, guardas (limite, janela)).
    pub fn caps(&self, bucket: Bucket) -> (f64, f64, Vec<(usize, Duration)>) {
        let lane = self.lane(bucket);
        (lane.capacity, lane.per_sec * 60.0, lane.windows.iter().map(|w| (w.limit, w.span)).collect())
    }

    /// Fichas concedidas até agora (observabilidade e testes).
    pub fn granted(&self, bucket: Bucket) -> u64 { self.granted[bucket.idx()].load(Ordering::Relaxed) }
    /// Quantos 429 zeraram este balde.
    pub fn drained(&self, bucket: Bucket) -> u64 { self.drained[bucket.idx()].load(Ordering::Relaxed) }

    /// Testes: `n` concessões "agora" só na janela de 1 h (simula uma hora de uso sem esperar).
    #[cfg(test)]
    pub(crate) fn record_hourly_for_test(&self, bucket: Bucket, n: usize) {
        let now = Instant::now();
        let mut lane = self.lane(bucket);
        if let Some(w) = lane.hourly(now) { w.grants.extend(std::iter::repeat_n(now, n)); }
    }

    #[cfg(test)]
    pub(crate) fn blocked_until_for_test(&self, bucket: Bucket) -> Option<Instant> { self.lane(bucket).blocked_until }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::time::Instant;

    #[test]
    fn bucket_id_is_stable_ascii_apart_from_the_log_label() {
        let ids: Vec<_> = [Bucket::Action, Bucket::Data, Bucket::Account].map(Bucket::id).into();
        assert_eq!(ids, ["action", "data", "account"]);
        assert_eq!(Bucket::Action.label(), "ação", "o rótulo do log segue em português");
    }

    // Maior número de concessões em qualquer intervalo semiaberto [t, t+span) — basta testar os
    // intervalos que começam numa concessão (o máximo sempre começa numa).
    fn max_in_window(times: &[Instant], span: Duration) -> usize {
        let mut t = times.to_vec();
        t.sort();
        (0..t.len()).map(|i| t[i..].iter().take_while(|x| **x - t[i] < span).count()).max().unwrap_or(0)
    }

    #[tokio::test(start_paused = true)]
    async fn limiter_never_exceeds_cap_per_minute_under_five_concurrent_callers() {
        let budget = Arc::new(RateBudget::new());
        let grants: Arc<Mutex<Vec<(usize, Instant)>>> = Arc::new(Mutex::new(Vec::new()));
        let t0 = Instant::now();
        let horizon = Duration::from_secs(5 * 60);
        let mut hs = Vec::new();
        for who in 0..5 {
            let (b, g) = (budget.clone(), grants.clone());
            hs.push(tokio::spawn(async move {
                // Teto de iterações: um limitador quebrado (que não espera) não pode pendurar o teste.
                for _ in 0..2_000 {
                    b.acquire(Bucket::Action).await;
                    let now = Instant::now();
                    if now - t0 >= horizon { break; }
                    g.lock().unwrap().push((who, now));
                    // Um caller real gasta tempo na request depois da ficha (aqui, 50 ms virtuais).
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }));
        }
        for h in hs { h.await.unwrap(); }
        let g = grants.lock().unwrap().clone();
        let times: Vec<Instant> = g.iter().map(|(_, t)| *t).collect();
        // Limite real da API: 100/min e (documentado) 10/s; a guarda fica em 79% (79/min, 7/s).
        assert!(max_in_window(&times, Duration::from_secs(60)) <= 79, "por minuto: {}", max_in_window(&times, Duration::from_secs(60)));
        assert!(max_in_window(&times, Duration::from_secs(1)) <= 7, "por segundo: {}", max_in_window(&times, Duration::from_secs(1)));
        // Ainda assim usa a janela (não é um limitador travado): ≥ 75/min em média.
        assert!(times.len() >= 5 * 75, "concedidas em 5 min: {}", times.len());
        // Justo: a fila FIFO reparte por igual (folga de 2 pela borda de cada janela de 1 s).
        let per: Vec<usize> = (0..5).map(|w| g.iter().filter(|(x, _)| *x == w).count()).collect();
        assert!(per.iter().max().unwrap() - per.iter().min().unwrap() <= 2, "{per:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn limiter_is_fifo_fair_across_callers() {
        let budget = Arc::new(RateBudget::new());
        budget.on_429(Bucket::Action); // balde vazio: todo mundo espera na fila
        let order: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(Vec::new()));
        let mut hs = Vec::new();
        for who in ["a", "b", "c"] {
            let (b, o) = (budget.clone(), order.clone());
            hs.push(tokio::spawn(async move {
                for _ in 0..3 {
                    b.acquire(Bucket::Action).await;
                    o.lock().unwrap().push(who);
                }
            }));
            // Deixa a task entrar na fila antes de criar a próxima (ordem de chegada conhecida).
            tokio::task::yield_now().await;
        }
        for h in hs { h.await.unwrap(); }
        assert_eq!(*order.lock().unwrap(), vec!["a", "b", "c", "a", "b", "c", "a", "b", "c"]);
    }

    #[tokio::test(start_paused = true)]
    async fn limiter_429_drains_bucket_and_pauses() {
        crate::logging::capture::start();
        let budget = RateBudget::new();
        budget.on_429(Bucket::Action);
        let t0 = Instant::now();
        budget.acquire(Bucket::Action).await;
        // 79/min = 1 ficha a cada ~760 ms; o balde cheio sumiu.
        assert!(t0.elapsed() >= Duration::from_millis(750), "{:?}", t0.elapsed());
        for _ in 0..4 { budget.acquire(Bucket::Action).await; }
        assert!(t0.elapsed() >= Duration::from_millis(3000), "sem rajada depois do 429: {:?}", t0.elapsed());
        // Outro balde intacto.
        let t1 = Instant::now();
        budget.acquire(Bucket::Data).await;
        assert_eq!(t1.elapsed(), Duration::ZERO);
        // Log no máximo 1x por minuto por balde.
        budget.on_429(Bucket::Action);
        let n = |l: &[String]| l.iter().filter(|x| x.contains("limitador") && x.contains("429")).count();
        assert_eq!(n(&crate::logging::capture::lines()), 1);
        tokio::time::advance(Duration::from_secs(61)).await;
        budget.on_429(Bucket::Action);
        assert_eq!(n(&crate::logging::capture::lines()), 1);
        assert_eq!(budget.drained(Bucket::Action), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn limiter_does_not_block_other_bucket() {
        let budget = Arc::new(RateBudget::new());
        budget.on_429(Bucket::Data);
        let b = budget.clone();
        let waiter = tokio::spawn(async move {
            for _ in 0..10 { b.acquire_request(Bucket::Data).await; }
        });
        tokio::task::yield_now().await; // o waiter está dormindo na fila do Data
        let t0 = Instant::now();
        budget.acquire_request(Bucket::Action).await;
        budget.acquire(Bucket::Account).await;
        assert_eq!(t0.elapsed(), Duration::ZERO, "Action/Account não esperam pelo Data");
        assert!(!waiter.is_finished());
        waiter.await.unwrap();
        assert!(t0.elapsed() >= Duration::from_secs(3), "o Data foi pausado: {:?}", t0.elapsed());
    }

    #[tokio::test(start_paused = true)]
    async fn limiter_burst_up_to_capacity_then_paced() {
        let budget = RateBudget::new();
        let t0 = Instant::now();
        let mut times = Vec::new();
        for _ in 0..140 {
            budget.acquire(Bucket::Action).await;
            times.push(Instant::now());
        }
        // Rajada: as 79 fichas saem no ritmo da guarda por segundo (7/s) — ~11 s, não 60 s.
        assert!(times[78] - t0 <= Duration::from_secs(12), "{:?}", times[78] - t0);
        // Depois da rajada vem o ritmo: a guarda de 79/min segura a 80ª até a 1ª sair da janela
        // (t ≥ 60 s), e daí em diante nenhuma janela de 1 s / 60 s passa da guarda.
        assert!(times[79] - t0 >= Duration::from_secs(60), "{:?}", times[79] - t0);
        assert!(max_in_window(&times, Duration::from_secs(60)) <= 79);
        assert!(max_in_window(&times, Duration::from_secs(1)) <= 7);
        // Nem com espera longa a rajada volta acima da capacidade: depois de 10 min parado, no
        // máximo 79 (fichas) — e a guarda de 1 s ainda espaça.
        tokio::time::sleep(Duration::from_secs(600)).await;
        let t2 = Instant::now();
        for _ in 0..7 { budget.acquire(Bucket::Action).await; }
        assert_eq!(t2.elapsed(), Duration::ZERO, "7 na hora após o descanso");
        assert_eq!(budget.granted(Bucket::Action), 147);
        // Account (7, 7/s; guarda 7/s): 7 na hora, a 8ª espera a 1ª sair da janela de 1 s.
        let a = RateBudget::new();
        let t1 = Instant::now();
        for _ in 0..7 { a.acquire(Bucket::Account).await; }
        assert_eq!(t1.elapsed(), Duration::ZERO);
        a.acquire(Bucket::Account).await;
        assert!(t1.elapsed() >= Duration::from_secs(1), "{:?}", t1.elapsed());
    }

    #[tokio::test(start_paused = true)]
    async fn no_deadlock_when_all_five_wait_on_the_same_bucket() {
        let budget = Arc::new(RateBudget::new());
        budget.on_429(Bucket::Data);
        budget.on_429(Bucket::Account);
        let mut hs = Vec::new();
        for i in 0..5 {
            let b = budget.clone();
            hs.push(tokio::spawn(async move {
                for k in 0..40 {
                    // Mistura: a maioria em Data, alguns Action e Account puros (ordem de locks fixa).
                    let bucket = match (i + k) % 7 { 0 => Bucket::Action, 1 => Bucket::Account, _ => Bucket::Data };
                    b.acquire_request(bucket).await;
                }
            }));
        }
        let all = async { for h in hs { h.await.unwrap(); } };
        tokio::time::timeout(Duration::from_secs(3600), all).await.expect("deadlock: os 5 não terminaram");
        // Toda request leva 1 ficha de Account (as de Account puro, só essa).
        assert_eq!(budget.granted(Bucket::Account), 200);
    }

    #[test]
    fn limiter_caps_are_79_percent_of_api_limits() {
        let b = RateBudget::new();
        let (s, m, h) = (Duration::from_secs(1), Duration::from_secs(60), Duration::from_secs(3600));
        // (capacidade, recarga por minuto, guardas). Sustentado < 80% de cada limite por IP.
        assert_eq!(b.caps(Bucket::Action), (79.0, 79.0, vec![(7, s), (79, m), (3950, h)]));
        assert_eq!(b.caps(Bucket::Data), (158.0, 158.0, vec![(7, s), (158, m), (1580, h)]));
        assert_eq!(b.caps(Bucket::Account), (7.0, 7.0 * 60.0, vec![(7, s)]));
        // Recarga nunca acima da guarda por minuto (sustentado ≤ 79%).
        for bucket in [Bucket::Action, Bucket::Data] {
            let (_, per_min, w) = b.caps(bucket);
            assert!(per_min <= w[1].0 as f64);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn retry_after_blocks_the_shared_bucket_capped_at_60s() {
        let b = RateBudget::new();
        b.on_429_retry_after(Bucket::Data, Some(Duration::from_secs(30)));
        let t0 = Instant::now();
        b.acquire(Bucket::Data).await;
        assert!(t0.elapsed() >= Duration::from_secs(30), "{:?}", t0.elapsed());
        // Retry-After absurdo: teto de 60 s.
        b.on_429_retry_after(Bucket::Data, Some(Duration::from_secs(3600)));
        let t1 = Instant::now();
        b.acquire(Bucket::Data).await;
        assert!(t1.elapsed() >= Duration::from_secs(60) && t1.elapsed() < Duration::from_secs(61), "{:?}", t1.elapsed());
        // Outro balde não é bloqueado.
        let t2 = Instant::now();
        b.on_429_retry_after(Bucket::Data, Some(Duration::from_secs(30)));
        b.acquire(Bucket::Action).await;
        assert_eq!(t2.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn usage_logged_every_ten_minutes_with_hourly_counts_and_longest_wait() {
        crate::logging::capture::start();
        let b = RateBudget::new();
        for _ in 0..3 { b.acquire_request(Bucket::Data).await; }
        b.on_429_retry_after(Bucket::Action, Some(Duration::from_secs(20)));
        b.acquire(Bucket::Action).await; // espera ~20 s
        let usage = |l: &[String]| l.iter().filter(|x| x.contains("limitador: última hora")).cloned().collect::<Vec<_>>();
        assert!(usage(&crate::logging::capture::lines()).is_empty(), "antes de 10 min, nada");
        tokio::time::advance(Duration::from_secs(10 * 60)).await;
        b.acquire(Bucket::Data).await;
        let lines = usage(&crate::logging::capture::lines());
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("dados 4/1580") && lines[0].contains("ação 1/3950"), "{}", lines[0]);
        assert!(lines[0].contains("maior espera 20."), "{}", lines[0]);
        b.acquire(Bucket::Data).await;
        assert!(usage(&crate::logging::capture::lines()).is_empty(), "1x a cada 10 min");
    }

    #[tokio::test(start_paused = true)]
    async fn wait_meter_counts_limiter_waits_inside_its_scope() {
        let b = RateBudget::new();
        b.on_429_retry_after(Bucket::Data, Some(Duration::from_secs(30)));
        let meter = Arc::new(WaitMeter::default());
        metered(meter.clone(), async {
            b.acquire_request(Bucket::Data).await;
            tokio::time::sleep(Duration::from_secs(5)).await; // "HTTP": não conta
        }).await;
        let w = meter.waited(Instant::now());
        assert!(w >= Duration::from_secs(30) && w < Duration::from_secs(31), "{w:?}");
        // Fora do escopo: nada é medido.
        b.on_429_retry_after(Bucket::Data, Some(Duration::from_secs(10)));
        b.acquire(Bucket::Data).await;
        assert!(meter.waited(Instant::now()) < Duration::from_secs(31));
        // Deadline que desconta a espera do limitador: 30 s de fila + 50 s de "HTTP" cabem em 60 s.
        b.on_429_retry_after(Bucket::Data, Some(Duration::from_secs(30)));
        let r = timeout_excluding_limiter(Duration::from_secs(60), async {
            b.acquire(Bucket::Data).await;
            tokio::time::sleep(Duration::from_secs(50)).await;
            7
        }).await;
        assert_eq!(r, Ok(7));
        // Mas HTTP pendurado ainda estoura no teto.
        let r = timeout_excluding_limiter(Duration::from_secs(60), tokio::time::sleep(Duration::from_secs(1000))).await;
        assert!(r.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn hourly_data_budget_nearly_exhausted_below_ten_percent() {
        let b = RateBudget::new();
        assert!(!b.nearly_exhausted(Bucket::Data));
        b.record_hourly_for_test(Bucket::Data, 1580 - 158);
        assert!(!b.nearly_exhausted(Bucket::Data), "exatamente 10% restante ainda não");
        b.record_hourly_for_test(Bucket::Data, 1);
        assert!(b.nearly_exhausted(Bucket::Data));
        assert!(!b.nearly_exhausted(Bucket::Action));
        tokio::time::advance(Duration::from_secs(3601)).await;
        assert!(!b.nearly_exhausted(Bucket::Data), "janela andou");
    }

    #[tokio::test(start_paused = true)]
    async fn limiter_logs_are_structured() {
        crate::logging::capture::start();
        let b = RateBudget::new();
        b.on_429_retry_after(Bucket::Action, Some(Duration::from_secs(20)));
        let r = crate::logging::capture::take();
        assert_eq!(r[0].level, tracing::Level::WARN, "{r:?}");
        assert_eq!(r[0].field("event"), Some(&serde_json::json!("rate_wait")));
        assert_eq!(r[0].field("bucket"), Some(&serde_json::json!(Bucket::Action.label())));
        b.acquire(Bucket::Action).await; // espera ~20 s
        let r = crate::logging::capture::take();
        let wait = r.iter().find(|x| x.field("waited_s").is_some()).expect("linha de espera");
        assert_eq!(wait.level, tracing::Level::INFO);
        assert_eq!(wait.field("event"), Some(&serde_json::json!("rate_wait")));
    }
}
