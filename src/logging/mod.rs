//! Log do bot sobre `tracing`: um evento (mensagem + campos) e três destinos — texto (terminal
//! e arquivo, para humanos), JSON plano (para consulta) e o feed da UI.

#[cfg(test)]
pub mod capture;

use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use serde_json::Value;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id};
use tracing::{Level, Metadata, Subscriber};
use tracing_appender::rolling::{Builder, RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::registry::{LookupSpan, Registry};

/// Pasta própria: a limpeza do `tracing-appender` casa por prefixo e sufixo e apagaria o
/// `logs/live.log` antigo se os arquivos diários fossem vizinhos dele.
pub const LOG_DIR: &str = "logs/diario";
pub const KEEP_FILES: usize = 14;
/// Eventos neste alvo vão só para o JSON (um por ação, sem duplicar o texto).
pub const ACTION_TARGET: &str = "artifactsmmo_bot::action";

const OWN_CRATE: &str = "artifactsmmo_bot";

fn is_own(target: &str) -> bool {
    target.starts_with(OWN_CRATE)
}

/// Um evento já traduzido, comum a todos os destinos.
#[derive(Debug, Clone)]
pub struct Record {
    pub level: Level,
    pub target: String,
    pub message: String,
    /// Campo `character` do evento; sem ele, o do span do personagem.
    pub character: Option<String>,
    pub fields: Vec<(&'static str, Value)>,
}

impl Record {
    /// A linha para humanos: `[Nome] mensagem`, com `WARN`/`ERRO` na frente.
    pub fn line(&self) -> String {
        let mark = match self.level {
            Level::ERROR => "ERRO ",
            Level::WARN => "WARN ",
            _ => "",
        };
        match &self.character {
            Some(c) => format!("{mark}[{c}] {}", self.message),
            None => format!("{mark}{}", self.message),
        }
    }

    /// Um objeto plano, numa linha só.
    // PERF: monta um `Map` intermediário e clona os valores; serializar direto num buffer
    // pouparia alocações, mas são poucos eventos por cooldown.
    pub fn json(&self, ts: &str) -> String {
        let mut map = serde_json::Map::new();
        for (name, value) in &self.fields {
            // `about`: de quem a linha fala, sem prefixar o texto nem mudar o dono no feed da UI.
            let name = if *name == "about" { "character" } else { name };
            map.insert(name.to_string(), value.clone());
        }
        // Depois dos campos: os nomes reservados vencem uma colisão.
        map.insert("ts".into(), ts.into());
        map.insert("level".into(), self.level.as_str().into());
        map.insert("target".into(), self.target.as_str().into());
        map.insert("message".into(), self.message.as_str().into());
        if let Some(c) = &self.character {
            map.insert("character".into(), c.as_str().into());
        }
        Value::Object(map).to_string()
    }

    pub fn field(&self, name: &str) -> Option<&Value> {
        self.fields.iter().find(|(n, _)| *n == name).map(|(_, v)| v)
    }
}

#[derive(Default)]
struct Collect {
    message: String,
    character: Option<String>,
    fields: Vec<(&'static str, Value)>,
}

impl Collect {
    fn push(&mut self, field: &Field, value: Value) {
        match (field.name(), value) {
            ("message", Value::String(s)) => self.message = s,
            ("character", Value::String(s)) => self.character = Some(s),
            (name, v) => self.fields.push((name, v)),
        }
    }
}

impl Visit for Collect {
    fn record_str(&mut self, f: &Field, v: &str) { self.push(f, v.into()); }
    fn record_bool(&mut self, f: &Field, v: bool) { self.push(f, v.into()); }
    fn record_i64(&mut self, f: &Field, v: i64) { self.push(f, v.into()); }
    fn record_u64(&mut self, f: &Field, v: u64) { self.push(f, v.into()); }
    fn record_f64(&mut self, f: &Field, v: f64) { self.push(f, v.into()); }
    // Cobre `%x`, `?x` e a própria mensagem (um `format_args!`).
    fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) { self.push(f, format!("{v:?}").into()); }
}

const CHARACTER_SPAN: &str = "character";

struct CharacterName(String);

/// Guarda o nome no span para os eventos de dentro dele o herdarem.
struct CharacterLayer;

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for CharacterLayer {
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        if attrs.metadata().name() != CHARACTER_SPAN {
            return;
        }
        struct Name(Option<String>);
        impl Visit for Name {
            fn record_str(&mut self, f: &Field, v: &str) {
                if f.name() == "name" { self.0 = Some(v.to_string()); }
            }
            fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
                if f.name() == "name" { self.0 = Some(format!("{v:?}")); }
            }
        }
        let mut name = Name(None);
        attrs.record(&mut name);
        if let (Some(span), Some(name)) = (ctx.span(id), name.0) {
            span.extensions_mut().insert(CharacterName(name));
        }
    }
}

