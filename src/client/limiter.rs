// Limitador de taxa do PROCESSO (slice 5). Os limites da API são POR IP e valem para todos os
// personagens juntos (ação 100/min e 5000/h; dados 200/min, 2000/h e 10/s; conta 10/s). Um único
// `RateBudget` (via Arc) é dividido por todo o processo; cada request pega uma ficha antes de sair.
//
// Cada balde tem duas camadas:
//   1. token bucket (a decisão do plano): Action 80 de capacidade, recarga 100/min; Data 160,
//      200/min; Account 8, 10/s. Dá rajada curta e ritmo suave depois.
//   2. guardas de janela deslizante ABAIXO do limite real (9/s, 90/min, 4500/h para ação;
//      9/s, 180/min, 1800/h para dados; 9/s para conta). Motivo: um token bucket sozinho deixa
//      passar capacidade + recarga numa mesma janela (80 + 100 = 180 num minuto); a guarda
//      garante "nunca mais que N em QUALQUER intervalo da janela", o que nenhuma janela fixa do
//      servidor consegue estourar.
//
// Justiça: cada balde tem uma fila FIFO (`tokio::sync::Mutex`, que é justa por construção) — quem
// chegou antes é servido antes; um personagem não fura a fila de outro. O estado das fichas fica
// num `std::sync::Mutex` que NUNCA atravessa um `.await` (só aritmética). A fila de um balde só
// segura quem espera NAQUELE balde: Data parado não trava Action.
//
// Ordem de locks fixa (primário → Account, nunca o inverso) em `acquire_request`: sem ciclo, sem
// deadlock. Cancelar um future que espera (timeout do refresh) só larga a vez na fila — nenhuma
// ficha é gasta.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bucket { Action, Data, Account }

impl Bucket {
    fn idx(self) -> usize { self as usize }
    fn label(self) -> &'static str {
        match self { Bucket::Action => "ação", Bucket::Data => "dados", Bucket::Account => "conta" }
    }
}

// Margem contra arredondamento de ponto flutuante na recarga (evita micro-sonos em laço).
const EPS: f64 = 1e-6;
// Espera acima disto vira uma linha de log (no máx. 1x/min por balde): observabilidade da folga.
const WAIT_LOG_THRESHOLD: Duration = Duration::from_secs(5);
const LOG_EVERY: Duration = Duration::from_secs(60);

// "No máximo `limit` concessões em qualquer intervalo de `span`."
struct Window {
    limit: usize,
    span: Duration,
    // PERF: VecDeque de Instants (8–16 bytes cada); a guarda de 1 h guarda até 4500 → ~70 KB no
    // pior caso. Um contador por sub-janela (aproximado) caberia em bytes, mas a exatidão vale
    // mais que memória aqui (o bot é I/O-bound; ver ADR-0004).
    grants: VecDeque<Instant>,
}

impl Window {
    fn new(limit: usize, span: Duration) -> Self { Window { limit, span, grants: VecDeque::new() } }
    // Quanto falta até caber mais uma concessão (ZERO = cabe agora).
    fn wait(&mut self, now: Instant) -> Duration {
        while self.grants.front().is_some_and(|t| now.duration_since(*t) >= self.span) {
            self.grants.pop_front();
        }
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
    last_429_log: Option<Instant>,
    last_wait_log: Option<Instant>,
}

impl Lane {
    fn new(capacity: f64, per_sec: f64, windows: Vec<Window>) -> Self {
        Lane { capacity, per_sec, tokens: capacity, last: Instant::now(), windows, last_429_log: None, last_wait_log: None }
    }
    fn refill(&mut self, now: Instant) {
        let dt = now.duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + dt * self.per_sec).min(self.capacity);
        self.last = now;
    }
    // Concede (e devolve None) ou diz quanto esperar. Tudo síncrono: o lock nunca dorme.
    fn try_take(&mut self, now: Instant) -> Option<Duration> {
        self.refill(now);
        let token_wait = if self.tokens + EPS >= 1.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64((1.0 - self.tokens) / self.per_sec)
        };
        let wait = self.windows.iter_mut().map(|w| w.wait(now)).fold(token_wait, Duration::max);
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

pub struct RateBudget {
    slots: [Slot; 3],
    granted: [AtomicU64; 3],
    drained: [AtomicU64; 3],
}

impl Default for RateBudget {
    fn default() -> Self { Self::new() }
}

impl RateBudget {
    pub fn new() -> Self {
        let sec = Duration::from_secs(1);
        let min = Duration::from_secs(60);
        let hour = Duration::from_secs(3600);
        let slot = |lane: Lane| Slot { queue: tokio::sync::Mutex::new(()), lane: std::sync::Mutex::new(lane) };
        RateBudget {
            slots: [
                slot(Lane::new(80.0, 100.0 / 60.0, vec![Window::new(9, sec), Window::new(90, min), Window::new(4500, hour)])),
                slot(Lane::new(160.0, 200.0 / 60.0, vec![Window::new(9, sec), Window::new(180, min), Window::new(1800, hour)])),
                slot(Lane::new(8.0, 10.0, vec![Window::new(9, sec)])),
            ],
            granted: Default::default(),
            drained: Default::default(),
        }
    }

