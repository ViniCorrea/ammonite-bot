use std::io::Write;
use std::path::Path;

pub(crate) const LOG_PATH: &str = "logs/live.log";

// Multi-personagem (slice 5): cada linha de um personagem sai como `[ts] [Nome] msg`.
// Em vez de passar o nome por dezenas de chamadas (live_loop, economia, executor...), o
// nome vive num `task_local` do tokio: `with_character(nome, fut)` o define para o future
// inteiro e `log_line` o consulta. Cada task do supervisor tem o seu — não há mistura entre
// personagens rodando em paralelo. Fora de um escopo (REPL, boot), a linha fica como antes.
tokio::task_local! {
    static CHARACTER: String;
}

fn tag(name: &str, msg: &str) -> String { format!("[{name}] {msg}") }

// PERF: `try_with` + `format!` alocam uma String por linha só quando há escopo; log é
// cold path (no máx. algumas linhas por cooldown), irrelevante.
fn scoped(msg: &str) -> String {
    CHARACTER.try_with(|n| tag(n, msg)).unwrap_or_else(|_| msg.to_string())
}

// Roda `fut` com `name` como personagem corrente do log.
pub async fn with_character<F: std::future::Future>(name: &str, fut: F) -> F::Output {
    CHARACTER.scope(name.to_string(), fut).await
}