// PERF: cada camada chama isto de novo para o mesmo evento (até 3 visitas e alocações). Uma
// camada única faria uma vez, mas misturaria os destinos; o volume é de poucos eventos por
// cooldown.
fn record_of<S: Subscriber + for<'a> LookupSpan<'a>>(event: &tracing::Event<'_>, ctx: &Context<'_, S>) -> Record {
    let mut c = Collect::default();
    event.record(&mut c);
    let character = c.character.or_else(|| {
        ctx.event_scope(event)?.find_map(|span| span.extensions().get::<CharacterName>().map(|n| n.0.clone()))
    });
    let meta = event.metadata();
    Record { level: *meta.level(), target: meta.target().to_string(), message: c.message, character, fields: c.fields }
}

// PERF: escrita síncrona e um `Mutex` por linha. O `non_blocking` do appender tiraria o I/O da
// task, mas perderia linhas na saída forçada (`process::exit`), e o bot é I/O-bound de qualquer
// forma.
struct LogFile(Option<Mutex<RollingFileAppender>>);

impl LogFile {
    fn open(dir: &Path, prefix: &str, suffix: &str) -> Self {
        // Caminho absoluto: o appender grava no link `atual.*` o caminho como o recebeu, e um
        // relativo seria resolvido a partir da pasta do próprio link. Criar antes também evita o
        // erro que a limpeza imprime na primeira execução. Se algo falhar, o `build` relata.
        let dir = &std::fs::create_dir_all(dir)
            .and_then(|()| dir.canonicalize())
            .unwrap_or_else(|_| dir.to_path_buf());
        let built = Builder::new()
            .rotation(Rotation::DAILY)
            .filename_prefix(prefix)
            .filename_suffix(suffix)
            .latest_symlink(format!("atual.{suffix}"))
            .max_log_files(KEEP_FILES)
            .build(dir);
        match built {
            Ok(a) => Self(Some(Mutex::new(a))),
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "log: sem arquivo {prefix} em {} — {e}", dir.display());
                Self(None)
            }
        }
    }

    // Falha de I/O não propaga: o log é observabilidade, nunca motivo para parar o bot.
    fn write_line(&self, line: &str) {
        if let Some(file) = &self.0 {
            let mut file = file.lock().unwrap_or_else(|p| p.into_inner());
            let _ = file.write_all(format!("{line}\n").as_bytes());
        }
    }
}

struct TextLayer(LogFile);

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for TextLayer {
    fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
        if event.metadata().target() == ACTION_TARGET {
            return;
        }
        let line = format!("[{}] {}", chrono::Utc::now().to_rfc3339(), record_of(event, &ctx).line());
        // `writeln!` em vez de `println!`: stdout fechado não pode causar pânico.
        let _ = writeln!(std::io::stdout(), "{line}");
        self.0.write_line(&line);
    }
}

struct JsonLayer(LogFile);

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for JsonLayer {
    fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
        self.0.write_line(&record_of(event, &ctx).json(&chrono::Utc::now().to_rfc3339()));
    }
}

type UiSink = Box<dyn Fn(Option<&str>, &str) + Send + Sync>;
static UI_SINK: OnceLock<UiSink> = OnceLock::new();

/// Registra o feed da UI: recebe (personagem, mensagem sem etiqueta). Só a 1ª chamada vale.
pub fn set_ui_sink(f: impl Fn(Option<&str>, &str) + Send + Sync + 'static) {
    let _ = UI_SINK.set(Box::new(f));
}

struct UiLayer;

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for UiLayer {
    fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
        let target = event.metadata().target();
        let Some(sink) = UI_SINK.get() else { return };
        if !is_own(target) || target == ACTION_TARGET {
            return;
        }
        let r = record_of(event, &ctx);
        sink(r.character.as_deref(), &r.message);
    }
}

// Dependências nunca abaixo de WARN, qualquer que seja o RUST_LOG: um `debug` de rede pode
// registrar a URL da UI, que leva o token.
fn within_cap(meta: &Metadata<'_>) -> bool {
    meta.is_span() || is_own(meta.target()) || *meta.level() <= Level::WARN
}

fn env_filter(rust_log: Option<&str>) -> EnvFilter {
    // O `warn` na frente mantém os avisos das dependências quando RUST_LOG só cita o nosso crate.
    let directives = match rust_log {
        Some(r) if !r.trim().is_empty() => format!("warn,{r}"),
        _ => "info".to_string(),
    };
    EnvFilter::builder().parse_lossy(directives)
}

