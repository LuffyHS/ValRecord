//! Interface local em 127.0.0.1. Nada fica acessível de fora do PC.
use crate::app::App;
use crate::registro;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::sync::atomic::Ordering::SeqCst;
use std::sync::Arc;
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

pub const PORTA: u16 = 47615;
pub fn endereco() -> String {
    format!("http://127.0.0.1:{PORTA}")
}
const PEDACO: u64 = 8 << 20;

/// Fala com o ValRecord que já está aberto, esperando a resposta por até `ms`.
pub fn pedir(metodo: &str, caminho: &str, ms: u64) -> Option<Value> {
    let mut s = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], PORTA).into(), Duration::from_secs(1)).ok()?;
    s.set_read_timeout(Some(Duration::from_millis(ms))).ok()?;
    let eu = endereco();
    write!(s, "{metodo} {caminho} HTTP/1.1\r\nHost: 127.0.0.1:{PORTA}\r\nOrigin: {eu}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").ok()?;
    let mut r = String::new();
    let _ = s.read_to_string(&mut r);
    serde_json::from_str(r.split_once("\r\n\r\n")?.1).ok()
}

fn cab(n: &str, v: &str) -> Header {
    Header::from_bytes(n.as_bytes(), v.as_bytes()).unwrap()
}
fn valor<'a>(r: &'a Request, nome: &'static str) -> Option<&'a str> {
    r.headers().iter().find(|h| h.field.equiv(nome)).map(|h| h.value.as_str())
}

pub fn servir(app: Arc<App>, s: Server) {
    let s = Arc::new(s);
    let v: Vec<_> = (0..6)
        .map(|_| {
            let (s, app) = (s.clone(), app.clone());
            std::thread::spawn(move || {
                while let Ok(r) = s.recv() {
                    atender(&app, r);
                }
            })
        })
        .collect();
    for t in v {
        let _ = t.join();
    }
}

fn atender(app: &Arc<App>, mut r: Request) {
    // Um site aberto no navegador não pode mandar no app: confere Host e Origin.
    let eu = format!("127.0.0.1:{PORTA}");
    let host_ok = valor(&r, "Host") == Some(eu.as_str());
    let origem_ok = match valor(&r, "Origin") {
        Some(o) => o == endereco(),
        None => *r.method() == Method::Get,
    };
    if !host_ok || !origem_ok {
        let _ = r.respond(Response::empty(403));
        return;
    }
    let url = r.url().split('?').next().unwrap_or("/").to_string();
    if let Some(id) = url.strip_prefix("/video/") {
        let _ = video(app, r, id);
        return;
    }
    if let Some(id) = url.strip_prefix("/miniatura/") {
        let _ = match app.miniatura(id) {
            Ok(b) => r.respond(Response::from_data(b).with_header(cab("Content-Type", "image/jpeg")).with_header(cab("Cache-Control", "max-age=86400"))),
            Err(_) => r.respond(Response::empty(404)),
        };
        return;
    }
    if let Some((id, n)) = url.strip_prefix("/evento/").and_then(|r| r.split_once('/')) {
        let img = n.parse().ok().and_then(|n| app.imagem_evento(id, n).ok());
        let _ = match img {
            Some(b) => r.respond(Response::from_data(b).with_header(cab("Content-Type", "image/bmp"))),
            None => r.respond(Response::empty(404)),
        };
        return;
    }
    if url == "/icone.png" {
        let _ = r.respond(Response::from_data(include_bytes!("../icones/normal.png").as_slice()).with_header(cab("Content-Type", "image/png")));
        return;
    }
    if url == "/" {
        let _ = r.respond(
            // Já nasce com as cores do seu tema, sem piscar.
            Response::from_string(include_str!("ui.html").replacen("data-tema=\"padrao\"", &format!("data-tema=\"{}\"", app.config().tema), 1))
                .with_header(cab("Content-Type", "text/html; charset=utf-8"))
                .with_header(cab("Cache-Control", "no-store")),
        );
        return;
    }
    let mut corpo = String::new();
    let _ = r.as_reader().take(1 << 20).read_to_string(&mut corpo);
    let post = *r.method() == Method::Post;
    let (cod, j) = match api(app, &url, post, &corpo) {
        Ok(v) => (200, v),
        Err(e) => {
            if post {
                registro::anotar(&format!("{url} falhou: {e:#}"));
            }
            (400, json!({ "erro": format!("{e:#}") }))
        }
    };
    let _ = r.respond(
        Response::from_string(j.to_string())
            .with_status_code(StatusCode(cod))
            .with_header(cab("Content-Type", "application/json"))
            .with_header(cab("Cache-Control", "no-store")),
    );
    if url == "/api/sair" && post && cod == 200 {
        app.encerrar();
    }
}

