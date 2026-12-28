#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod app;
mod atalhos;
mod audio;
mod bandeja;
mod config;
mod cor;
mod detector;
mod ff;
mod gravador;
#[cfg(windows)]
mod identidade;
mod igualar;
mod instalar;
mod janela;
mod melhores;
mod montador;
mod mp4;
mod olho;
mod partida;
mod registro;
mod servidor;
mod sistema;

use servidor::{pedir, PORTA};
use std::sync::Arc;
use std::time::Duration;
use tiny_http::Server;

/// Abre a porta do app. Se outro ValRecord a ocupa: a mesma versão só mostra a janela
/// (`None`); uma versão diferente é encerrada, e esta assume o lugar.
fn assumir() -> Option<Server> {
    if let Ok(s) = Server::http(("127.0.0.1", PORTA)) {
        return Some(s);
    }
    let e = pedir("GET", "/api/estado", 3000).unwrap_or_default();
    if e["app"] != "ValRecord" {
        sistema::mensagem("O ValRecord não conseguiu abrir: outro programa está usando a porta 47615 deste PC.");
        return None;
    }
    if e["versao"] == env!("CARGO_PKG_VERSION") || !e["gravando"].is_null() {
        // Uma versão antiga não conhece este pedido, mas ao menos termina de gravar em paz.
        sistema::ceder_foco();
        pedir("POST", "/api/abrir", 3000);
        return None;
    }
    pedir("POST", "/api/sair", 300);
    (0..60).find_map(|_| {
        std::thread::sleep(Duration::from_millis(500));
        Server::http(("127.0.0.1", PORTA)).ok()
    })
}

fn main() {
    if let Some(codigo) = instalar::pedido() {
        std::process::exit(codigo);
    }
    if instalar::tomar_o_lugar() {
        return;
    }
    sistema::preparar();
    let Some(s) = assumir() else { return };
    registro::vigiar_erros();
    registro::anotar(&format!("ValRecord {} abriu", env!("CARGO_PKG_VERSION")));
    let app = Arc::new(app::App::novo());
    if std::env::args().any(|a| a == instalar::ATUALIZADO) {
        app.info(&format!("Atualizado para o ValRecord {}. A pasta que você baixou já pode ser apagada.", env!("CARGO_PKG_VERSION")));
    }
    if let Some(e) = instalar::falhou() {
        app.erro(e);
    }
    if app.config().iniciar_com_windows {
        sistema::iniciar_com_windows(true); // o app pode ter mudado de pasta
    }
    let a = app.clone();
    std::thread::spawn(move || {
        a.encoder(); // testa a GPU agora, não no começo da partida
        a.recuperar();
        let b = a.clone();
        std::thread::spawn(move || b.arrumar());
        // Um erro inesperado não pode deixar as próximas partidas sem gravação.
        loop {
            let b = a.clone();
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || gravador::vigiar(b)));
            a.terminou();
            a.erro("A gravação parou por um erro interno e foi reiniciada.");
            std::thread::sleep(Duration::from_secs(5));
        }
    });
    atalhos::ouvir(app.clone());
    bandeja::mostrar(app.clone());
    if !std::env::args().any(|a| a == "--fundo") {
        bandeja::abrir(&app);
    }
    servidor::servir(app, s);
}
