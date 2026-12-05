//! Ponte provisória: as chamadas antigas viram eventos do `tracing` (ver `crate::logging`) até
//! todas serem convertidas.

/// Linha informativa; o personagem vem do span corrente.
pub fn log_line(msg: &str) {
    #[cfg(test)]
    crate::logging::capture::install();
    tracing::info!("{msg}");
}

/// Linha de um personagem nomeado (ex.: o supervisor, que roda fora do span dele).
pub fn log_line_for(name: &str, msg: &str) {
    #[cfg(test)]
    crate::logging::capture::install();
    tracing::info!(character = %name, "{msg}");
}

/// Testes: as linhas desta thread no formato antigo, `[ts] [Nome] msg`.
#[cfg(test)]
pub(crate) fn take_captured() -> Vec<String> {
    crate::logging::capture::install();
    crate::logging::capture::take()
        .iter()
        // Como o `live.log`: os registros de ação vão só para o JSON.
        .filter(|r| r.target != crate::logging::ACTION_TARGET)
        .map(|r| format!("[{}] {}", chrono::Utc::now().to_rfc3339(), r.line()))
        .collect()
}
