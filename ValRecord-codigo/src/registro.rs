//! Anota o que o app fez, para descobrir a causa quando algo falhar.
//! Fica em `%LOCALAPPDATA%\\ValRecord\\registro.log`. Nenhum nome de jogador entra aqui.
use std::io::Write;
use std::sync::Mutex;

const LIMITE: u64 = 512 << 10;

pub fn anotar(texto: &str) {
    static UM: Mutex<()> = Mutex::new(());
    let _um = UM.lock().unwrap_or_else(|e| e.into_inner());
    let p = crate::config::dados().join("registro.log");
    if p.metadata().is_ok_and(|m| m.len() > LIMITE) {
        let _ = std::fs::rename(&p, p.with_extension("antigo.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{} {}", chrono::Local::now().format("%d/%m %H:%M:%S%.3f"), texto.trim());
    }
}

/// Um erro interno também vai para o registro, com o lugar onde aconteceu.
pub fn vigiar_erros() {
    std::panic::set_hook(Box::new(|e| anotar(&format!("ERRO INTERNO: {e}"))));
}