// Testes: linhas emitidas por esta thread (o runtime de `#[tokio::test]` é current-thread).
#[cfg(test)]
thread_local! {
    static CAPTURED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(crate) fn take_captured() -> Vec<String> { CAPTURED.with(|c| std::mem::take(&mut *c.borrow_mut())) }

// Destino extra de cada linha (a telemetria da UI), definido 1x por `main`.
type Sink = Box<dyn Fn(Option<&str>, &str) + Send + Sync>;
static SINK: std::sync::OnceLock<Sink> = std::sync::OnceLock::new();

/// Registra o destino extra: recebe (personagem, mensagem SEM a etiqueta `[Nome] `). Só a 1ª
/// chamada vale (OnceLock); as seguintes são ignoradas.
pub fn set_sink(f: impl Fn(Option<&str>, &str) + Send + Sync + 'static) {
    let _ = SINK.set(Box::new(f));
}

// PERF: sem sink, um load atômico e nada mais. Com sink, o nome é emprestado do task_local
// (sem clonar); quem decide se aloca é o próprio sink.
fn to_sink(name: Option<&str>, msg: &str) {
    if let Some(sink) = SINK.get() {
        sink(name, msg);
    }
}

// Arquivo de log trocado em tempo de execução (só a 1ª chamada vale). Os testes do BINÁRIO
// (src/main.rs) linkam esta lib sem `cfg(test)`, então sem isto escreveriam no logs/live.log real.
static FILE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Redireciona o arquivo de log para `path` pelo resto do processo (só a 1ª chamada vale; as
/// seguintes são ignoradas). Feito para testes do binário: em produção ninguém chama.
pub fn set_log_file(path: std::path::PathBuf) {
    let _ = FILE.set(path);
}

// PERF: um load atômico do OnceLock por linha; irrelevante perto da abertura do arquivo.
#[cfg_attr(test, allow(dead_code))]
fn log_path() -> &'static Path {
    FILE.get().map_or(Path::new(LOG_PATH), |p| p.as_path())
}

// Linha explícita de um personagem (ex.: o supervisor, que roda fora do escopo da task).
pub fn log_line_for(name: &str, msg: &str) {
    to_sink(Some(name), msg);
    emit(&tag(name, msg))
}

// Escreve uma linha com timestamp em logs/live.log (append) E espelha em stdout.
// Falha de I/O ao gravar o arquivo NÃO propaga — é observabilidade, não
// funcionalidade crítica (mesmo espírito de `cache::save`, que também engole
// falha de gravação em `loader::load`).
pub fn log_line(msg: &str) {
    if SINK.get().is_some() && CHARACTER.try_with(|n| to_sink(Some(n), msg)).is_err() {
        to_sink(None, msg);
    }
    emit(&scoped(msg))
}

fn emit(msg: &str) {
    // Em `cargo test` (lib) só imprime (e guarda para os testes): testes de live_loop não podem
    // poluir o log real.
    #[cfg(test)]
    {
        let line = format!("[{}] {}", chrono::Utc::now().to_rfc3339(), msg);
        println!("{line}");
        CAPTURED.with(|c| c.borrow_mut().push(line));
    }
    #[cfg(not(test))]
    log_line_to(msg, log_path());
}

// PERF: `log_line_to` abre o arquivo e roda `create_dir_all` de novo a cada
// chamada, em vez de cachear um handle. Isso é aceitável porque o bot é
// I/O-bound de ponta a ponta — o cooldown obrigatório entre ações domina
// qualquer custo de syscall por chamada. Pela ADR-0004, tempo de CPU entre
// ações é efetivamente grátis, então cachear o handle não compensa a
// complexidade adicional aqui.
fn log_line_to(msg: &str, path: &Path) {
    let ts = chrono::Utc::now().to_rfc3339();
    let line = format!("[{}] {}\n", ts, msg);
    print!("{}", line);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn log_lines_carry_character_prefix() {
        take_captured();
        // log_line_for: `[ts] [Name] msg`.
        log_line_for("Vang_Miner", "minerando");
        let lines = take_captured();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with('['), "{}", lines[0]);
        assert!(lines[0].ends_with("] [Vang_Miner] minerando"), "linha: {}", lines[0]);
        // Dentro do escopo de um personagem, log_line comum ganha o prefixo sozinho
        // (cobre economia/executor sem passar o nome por toda chamada)...
        with_character("Vang", async { log_line("tick") }).await;
        // ... e fora dele (REPL, boot) a linha fica como antes.
        log_line("boot");
        let lines = take_captured();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].ends_with("] [Vang] tick"), "{}", lines[0]);
        assert!(lines[1].ends_with("] boot") && !lines[1].contains("[Vang]"), "{}", lines[1]);
        // Tasks paralelas não misturam prefixos.
        let (a, b) = tokio::join!(
            with_character("Aaa", async { tokio::task::yield_now().await; scoped("x") }),
            with_character("Bbb", async { tokio::task::yield_now().await; scoped("y") }),
        );
        assert_eq!((a.as_str(), b.as_str()), ("[Aaa] x", "[Bbb] y"));
    }

    #[tokio::test]
    async fn sink_gets_character_and_untagged_message() {
        // O sink é global e de 1x: guarda só o que esta thread emitiu (outros testes também logam).
        thread_local! {
            static SEEN: std::cell::RefCell<Vec<(Option<String>, String)>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        set_sink(|c, m| SEEN.with(|s| s.borrow_mut().push((c.map(str::to_string), m.to_string()))));
        with_character("Ana", async { log_line("tick") }).await;
        log_line_for("Bia", "supervisor");
        log_line("boot");
        let seen = SEEN.with(|s| std::mem::take(&mut *s.borrow_mut()));
        assert_eq!(seen, vec![
            (Some("Ana".into()), "tick".into()),
            (Some("Bia".into()), "supervisor".into()),
            (None, "boot".into()),
        ]);
    }

    #[test]
    fn log_line_to_appends_timestamped_lines_to_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("live.log");

        log_line_to("primeira", &path);
        log_line_to("segunda", &path);

        let contents = std::fs::read_to_string(&path).unwrap();
        assert!(contents.contains("primeira"));
        assert!(contents.contains("segunda"));
        assert_eq!(contents.lines().count(), 2);
    }

    #[test]
    fn log_line_em_teste_nao_escreve_no_log_de_producao() {
        // Regressão: testes de live_loop poluíam logs/live.log (o único lugar que o
        // operador olha) com falhas fictícias.
        let marca = format!("MARCA-{}", chrono::Utc::now().timestamp_nanos_opt().unwrap());
        log_line(&marca);
        let conteudo = std::fs::read_to_string(LOG_PATH).unwrap_or_default();
        assert!(!conteudo.contains(&marca));
    }

    #[test]
    fn set_log_file_redirects_the_log_path_once() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("a.log");
        set_log_file(first.clone());
        set_log_file(dir.path().join("b.log"));
        assert_eq!(log_path(), first.as_path(), "só a 1ª chamada vale");
    }

    #[test]
    fn log_line_to_creates_missing_parent_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("dir").join("live.log");

        log_line_to("x", &path);

        assert!(path.exists());
    }

    #[test]
    fn log_line_to_prefixes_each_line_with_an_rfc3339_timestamp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("live.log");

        log_line_to("mensagem", &path);

        let contents = std::fs::read_to_string(&path).unwrap();
        // RFC3339 sempre tem "T" separando data/hora — checagem simples de forma,
        // sem acoplar o teste a um timestamp exato.
        assert!(contents.contains('T'));
        assert!(contents.trim_end().ends_with("mensagem"));
    }
}
