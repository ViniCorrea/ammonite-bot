// O lado que o bot enxerga: `History` envia por um canal limitado a UMA thread que grava.
// `record` nunca espera o disco.
//
// Thread própria, não task do tokio: o SQLite é síncrono e prenderia um worker do runtime.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::history::store::Store;
use crate::history::Record;

/// Registros por transação.
const BATCH: usize = 256;

pub struct Options {
    /// Registros em espera no canal (e, numa falha de escrita, retidos pela thread).
    pub capacity: usize,
    /// Quanto o SQLite espera outro processo soltar o banco.
    pub busy_timeout: Duration,
}

impl Default for Options {
    fn default() -> Options {
        Options { capacity: 1024, busy_timeout: Duration::from_secs(5) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    /// A última gravação falhou, ou algum registro foi perdido desde o boot.
    Degraded,
    /// O banco não abriu.
    Unavailable,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Degraded => "degraded",
            Status::Unavailable => "unavailable",
        }
    }
}

/// O que `GET /api/history` conta sobre a gravação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    pub status: Status,
    /// Falha ainda em curso (ou o motivo de o banco não ter aberto).
    pub last_error: Option<String>,
    /// `None` = nada gravado desde o boot.
    pub last_write_ms: Option<i64>,
    pub dropped: u64,
}

impl From<Status> for protocol::HistoryStatus {
    fn from(s: Status) -> protocol::HistoryStatus {
        match s {
            Status::Ok => protocol::HistoryStatus::Ok,
            Status::Degraded => protocol::HistoryStatus::Degraded,
            Status::Unavailable => protocol::HistoryStatus::Unavailable,
        }
    }
}

#[derive(Default)]
struct Health {
    write_failed: AtomicBool,
    dropped: AtomicU64,
    // 0 = nada gravado ainda.
    last_write_ms: AtomicI64,
    last_error: Mutex<Option<String>>,
}

impl Health {
    fn set_error(&self, error: Option<String>) {
        *self.last_error.lock().unwrap_or_else(PoisonError::into_inner) = error;
    }

    fn drop_records(&self, n: u64) {
        if n > 0 && self.dropped.fetch_add(n, Ordering::Relaxed) == 0 {
            tracing::warn!(event = "history", "histórico: registros descartados — o disco não acompanha");
        }
    }
}

struct Running {
    // `None` depois do `close`.
    // PERF: lock sem disputa a cada registro (~0,2/s); só existe para o `close` soltar o canal.
    sender: Mutex<Option<SyncSender<Record>>>,
    // Nada é enviado: desconecta quando a thread termina.
    done: Mutex<Receiver<()>>,
}

struct Shared {
    path: PathBuf,
    // `None` = o banco não abriu.
    running: Option<Running>,
    health: Arc<Health>,
}

/// Handle barato de clonar. O default é desligado (testes e comandos avulsos).
#[derive(Clone, Default)]
pub struct History(Option<Arc<Shared>>);

impl std::fmt::Debug for History {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("History").field(&self.status()).finish()
    }
}

// Sem a season (versão do servidor ilegível no boot): continua no arquivo da maior já gravada.
fn latest_season(dir: &Path) -> Option<i64> {
    std::fs::read_dir(dir).ok()?.filter_map(|e| {
        let name = e.ok()?.file_name().into_string().ok()?;
        name.strip_prefix("history-s")?.strip_suffix(".db")?.parse::<i64>().ok()
    }).max()
}

fn db_path(dir: &Path, season: Option<i64>) -> PathBuf {
    match season.or_else(|| latest_season(dir)) {
        Some(n) => dir.join(format!("history-s{n}.db")),
        None => dir.join("history.db"),
    }
}

impl History {
    /// Nunca falha: um banco que não abre deixa o histórico `Unavailable` e o bot segue.
    pub fn open(dir: &Path, season: Option<i64>) -> History {
        History::open_with(dir, season, Options::default())
    }

    pub fn open_with(dir: &Path, season: Option<i64>, options: Options) -> History {
        let health = Arc::new(Health::default());
        let path = db_path(dir, season);
        let running = match start(path.clone(), options, health.clone()) {
            Ok(running) => Some(running),
            Err(e) => {
                tracing::error!(event = "history", error = %e, "histórico: desligado, o bot segue sem gravar — {e}");
                health.set_error(Some(e));
                None
            }
        };
        History(Some(Arc::new(Shared { path, running, health })))
    }

    /// Há uma thread recebendo registros? (para não montar registro à toa)
    pub fn enabled(&self) -> bool {
        self.0.as_ref().is_some_and(|s| s.running.is_some())
    }

    pub fn record(&self, record: Record) {
        let Some(shared) = &self.0 else { return };
        let Some(running) = &shared.running else { return };
        let sender = running.sender.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(sender) = sender.as_ref() else { return };
        match sender.try_send(record) {
            Ok(()) => {}
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => shared.health.drop_records(1),
        }
    }

    /// `None` = desligado.
    pub fn status(&self) -> Option<Status> {
        let shared = self.0.as_ref()?;
        Some(if shared.running.is_none() {
            Status::Unavailable
        } else if shared.health.write_failed.load(Ordering::Relaxed) || shared.health.dropped.load(Ordering::Relaxed) > 0 {
            Status::Degraded
        } else {
            Status::Ok
        })
    }

