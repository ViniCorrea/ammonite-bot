//! Casca desktop Tauri v2 para o AMMOnite.
//!
//! Registra os plugins de notificação, inicialização automática com o SO e atualização do app,
//! e configura o ícone na bandeja do sistema com restauração rápida da janela principal.

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};
use tauri_plugin_autostart::MacosLauncher;

/// Restaura, exibe e traz para o foco a janela principal do aplicativo.
fn restaurar_janela_principal(app: &AppHandle) {
    if let Some(janela) = app.get_webview_window("main") {
        let _ = janela.unminimize();
        let _ = janela.show();
        let _ = janela.set_focus();
    }
}

/// Ponto de entrada da aplicação Tauri (compartilhado pelo binário desktop).
const BANDEJA: &str = "principal";

/// Dica do ícone na bandeja: o resumo da frota que a interface calcula.
#[tauri::command]
fn set_tray_status(app: tauri::AppHandle, text: String) -> Result<(), String> {
    if let Some(bandeja) = app.tray_by_id(BANDEJA) {
        // PERF: `Some(&text)` empresta a `String`; o Tauri só copia ao falar com o sistema.
        bandeja
            .set_tooltip(Some(&text))
            .map_err(|erro| erro.to_string())?;
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .invoke_handler(tauri::generate_handler![set_tray_status])
        .setup(|app| {
            let abrir = MenuItem::with_id(
                app,
                "abrir",
                "Abrir AMMOnite",
                true,
                None::<&str>,
            )?;
            let sair = MenuItem::with_id(app, "sair", "Sair", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&abrir, &sair])?;

            let mut bandeja = TrayIconBuilder::with_id(BANDEJA)
                .tooltip("AMMOnite")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, evento| match evento.id.as_ref() {
                    "abrir" => restaurar_janela_principal(app),
                    "sair" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|bandeja, evento| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = evento
                    {
                        restaurar_janela_principal(bandeja.app_handle());
                    }
                });

            if let Some(icone) = app.default_window_icon().cloned() {
                bandeja = bandeja.icon(icone);
            }

            bandeja.build(app)?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("erro ao iniciar o aplicativo desktop AMMOnite");
}