/// O span do personagem. `error_span!` para não sumir quando RUST_LOG sobe o nível.
pub fn character_span(name: &str) -> tracing::Span {
    // Um span criado antes do subscriber de captura nasce desligado e perderia o nome.
    #[cfg(test)]
    capture::install();
    tracing::error_span!("character", name = %name)
}

pub fn subscriber(dir: &Path, rust_log: Option<&str>) -> impl Subscriber + Send + Sync + use<> {
    Registry::default()
        .with(env_filter(rust_log))
        .with(filter_fn(within_cap))
        .with(CharacterLayer)
        .with(TextLayer(LogFile::open(dir, "live", "log")))
        .with(JsonLayer(LogFile::open(dir, "events", "jsonl")))
        .with(UiLayer)
}

/// Instala o log do processo. Só a 1ª chamada vale; nunca falha.
pub fn init(dir: &Path) {
    let rust_log = std::env::var("RUST_LOG").ok();
    let _ = tracing::subscriber::set_global_default(subscriber(dir, rust_log.as_deref()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use tracing::subscriber::{set_default, with_default};
    use tracing::{debug, error, info, warn};

    fn text(dir: &Path) -> String { std::fs::read_to_string(dir.join("atual.log")).unwrap_or_default() }
    fn json_lines(dir: &Path) -> Vec<serde_json::Value> {
        std::fs::read_to_string(dir.join("atual.jsonl")).unwrap_or_default()
            .lines().map(|l| serde_json::from_str(l).expect("uma linha = um JSON")).collect()
    }

    // O sink da UI é global e de 1x: guarda só o que a thread do teste emitiu.
    thread_local! {
        static UI: std::cell::RefCell<Vec<(Option<String>, String)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    fn ui_take() -> Vec<(Option<String>, String)> {
        set_ui_sink(|c, m| UI.with(|u| u.borrow_mut().push((c.map(str::to_string), m.to_string()))));
        UI.with(|u| std::mem::take(&mut *u.borrow_mut()))
    }

    #[test]
    fn text_file_has_timestamp_name_and_message_only() {
        let dir = tempfile::tempdir().unwrap();
        ui_take();
        with_default(subscriber(dir.path(), None), || {
            character_span("Ana").in_scope(|| info!(event = "goal", tick = 3, "[3] meta x"));
        });
        let t = text(dir.path());
        assert!(t.starts_with('[') && t.contains('T'), "{t}");
        assert!(t.trim_end().ends_with("] [Ana] [3] meta x"), "{t}");
        assert!(!t.contains("event"), "{t}");
        assert_eq!(ui_take(), vec![(Some("Ana".into()), "[3] meta x".into())]);
    }

    #[test]
    fn warn_and_error_are_marked() {
        let dir = tempfile::tempdir().unwrap();
        with_default(subscriber(dir.path(), None), || {
            character_span("Ana").in_scope(|| warn!("a"));
            error!("b");
        });
        let t = text(dir.path());
        let lines: Vec<&str> = t.lines().collect();
        assert!(lines[0].ends_with("] WARN [Ana] a"), "{t}");
        assert!(lines[1].ends_with("] ERRO b"), "{t}");
    }

    #[test]
    fn json_is_flat_one_object_per_line() {
        let dir = tempfile::tempdir().unwrap();
        let msg = "linha 1\nlinha \"2\" ção";
        with_default(subscriber(dir.path(), None), || {
            character_span("Ana").in_scope(|| {
                info!(event = "action", ok = false, error_code = Some(497u32), nada = None::<u32>, "{msg}")
            });
        });
        let v = json_lines(dir.path());
        assert_eq!(v.len(), 1);
        assert_eq!(v[0]["character"], "Ana");
        assert_eq!(v[0]["level"], "INFO");
        assert_eq!(v[0]["event"], "action");
        assert_eq!(v[0]["ok"], false);
        assert_eq!(v[0]["error_code"], 497);
        assert_eq!(v[0]["message"], msg);
        assert!(v[0]["ts"].is_string() && v[0].get("nada").is_none() && v[0].get("span").is_none(), "{}", v[0]);
    }

    #[test]
    fn event_character_field_overrides_span() {
        let dir = tempfile::tempdir().unwrap();
        with_default(subscriber(dir.path(), None), || {
            character_span("Ana").in_scope(|| info!(character = %"Bia", "x"));
        });
        assert_eq!(json_lines(dir.path())[0]["character"], "Bia");
        assert!(text(dir.path()).trim_end().ends_with("] [Bia] x"));
    }

    #[test]
    fn about_field_names_the_character_only_in_json() {
        let dir = tempfile::tempdir().unwrap();
        ui_take();
        with_default(subscriber(dir.path(), None), || info!(about = %"Ana", "controle: Ana pausado"));
        let v = json_lines(dir.path());
        assert_eq!(v[0]["character"], "Ana");
        assert!(v[0].get("about").is_none(), "{}", v[0]);
        assert!(text(dir.path()).trim_end().ends_with("] controle: Ana pausado"), "{}", text(dir.path()));
        assert_eq!(ui_take(), vec![(None, "controle: Ana pausado".into())]);
    }

    #[tokio::test]
    async fn instrumented_spawned_task_keeps_character() {
        use tracing::Instrument;
        let dir = tempfile::tempdir().unwrap();
        let _g = set_default(subscriber(dir.path(), None));
        let run = |n: &'static str| tokio::spawn(async move {
            tokio::task::yield_now().await;
            info!("sou {n}");
        }.instrument(character_span(n)));
        let (a, b) = tokio::join!(run("Aaa"), run("Bbb"));
        a.unwrap();
        b.unwrap();
        for v in json_lines(dir.path()) {
            assert_eq!(v["message"], format!("sou {}", v["character"].as_str().unwrap()));
        }
        assert_eq!(json_lines(dir.path()).len(), 2);
    }

    #[test]
    fn rust_log_warn_keeps_character_on_warnings() {
        let dir = tempfile::tempdir().unwrap();
        with_default(subscriber(dir.path(), Some("warn")), || {
            character_span("Ana").in_scope(|| {
                info!("some");
                warn!("fica");
            });
        });
        let t = text(dir.path());
        assert!(!t.contains("some"), "{t}");
        assert!(t.trim_end().ends_with("] WARN [Ana] fica"), "{t}");
    }

    #[test]
    fn dependency_events_below_warn_are_dropped_even_with_rust_log_debug() {
        let dir = tempfile::tempdir().unwrap();
        ui_take();
        with_default(subscriber(dir.path(), Some("debug")), || {
            debug!(target: "hyper::proto", "GET /api/ws?token=segredo");
            info!(target: "hyper::proto", "GET /api/ws?token=segredo");
            warn!(target: "hyper::proto", "aviso de dependência");
            debug!("nosso debug");
        });
        let all = text(dir.path()) + &std::fs::read_to_string(dir.path().join("atual.jsonl")).unwrap();
        assert!(!all.contains("segredo"), "{all}");
        assert!(all.contains("aviso de dependência") && all.contains("nosso debug"), "{all}");
        assert_eq!(ui_take(), vec![(None, "nosso debug".into())]);
    }

    #[test]
    fn action_target_goes_to_json_only() {
        let dir = tempfile::tempdir().unwrap();
        ui_take();
        with_default(subscriber(dir.path(), None), || info!(target: ACTION_TARGET, event = "action", "ação"));
        assert_eq!(json_lines(dir.path()).len(), 1);
        assert_eq!(text(dir.path()), "");
        assert_eq!(ui_take(), vec![]);
    }

    #[test]
    fn old_live_log_and_unrelated_files_survive_pruning() {
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join("live.log");
        std::fs::write(&old, "histórico").unwrap();
        let dir = base.path().join("diario");
        std::fs::create_dir_all(&dir).unwrap();
        for d in 1..=20 {
            std::fs::write(dir.join(format!("live.2026-01-{d:02}.log")), "x").unwrap();
        }
        with_default(subscriber(&dir, None), || info!("novo"));
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "histórico");
        let dated = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("live.")).count();
        assert!(dated <= KEEP_FILES, "{dated}");
        assert!(text(&dir).contains("novo"));
    }

    // Em produção a pasta é relativa (`logs/diario`); os links têm de resolver mesmo assim.
    #[test]
    fn current_file_links_work_with_a_relative_dir() {
        let dir = std::path::PathBuf::from(format!("target/test-logs-{}/diario", std::process::id()));
        with_default(subscriber(&dir, None), || info!("relativo"));
        let (t, j) = (text(&dir), json_lines(&dir));
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
        assert!(t.contains("relativo"), "atual.log quebrado: {t:?}");
        assert_eq!(j.len(), 1, "atual.jsonl quebrado");
    }

    #[test]
    fn unwritable_dir_does_not_panic() {
        let base = tempfile::tempdir().unwrap();
        let file = base.path().join("arquivo");
        std::fs::write(&file, "x").unwrap();
        with_default(subscriber(&file, None), || info!("segue"));
    }

    #[test]
    fn capture_records_this_thread_with_character_and_fields() {
        capture::start();
        character_span("Ana").in_scope(|| warn!(event = "goal", tick = 7, "m"));
        let r = capture::take();
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!(r[0].line(), "WARN [Ana] m");
        assert_eq!(r[0].field("tick"), Some(&serde_json::json!(7)));
        assert_eq!(r[0].level, tracing::Level::WARN);
        assert!(capture::take().is_empty());
    }
}