    /// O arquivo desta season; `None` = desligado.
    pub fn path(&self) -> Option<PathBuf> {
        self.0.as_ref().map(|s| s.path.clone())
    }

    pub fn details(&self) -> Option<Details> {
        let status = self.status()?;
        let health = &self.0.as_ref()?.health;
        let last_write = health.last_write_ms.load(Ordering::Relaxed);
        Some(Details {
            status,
            last_error: health.last_error.lock().unwrap_or_else(PoisonError::into_inner).clone(),
            last_write_ms: (last_write != 0).then_some(last_write),
            dropped: health.dropped.load(Ordering::Relaxed),
        })
    }

    /// Grava o que está na fila e encerra a thread. `false` = estourou o prazo. Bloqueia.
    pub fn close(&self, timeout: Duration) -> bool {
        let Some(running) = self.0.as_ref().and_then(|s| s.running.as_ref()) else { return true };
        // Soltar o único sender faz a thread esvaziar o canal e sair.
        running.sender.lock().unwrap_or_else(PoisonError::into_inner).take();
        let done = running.done.lock().unwrap_or_else(PoisonError::into_inner);
        !matches!(done.recv_timeout(timeout), Err(RecvTimeoutError::Timeout))
    }
}

// Abre o banco aqui (para o boot saber se deu certo) e entrega à thread.
fn start(path: PathBuf, options: Options, health: Arc<Health>) -> Result<Running, String> {
    let store = Store::open(&path, options.busy_timeout).map_err(|e| format!("{}: {e}", path.display()))?;
    let (sender, receiver) = mpsc::sync_channel(options.capacity);
    let (done_tx, done) = mpsc::channel::<()>();
    let capacity = options.capacity;
    std::thread::Builder::new()
        .name("history".into())
        .spawn(move || write_loop(store, receiver, capacity, &health, done_tx))
        .map_err(|e| format!("thread não iniciou: {e}"))?;
    Ok(Running { sender: Mutex::new(Some(sender)), done: Mutex::new(done) })
}

// PERF: sem espera para juntar lote — no volume do bot quase todo lote tem 1 registro, e um
// commit em WAL com synchronous=NORMAL não faz fsync.
fn write_loop(mut store: Store, receiver: Receiver<Record>, capacity: usize, health: &Health, _done: Sender<()>) {
    // Registros ainda não gravados: um lote que falhou fica aqui e vai junto no próximo.
    let mut pending: Vec<Record> = Vec::new();
    while let Ok(first) = receiver.recv() {
        pending.push(first);
        pending.extend(receiver.try_iter().take(BATCH - 1));
        flush(&mut store, &mut pending, health);
        let excess = pending.len().saturating_sub(capacity);
        // PERF: `drain` do início desloca o resto; só roda com o disco falhando.
        pending.drain(..excess);
        health.drop_records(excess as u64);
    }
    // Fechamento: última chance para o que ficou retido.
    if !pending.is_empty() {
        flush(&mut store, &mut pending, health);
        health.drop_records(pending.len() as u64);
    }
}

