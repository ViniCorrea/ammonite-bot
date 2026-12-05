// Evita abrir uma janela extra de console no Windows em builds de produção.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    ammonite_lib::run();
}
