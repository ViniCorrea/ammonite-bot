// Captura crua das respostas de AÇÃO (Slice 1 — verificação ao vivo): cada resposta
// (sucesso ou erro) vira uma linha JSON em logs/api-capture.jsonl, para comparar o
// shape REAL da API com os nossos modelos. Nunca pode falhar nem atrasar uma ação:
// todo erro de I/O é engolido.
use std::io::Write;
use std::path::Path;

const MAX_BYTES: u64 = 5 * 1024 * 1024;

// Um lock do PROCESSO para o arquivo de captura (review final, item 1): com 5 personagens as
// gravações concorrem, e `writeln!` de um Value faz várias escritas pequenas — linhas se misturavam.
// Agora a linha inteira é montada antes e vai num único write_all, com a rotação sob o mesmo lock.
// PERF: lock std (seção curta, sem .await) por ação gravada; ações são ≤ 1 por cooldown por personagem.
static CAPTURE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

// PERF: abre/fecha o arquivo a cada chamada — ações acontecem no máximo 1x por
// cooldown (segundos), então o custo é irrelevante; manter um handle aberto exigiria
// estado compartilhado (Mutex) sem ganho real.
pub(crate) fn record(path: &Path, url: &str, status: u16, body: &[u8]) {
    let body_value = serde_json::from_slice::<serde_json::Value>(body)
        .unwrap_or_else(|_| serde_json::Value::String(String::from_utf8_lossy(body).into_owned()));
    let line = serde_json::json!({
        "ts": chrono::Utc::now().to_rfc3339(),
        "url": url,
        "status": status,
        "body": body_value,
    });
    let mut buf = line.to_string();
    buf.push('\n');
    let _guard = CAPTURE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // Teto de tamanho: um `live` de semanas não pode encher o disco. Rotação simples
    // (guarda só 1 arquivo anterior) — o objetivo é inspeção recente, não arquivo morto.
    if std::fs::metadata(path).map(|m| m.len() > MAX_BYTES).unwrap_or(false) {
        let mut old = path.as_os_str().to_owned();
        old.push(".1");
        let _ = std::fs::rename(path, old);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(buf.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(path: &Path) -> Vec<serde_json::Value> {
        std::fs::read_to_string(path).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    #[test]
    fn record_appends_one_json_line_with_url_status_body() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub/cap.jsonl");
        record(&p, "http://x/my/A/action/rest", 200, br#"{"data":{"a":1}}"#);
        let l = lines(&p);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0]["url"], "http://x/my/A/action/rest");
        assert_eq!(l[0]["status"], 200);
        assert_eq!(l[0]["body"]["data"]["a"], 1);
        assert!(l[0]["ts"].is_string());
    }

    #[test]
    fn record_non_json_body_is_stored_as_string() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("cap.jsonl");
        record(&p, "u", 502, b"<html>bad gateway</html>");
        assert_eq!(lines(&p)[0]["body"], "<html>bad gateway</html>");
    }

    #[test]
    fn record_rotates_when_file_exceeds_cap() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("cap.jsonl");
        std::fs::write(&p, vec![b'x'; (MAX_BYTES + 1) as usize]).unwrap();
        record(&p, "novo", 200, b"{}");
        // o arquivo antigo vira .1 e o ativo recomeça só com a linha nova
        assert_eq!(lines(&p).len(), 1);
        assert!(dir.path().join("cap.jsonl.1").exists());
    }

    #[test]
    fn concurrent_records_never_interleave_lines() {
        // 5 personagens (+ folga) gravando ao mesmo tempo: toda linha tem de ser um JSON inteiro.
        let dir = tempfile::tempdir().unwrap();
        let p = std::sync::Arc::new(dir.path().join("cap.jsonl"));
        let body = format!("{{\"data\":{{\"pad\":\"{}\",\"n\":[{}]}}}}", "y".repeat(2000), (0..300).map(|i| i.to_string()).collect::<Vec<_>>().join(","));
        let hs: Vec<_> = (0..8).map(|t| {
            let (p, body) = (p.clone(), body.clone());
            std::thread::spawn(move || for i in 0..100 { record(&p, &format!("u{t}-{i}"), 200, body.as_bytes()); })
        }).collect();
        for h in hs { h.join().unwrap(); }
        let text = std::fs::read_to_string(&*p).unwrap();
        let mut n = 0;
        for l in text.lines() {
            assert!(serde_json::from_str::<serde_json::Value>(l).is_ok(), "linha corrompida: {}…", &l[..l.len().min(120)]);
            n += 1;
        }
        assert_eq!(n, 800);
    }

    #[test]
    fn record_in_unwritable_dir_does_not_panic() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a_file");
        std::fs::write(&file, "x").unwrap();
        record(&file.join("cap.jsonl"), "u", 200, b"{}"); // pai é arquivo comum
    }
}