fn flush(store: &mut Store, pending: &mut Vec<Record>, health: &Health) {
    match store.write(pending) {
        Ok(()) => {
            pending.clear();
            health.last_write_ms.store(chrono::Utc::now().timestamp_millis(), Ordering::Relaxed);
            // Antes de baixar a flag: quem vê "ok" não pode ler um erro velho.
            health.set_error(None);
            if health.write_failed.swap(false, Ordering::Relaxed) {
                tracing::info!(event = "history", "histórico: voltou a gravar");
            }
        }
        Err(e) => {
            health.set_error(Some(e.to_string()));
            // Um log por sequência de falhas.
            if !health.write_failed.swap(true, Ordering::Relaxed) {
                tracing::error!(event = "history", error = %e, "histórico: falha ao gravar — {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{ActionRecord, Record};
    use rusqlite::Connection;
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn action() -> Record {
        Record::Action(ActionRecord {
            at_ms: 1, character: "hero".into(), kind: "move", target: None, ok: true, error_code: None,
            xp: None, gold: None, duration_ms: 1, items: vec![],
        })
    }

    fn espera(cond: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !cond() {
            assert!(Instant::now() < deadline, "condição não chegou em 2 s");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn rows(path: &Path) -> i64 {
        Connection::open(path).unwrap().query_row("SELECT COUNT(*) FROM action", [], |r| r.get(0)).unwrap()
    }

    fn locked(path: &Path) -> Connection {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch("BEGIN EXCLUSIVE").unwrap();
        conn
    }

    fn quick(capacity: usize) -> Options {
        Options { capacity, busy_timeout: Duration::from_millis(20) }
    }

    const CLOSE: Duration = Duration::from_secs(5);

    #[test]
    fn desligado_nao_faz_nada() {
        let h = History::default();
        assert_eq!(h.status(), None);
        assert!(!h.enabled());
        h.record(action());
        assert!(h.close(CLOSE));
    }

    #[test]
    fn nomes_dos_estados() {
        assert_eq!([Status::Ok, Status::Degraded, Status::Unavailable].map(Status::as_str), ["ok", "degraded", "unavailable"]);
    }

    #[test]
    fn fecha_gravando_o_que_esta_na_fila() {
        let dir = tempfile::tempdir().unwrap();
        let h = History::open(dir.path(), Some(9));
        assert!(h.enabled());
        assert_eq!(h.status(), Some(Status::Ok));
        for _ in 0..500 {
            h.record(action());
        }
        assert!(h.close(CLOSE));
        assert_eq!(rows(&dir.path().join("history-s9.db")), 500);
        h.record(action());
        assert!(h.close(CLOSE));
    }

    #[test]
    fn season_ilegivel_continua_no_maior() {
        let dir = tempfile::tempdir().unwrap();
        for season in [8, 9, 10] {
            assert!(History::open(dir.path(), Some(season)).close(CLOSE));
        }
        let h = History::open(dir.path(), None);
        h.record(action());
        assert!(h.close(CLOSE));
        // 10 > 9 numericamente (como texto, "9" ganharia).
        assert_eq!(rows(&dir.path().join("history-s10.db")), 1);
        assert_eq!(rows(&dir.path().join("history-s9.db")), 0);

        let empty = tempfile::tempdir().unwrap();
        assert!(History::open(empty.path(), None).close(CLOSE));
        assert!(empty.path().join("history.db").exists());
    }

    #[test]
    fn banco_que_nao_abre_fica_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history-s9.db");
        let junk = b"isto nao e um banco de dados SQLite, so texto qualquer. ".repeat(4);
        std::fs::write(&path, &junk).unwrap();
        let h = History::open(dir.path(), Some(9));
        assert_eq!(h.status(), Some(Status::Unavailable));
        assert!(!h.enabled());
        h.record(action());
        assert!(h.close(CLOSE));
        assert_eq!(h.status(), Some(Status::Unavailable));
        assert_eq!(std::fs::read(&path).unwrap(), junk);
    }

    #[test]
    fn detalhes_guardam_o_erro_e_a_ultima_gravacao() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history-s9.db");
        assert_eq!(History::default().details(), None);
        let h = History::open_with(dir.path(), Some(9), quick(1024));
        assert_eq!(h.path(), Some(path.clone()));
        let d = h.details().unwrap();
        assert_eq!((d.status, d.last_error, d.last_write_ms, d.dropped), (Status::Ok, None, None, 0));
        let blocker = locked(&path);
        h.record(action());
        espera(|| h.status() == Some(Status::Degraded));
        assert!(h.details().unwrap().last_error.unwrap().contains("locked"));
        blocker.execute_batch("ROLLBACK").unwrap();
        h.record(action());
        espera(|| h.status() == Some(Status::Ok));
        let d = h.details().unwrap();
        assert!(d.last_write_ms.is_some());
        assert_eq!(d.last_error, None);
        assert!(h.close(CLOSE));
    }

    #[test]
    fn detalhes_de_banco_que_nao_abre() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history-s9.db");
        std::fs::write(&path, b"isto nao e um banco de dados SQLite, so texto qualquer. ".repeat(4)).unwrap();
        let h = History::open(dir.path(), Some(9));
        let d = h.details().unwrap();
        assert_eq!(d.status, Status::Unavailable);
        assert!(d.last_error.is_some());
        assert_eq!(h.path(), Some(path));
    }

    #[test]
    fn banco_ocupado_nao_trava_e_nada_se_perde() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history-s9.db");
        let h = History::open_with(dir.path(), Some(9), quick(1024));
        let blocker = locked(&path);
        let sent = Instant::now();
        h.record(action());
        assert!(sent.elapsed() < Duration::from_millis(100));
        espera(|| h.status() == Some(Status::Degraded));
        blocker.execute_batch("ROLLBACK").unwrap();
        h.record(action());
        espera(|| h.status() == Some(Status::Ok));
        assert!(h.close(CLOSE));
        assert_eq!(rows(&path), 2);
    }

    #[test]
    fn lote_retido_e_gravado_no_fechamento() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history-s9.db");
        let h = History::open_with(dir.path(), Some(9), quick(1024));
        let blocker = locked(&path);
        h.record(action());
        espera(|| h.status() == Some(Status::Degraded));
        blocker.execute_batch("ROLLBACK").unwrap();
        assert!(h.close(CLOSE));
        assert_eq!(rows(&path), 1);
    }

    #[test]
    fn canal_cheio_descarta_e_fica_degraded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history-s9.db");
        let h = History::open_with(dir.path(), Some(9), quick(1));
        let blocker = locked(&path);
        let sent = Instant::now();
        for _ in 0..50 {
            h.record(action());
        }
        assert!(sent.elapsed() < Duration::from_millis(500));
        assert_eq!(h.status(), Some(Status::Degraded));
        blocker.execute_batch("ROLLBACK").unwrap();
        assert!(h.close(CLOSE));
        assert!(rows(&path) < 50);
        assert_eq!(h.status(), Some(Status::Degraded));
    }
}
