use std::io::Write;
use std::path::Path;

pub(crate) const LOG_PATH: &str = "logs/live.log";

// Escreve uma linha com timestamp em logs/live.log (append) E espelha em stdout.
// Falha de I/O ao gravar o arquivo NÃO propaga — é observabilidade, não
// funcionalidade crítica (mesmo espírito de `cache::save`, que também engole
// falha de gravação em `loader::load`).
pub fn log_line(msg: &str) {
    // Em `cargo test` (lib) só imprime: testes de live_loop não podem poluir o log real.
    if cfg!(test) {
        println!("{msg}");
        return;
    }
    log_line_to(msg, Path::new(LOG_PATH));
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
