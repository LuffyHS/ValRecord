//! Avisa quando sai uma versão nova. Uma vez por dia, pergunta ao GitHub qual é a última
//! publicada. Não baixa nem instala nada, e não manda nada sobre o PC, os vídeos ou as partidas.
//! Desligado enquanto `PROJETO` for `None`: nenhuma consulta é feita, e a opção não aparece.
use crate::app::App;
use crate::config::{dados, salvar_json};
use crate::instalar::numeros;
use crate::registro;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const NOSSA: &str = env!("CARGO_PKG_VERSION");
/// Onde ESTA versão é publicada, como "dono/nome". Não pode ser o projeto original: uma versão
/// de lá não teria as mudanças daqui, e o aviso faria o usuário perdê-las.
const PROJETO: Option<&str> = None;
const DIA: u64 = 86400;

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Memoria {
    /// Quando o GitHub respondeu pela última vez.
    quando: u64,
    /// A última versão publicada.
    versao: String,
    /// O usuário já fechou o aviso desta.
    dispensada: String,
}

static MEMORIA: Mutex<Option<Memoria>> = Mutex::new(None);

fn com<T>(f: impl FnOnce(&mut Memoria) -> T) -> T {
    let mut m = MEMORIA.lock().unwrap_or_else(|e| e.into_inner());
    f(m.get_or_insert_with(|| std::fs::read(dados().join("novidade.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()))
}
fn guardar(m: &Memoria) {
    let _ = salvar_json(&dados().join("novidade.json"), m);
}

/// Falso se esta versão não é publicada em lugar nenhum.
pub fn existe() -> bool {
    PROJETO.is_some()
}
/// A versão a anunciar, se houver.
pub fn nova() -> Option<String> {
    PROJETO.and_then(|_| com(|m| anunciar(m, NOSSA)))
}
fn anunciar(m: &Memoria, nossa: &str) -> Option<String> {
    (numeros(&m.versao) > numeros(nossa) && m.versao != m.dispensada).then(|| m.versao.clone())
}
/// Não fala mais desta versão. Da próxima, sim.
pub fn dispensar() {
    com(|m| {
        m.dispensada = m.versao.clone();
        guardar(m);
    });
}
pub fn abrir_pagina() {
    // Sempre este endereço, e nunca um que tenha vindo na resposta.
    if let Some(p) = PROJETO {
        crate::sistema::abrir_site(&format!("https://github.com/{p}/releases/latest"));
    }
}

/// Só números e pontos, com um "v" na frente ou não: "v1.2.0" é 1.2.0.
fn ler(resposta: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(resposta).ok()?;
    let t = v["tag_name"].as_str()?.trim().trim_start_matches(['v', 'V']);
    let certo = t.len() <= 20 && t.split('.').count() >= 2 && t.split('.').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    certo.then(|| t.to_string())
}

fn venceu(quando: u64, agora: u64) -> bool {
    // Se o relógio do PC voltou, a data guardada está no futuro.
    agora >= quando + DIA || agora < quando
}

pub fn vigiar(app: Arc<App>) {
    let Some(projeto) = PROJETO else { return };
    let caminho = format!("/repos/{projeto}/releases/latest");
    std::thread::sleep(Duration::from_secs(10));
    loop {
        let agora = chrono::Local::now().timestamp().max(0) as u64;
        // Durante uma partida, nem isto.
        if app.config().avisar_versao && app.segundos_gravando().is_none() && venceu(com(|m| m.quando), agora) {
            match crate::sistema::baixar_texto("api.github.com", &caminho) {
                // 404 é um projeto ainda sem versão publicada. Qualquer resposta encerra o dia.
                Ok((codigo, corpo)) => {
                    let versao = (codigo == 200).then(|| ler(&corpo)).flatten();
                    registro::anotar(&format!("versão nova: o GitHub respondeu {codigo}, {}", versao.as_deref().unwrap_or("nenhuma publicada")));
                    com(|m| {
                        m.quando = agora;
                        if let Some(v) = versao {
                            m.versao = v;
                        }
                        guardar(m);
                    });
                }
                // Sem internet: tenta de novo mais tarde, calado.
                Err(e) => registro::anotar(&format!("versão nova: sem resposta ({e})")),
            }
        }
        std::thread::sleep(Duration::from_secs(1800));
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn so_anuncia_o_que_e_mais_novo_e_uma_vez() {
        let m = |versao: &str, dispensada: &str| Memoria { quando: 0, versao: versao.into(), dispensada: dispensada.into() };
        assert_eq!(anunciar(&m("1.2.0", ""), "1.1.0").as_deref(), Some("1.2.0"));
        assert_eq!(anunciar(&m("1.10.0", "1.2.0"), "1.9.0").as_deref(), Some("1.10.0"));
        for (v, d) in [("1.1.0", ""), ("1.0.9", ""), ("", ""), ("1.2.0", "1.2.0")] {
            assert!(anunciar(&m(v, d), "1.1.0").is_none(), "{v}");
        }
    }
    #[test]
    fn desconfia_da_resposta() {
        assert_eq!(ler(br#"{"tag_name":"v1.2.0","html_url":"https://exemplo.invalid"}"#).as_deref(), Some("1.2.0"));
        assert_eq!(ler(br#"{"tag_name":"2.0"}"#).as_deref(), Some("2.0"));
        for r in [r#"{"tag_name":"<b>9.9</b>"}"#, r#"{"tag_name":"9"}"#, r#"{"tag_name":"v1..2"}"#, r#"{"message":"Not Found"}"#, "<html>", ""] {
            assert!(ler(r.as_bytes()).is_none(), "{r}");
        }
    }
    #[test]
    fn uma_vez_por_dia() {
        assert!(venceu(0, 1_800_000_000) && venceu(1000, 1000 + DIA) && venceu(5000, 1000));
        assert!(!venceu(1000, 1000 + DIA - 1));
    }
}