    /// Espera a vez (FIFO) e uma ficha do balde `bucket`.
    pub async fn acquire(&self, bucket: Bucket) {
        let slot = &self.slots[bucket.idx()];
        // A vez na fila: segurada através do sono DE PROPÓSITO — é ela que dá a ordem FIFO, e só
        // bloqueia quem espera neste mesmo balde.
        let _turn = slot.queue.lock().await;
        let start = Instant::now();
        loop {
            let wait = slot.lane.lock().expect("lane do limitador envenenada").try_take(Instant::now());
            match wait {
                None => break,
                Some(d) => tokio::time::sleep(d).await,
            }
        }
        self.granted[bucket.idx()].fetch_add(1, Ordering::Relaxed);
        let waited = start.elapsed();
        if waited >= WAIT_LOG_THRESHOLD {
            let now = Instant::now();
            let mut lane = slot.lane.lock().expect("lane do limitador envenenada");
            if lane.last_wait_log.is_none_or(|t| now.duration_since(t) >= LOG_EVERY) {
                lane.last_wait_log = Some(now);
                drop(lane);
                crate::live_log::log_line(&format!("limitador: balde de {} esperou {:.1}s por uma ficha", bucket.label(), waited.as_secs_f64()));
            }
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

    /// Um 429 real: zera o balde (sem rajada até recarregar) e loga no máx. 1x/min por balde.
    pub fn on_429(&self, bucket: Bucket) {
        self.drained[bucket.idx()].fetch_add(1, Ordering::Relaxed);
        let now = Instant::now();
        let log = {
            let mut lane = self.slots[bucket.idx()].lane.lock().expect("lane do limitador envenenada");
            lane.refill(now);
            lane.tokens = 0.0;
            let log = lane.last_429_log.is_none_or(|t| now.duration_since(t) >= LOG_EVERY);
            if log { lane.last_429_log = Some(now); }
            log
        };
        if log {
            crate::live_log::log_line(&format!("limitador: 429 no balde de {} — balde zerado, ritmo reduzido até recarregar", bucket.label()));
        }
    }

    /// Fichas concedidas até agora (observabilidade e testes).
    pub fn granted(&self, bucket: Bucket) -> u64 { self.granted[bucket.idx()].load(Ordering::Relaxed) }
    /// Quantos 429 zeraram este balde.
    pub fn drained(&self, bucket: Bucket) -> u64 { self.drained[bucket.idx()].load(Ordering::Relaxed) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::time::Instant;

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
        // Limite real da API: 100/min e (documentado) 10/s; a guarda fica abaixo (90/min, 9/s).
        assert!(max_in_window(&times, Duration::from_secs(60)) <= 90, "por minuto: {}", max_in_window(&times, Duration::from_secs(60)));
        assert!(max_in_window(&times, Duration::from_secs(1)) <= 9, "por segundo: {}", max_in_window(&times, Duration::from_secs(1)));
        // Ainda assim usa a janela (não é um limitador travado): ≥ 80/min em média.
        assert!(times.len() >= 5 * 80, "concedidas em 5 min: {}", times.len());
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
        crate::live_log::take_captured();
        let budget = RateBudget::new();
        budget.on_429(Bucket::Action);
        let t0 = Instant::now();
        budget.acquire(Bucket::Action).await;
        // 100/min = 1 ficha a cada 600 ms; o balde cheio (80) sumiu.
        assert!(t0.elapsed() >= Duration::from_millis(600), "{:?}", t0.elapsed());
        for _ in 0..4 { budget.acquire(Bucket::Action).await; }
        assert!(t0.elapsed() >= Duration::from_millis(3000), "sem rajada depois do 429: {:?}", t0.elapsed());
        // Outro balde intacto.
        let t1 = Instant::now();
        budget.acquire(Bucket::Data).await;
        assert_eq!(t1.elapsed(), Duration::ZERO);
        // Log no máximo 1x por minuto por balde.
        budget.on_429(Bucket::Action);
        let n = |l: &[String]| l.iter().filter(|x| x.contains("limitador") && x.contains("429")).count();
        assert_eq!(n(&crate::live_log::take_captured()), 1);
        tokio::time::advance(Duration::from_secs(61)).await;
        budget.on_429(Bucket::Action);
        assert_eq!(n(&crate::live_log::take_captured()), 1);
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
        // Rajada: as 80 fichas saem no ritmo da guarda por segundo (9/s) — ~9 s, não 48 s.
        assert!(times[79] - t0 <= Duration::from_secs(9), "{:?}", times[79] - t0);
        // Depois da rajada vem o ritmo: a guarda de 90/min segura a 91ª até a 1ª sair da janela
        // (t ≥ 60 s), e daí em diante nenhuma janela de 1 s / 60 s passa da guarda.
        assert!(times[90] - t0 >= Duration::from_secs(60), "{:?}", times[90] - t0);
        assert!(max_in_window(&times, Duration::from_secs(60)) <= 90);
        assert!(max_in_window(&times, Duration::from_secs(1)) <= 9);
        // Nem com espera longa a rajada volta acima da capacidade: depois de 10 min parado, no
        // máximo 80 (fichas) — e a guarda de 1 s ainda espaça.
        tokio::time::sleep(Duration::from_secs(600)).await;
        let t2 = Instant::now();
        for _ in 0..9 { budget.acquire(Bucket::Action).await; }
        assert_eq!(t2.elapsed(), Duration::ZERO, "9 na hora após o descanso");
        assert_eq!(budget.granted(Bucket::Action), 149);
        // Account (8, 10/s): 8 na hora, a 9ª espera.
        let a = RateBudget::new();
        let t1 = Instant::now();
        for _ in 0..8 { a.acquire(Bucket::Account).await; }
        assert_eq!(t1.elapsed(), Duration::ZERO);
        a.acquire(Bucket::Account).await;
        assert!(t1.elapsed() >= Duration::from_millis(100), "{:?}", t1.elapsed());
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
}