fn api(app: &Arc<App>, url: &str, post: bool, corpo: &str) -> Result<Value> {
    if !post {
        return match url {
            "/api/estado" => Ok(json!({
                "app": "ValRecord",
                "versao": env!("CARGO_PKG_VERSION"),
                "gravando": app.segundos_gravando(),
                "ao_vivo": app.ao_vivo(),
                "marcas": app.total_marcas(),
                "jogo_aberto": app.jogo_aberto.load(SeqCst),
                "encoder": app.encoder_nome(),
                "aviso": app.aviso(),
                "lista": app.lista.load(SeqCst),
                "mostrar": app.mostrar.lock().unwrap().take(),
            })),
            "/api/videos" => {
                let v = app.videos();
                let (usado, livre) = app.espaco(&v);
                Ok(json!({ "videos": v, "usado": usado, "livre": livre }))
            }
            "/api/config" => {
                let mut c = serde_json::to_value(app.config())?;
                c["nivel_monitor"] = json!(app.nivel_no_jogo());
                Ok(c)
            }
            _ => bail!("não existe"),
        };
    }
    let v: Value = serde_json::from_str(if corpo.is_empty() { "{}" } else { corpo })?;
    let id = || v["id"].as_str().context("faltou o vídeo");
    let ids = || serde_json::from_value::<Vec<String>>(v["ids"].clone()).context("faltaram os vídeos");
    let trecho = v["inicio"].as_f64().zip(v["fim"].as_f64());
    match url {
        "/api/gravar" => {
            if v["parar"] == true {
                app.parar.store(true, SeqCst);
            } else {
                app.limpar_erro();
                app.iniciar.store(true, SeqCst);
            }
        }
        "/api/dispensar" => app.limpar_erro(),
        "/api/analisar" => app.analisar(id()?)?,
        "/api/separar" => return Ok(json!({ "criados": app.separar(id()?)? })),
        "/api/marcar" => {
            if !app.marcar() {
                bail!("só dá para marcar durante a gravação");
            }
        }
        "/api/destaques" => drop(app.destaques(id()?, &serde_json::from_value::<Vec<crate::detector::Tipo>>(v["tipos"].clone())?)?),
        "/api/clipe" => {
            let (ini, fim) = trecho.context("faltou o trecho")?;
            return Ok(json!({ "id": app.clipe(id()?, ini, fim, v["nome"].as_str().unwrap_or(""))? }));
        }
        "/api/montagem" => app.montagem(&ids()?)?,
        "/api/favoritar" => app.favoritar(&ids()?, v["sim"] == true)?,
        "/api/lixeira" => app.lixeira(&ids()?, v["entra"] == true)?,
        "/api/apagar" => app.apagar(&ids()?)?,
        "/api/config" => {
            let (antes, c) = app.mudar_config(&v)?;
            if c.iniciar_com_windows != antes.iniciar_com_windows {
                crate::sistema::iniciar_com_windows(c.iniciar_com_windows);
            }
            let ligou = c.semana && !antes.semana;
            if ligou {
                // Se o vídeo da semana tinha sido apagado, ele volta.
                let _ = std::fs::remove_file(crate::config::dados().join("semana.txt"));
            }
            let entram_mais = c.semana && c.semana_kills < antes.semana_kills;
            if ligou || entram_mais || (c.clipes && !antes.clipes) {
                let a = app.clone();
                std::thread::spawn(move || a.arrumar());
            }
        }
        "/api/escolher-pasta" => return Ok(json!({ "pasta": crate::sistema::escolher_pasta() })),
        "/api/pasta" => crate::sistema::mostrar_na_pasta(&app.arquivo(id()?)?),
        "/api/abrir" => crate::bandeja::abrir(app),
        "/api/sair" => {} // encerra depois de responder
        _ => bail!("não existe"),
    }
    Ok(json!({ "ok": true }))
}

/// "bytes=a-b" -> (a, b), limitado a um pedaço por vez.
fn faixa(h: Option<&str>, total: u64) -> Option<(u64, u64)> {
    let (a, b) = h?.strip_prefix("bytes=")?.split_once('-')?;
    let ultimo = total.checked_sub(1)?;
    let (a, b) = if a.is_empty() {
        (total.saturating_sub(b.parse().ok()?), ultimo)
    } else {
        (a.parse().ok()?, b.parse().unwrap_or(ultimo).min(ultimo))
    };
    (a <= b).then_some((a, b.min(a + PEDACO - 1)))
}

fn video(app: &App, r: Request, id: &str) -> Result<()> {
    let Ok(p) = app.arquivo(id) else {
        return Ok(r.respond(Response::empty(404))?);
    };
    let mut f = std::fs::File::open(p)?;
    let total = f.metadata()?.len();
    let tipo = cab("Content-Type", "video/mp4");
    let aceita = cab("Accept-Ranges", "bytes");
    let Some((a, b)) = faixa(valor(&r, "Range"), total) else {
        return Ok(r.respond(Response::new(StatusCode(200), vec![tipo, aceita], f, Some(total as usize), None))?);
    };
    f.seek(SeekFrom::Start(a))?;
    let mut buf = Vec::with_capacity((b - a + 1) as usize);
    f.take(b - a + 1).read_to_end(&mut buf)?;
    let n = buf.len();
    let cr = cab("Content-Range", &format!("bytes {a}-{b}/{total}"));
    r.respond(Response::new(StatusCode(206), vec![tipo, aceita, cr], Cursor::new(buf), Some(n), None))?;
    Ok(())
}

#[cfg(test)]
mod testes {
    use super::*;
    #[test]
    fn faixas() {
        assert_eq!(faixa(Some("bytes=0-99"), 1000), Some((0, 99)));
        assert_eq!(faixa(Some("bytes=900-"), 1000), Some((900, 999)));
        assert_eq!(faixa(Some("bytes=-10"), 1000), Some((990, 999)));
        assert_eq!(faixa(Some("bytes=1000-"), 1000), None);
        assert_eq!(faixa(Some("bytes=0-"), 100 << 20), Some((0, PEDACO - 1)));
        assert_eq!(faixa(None, 1000), None);
    }
}
