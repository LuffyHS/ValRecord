//! Interface local em 127.0.0.1. Nada fica acessível de fora do PC.
use crate::app::App;
use crate::registro;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicU16, Ordering::SeqCst};
use std::sync::Arc;
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

/// A porta de sempre. Se outro programa a usa, o app passa para uma das reservas.
const PADRAO: u16 = 47615;
/// A última (0) deixa o Windows escolher uma livre.
const RESERVAS: [u16; 5] = [PADRAO, 47616, 47617, 47618, 0];
/// A porta desta execução. 0 = ainda não se sabe.
static ATUAL: AtomicU16 = AtomicU16::new(0);

fn arquivo_da_porta() -> std::path::PathBuf {
    crate::config::base().join("porta.txt")
}
fn lembrada() -> Option<u16> {
    std::fs::read_to_string(arquivo_da_porta()).ok()?.trim().parse().ok().filter(|p| *p != 0 && *p != PADRAO)
}
/// A porta em que o ValRecord atende: a desta execução ou a do que já está aberto.
pub fn porta() -> u16 {
    match ATUAL.load(SeqCst) {
        // O arquivo pode ser de outra vez: só vale se um ValRecord responder nela.
        0 => lembrada().filter(|p| estado_em(*p).is_some()).unwrap_or(PADRAO),
        p => p,
    }
}
pub fn endereco() -> String {
    format!("http://127.0.0.1:{}", porta())
}

/// O que há nas portas do app.
pub enum Lugar {
    Livre(Server),
    /// Outro ValRecord já atende, e este é o estado dele.
    Aberto(Value),
    Nenhum,
}

/// Guarda a porta desta execução, para o instalador e para uma próxima cópia do app.
pub fn anotar_porta() {
    let p = porta();
    let _ = if p == PADRAO { std::fs::remove_file(arquivo_da_porta()) } else { std::fs::write(arquivo_da_porta(), p.to_string()) };
}

/// Toma uma porta para esta execução.
pub fn tomar(porta: u16) -> Option<Server> {
    let s = Server::http(("127.0.0.1", porta)).ok()?;
    let p = s.server_addr().to_ip()?.port();
    ATUAL.store(p, SeqCst);
    Some(s)
}

/// Procura um ValRecord aberto e, se não houver, a primeira porta livre.
pub fn procurar() -> Lugar {
    procurar_em(lembrada(), &RESERVAS)
}
fn procurar_em(lembrada: Option<u16>, portas: &[u16]) -> Lugar {
    // A lembrada vem antes: a porta de sempre pode ter ficado livre com o app aberto na outra.
    let aberto = |p: u16| {
        estado_em(p).map(|e| {
            ATUAL.store(p, SeqCst);
            Lugar::Aberto(e)
        })
    };
    if let Some(l) = lembrada.and_then(aberto) {
        return l;
    }
    portas.iter().find_map(|&p| tomar(p).map(Lugar::Livre).or_else(|| aberto(p))).unwrap_or(Lugar::Nenhum)
}
fn estado_em(porta: u16) -> Option<Value> {
    pedir_em(porta, "GET", "/api/estado", 3000).filter(|e| e["app"] == "ValRecord")
}
const PEDACO: u64 = 8 << 20;

/// Fala com o ValRecord que já está aberto, esperando a resposta por até `ms`.
pub fn pedir(metodo: &str, caminho: &str, ms: u64) -> Option<Value> {
    pedir_em(porta(), metodo, caminho, ms)
}
fn pedir_em(porta: u16, metodo: &str, caminho: &str, ms: u64) -> Option<Value> {
    let mut s = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], porta).into(), Duration::from_secs(1)).ok()?;
    s.set_read_timeout(Some(Duration::from_millis(ms))).ok()?;
    // De uma vez só: em pedaços, quem atende poderia responder e fechar antes de ler tudo.
    let pedido = format!("{metodo} {caminho} HTTP/1.1\r\nHost: 127.0.0.1:{porta}\r\nOrigin: http://127.0.0.1:{porta}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    s.write_all(pedido.as_bytes()).ok()?;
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

/// Um site aberto no navegador não pode mandar no app, nem mostrá-lo dentro dele. O navegador
/// conta de onde vem cada pedido; o que não vem de um navegador não tem esse campo.
fn confiavel(porta: u16, get: bool, host: Option<&str>, origem: Option<&str>, site: Option<&str>) -> bool {
    let eu = format!("127.0.0.1:{porta}");
    let origem_ok = origem.map_or(get, |o| o.strip_prefix("http://") == Some(eu.as_str()));
    host == Some(eu.as_str()) && origem_ok && matches!(site, None | Some("same-origin" | "none"))
}

fn atender(app: &Arc<App>, mut r: Request) {
    if !confiavel(porta(), *r.method() == Method::Get, valor(&r, "Host"), valor(&r, "Origin"), valor(&r, "Sec-Fetch-Site")) {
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
                .with_header(cab("Content-Security-Policy", "frame-ancestors 'none'"))
                .with_header(cab("X-Frame-Options", "DENY"))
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
                "avisa_versao": crate::novidade::existe(),
                "nova": app.config().avisar_versao.then(crate::novidade::nova).flatten(),
                "lista": app.lista.load(SeqCst),
                "mostrar": app.mostrar.lock().unwrap().take(),
            })),
            "/api/videos" => {
                let v = app.videos();
                let (usado, livre) = app.espaco(&v);
                Ok(json!({ "videos": v, "usado": usado, "livre": livre }))
            }
            "/api/partidas" => Ok(json!(crate::historico::partidas(app))),
            "/api/config" => {
                let mut c = serde_json::to_value(app.config())?;
                c["nivel_monitor"] = json!(app.nivel_no_jogo());
                Ok(c)
            }
            "/api/microfones" => Ok(crate::audio::microfones().into_iter().map(|(id, nome)| json!({ "id": id, "nome": nome })).collect()),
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
        "/api/novidade" => {
            // Abrir a página não é atualizar: o aviso só some quando é fechado.
            if v["abrir"] == true {
                crate::novidade::abrir_pagina();
            } else {
                crate::novidade::dispensar();
            }
        }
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
        "/api/vertical" => {
            let formato = v["formato"].as_str().and_then(crate::vertical::Formato::ler).context("faltou o formato")?;
            return Ok(json!({ "id": app.vertical(id()?, formato)? }));
        }
        "/api/enviar" => {
            let lugar = v["lugar"].as_str().and_then(crate::enviar::Lugar::ler).context("faltou o lugar")?;
            let (id, bytes) = app.enviar(id()?, lugar)?;
            return Ok(json!({ "id": id, "bytes": bytes }));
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
        "/api/microfone" => {
            let nivel = crate::audio::nivel(v["id"].as_str().filter(|i| !i.is_empty()).context("Escolha um microfone")?, v["ruido"].as_str().and_then(crate::ruido::Nivel::de));
            return Ok(json!({ "nivel": nivel.map_err(anyhow::Error::msg)? }));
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
    use std::net::TcpListener;

    /// Um programa qualquer numa porta: responde sempre a mesma coisa.
    fn ocupar(resposta: &'static str) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let p = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let mut s = s;
                let _ = s.read(&mut [0; 1024]);
                let _ = write!(s, "HTTP/1.1 200 OK\r\n\r\n{resposta}");
            }
        });
        p
    }
    #[test]
    fn porta_ocupada_passa_para_a_proxima() {
        let outro = ocupar("{\"app\":\"Outro\"}");
        let Lugar::Livre(s) = procurar_em(None, &[outro, 0]) else { panic!("devia haver uma porta livre") };
        let p = s.server_addr().to_ip().unwrap().port();
        assert!(p != outro && p != 0);
        assert_eq!(endereco(), format!("http://127.0.0.1:{p}"));
        assert!(matches!(procurar_em(None, &[outro]), Lugar::Nenhum));
        // Um ValRecord já aberto, na porta de sempre ou na lembrada, não ganha uma segunda cópia.
        let nosso = ocupar("{\"app\":\"ValRecord\",\"versao\":\"9\"}");
        assert!(matches!(procurar_em(None, &[outro, nosso, 0]), Lugar::Aberto(e) if e["versao"] == "9"));
        assert!(matches!(procurar_em(Some(nosso), &[0]), Lugar::Aberto(_)));
        assert!(matches!(procurar_em(Some(outro), &[0]), Lugar::Livre(_)));
    }
    #[test]
    fn so_a_propria_janela_manda_no_app() {
        let (h, o) = (Some("127.0.0.1:5000"), Some("http://127.0.0.1:5000"));
        assert!(confiavel(5000, true, h, None, Some("none"))); // a janela abrindo
        assert!(confiavel(5000, false, h, o, Some("same-origin")));
        assert!(confiavel(5000, false, h, o, None)); // outra cópia do app
        assert!(!confiavel(5000, false, h, None, None));
        assert!(!confiavel(5000, true, h, None, Some("cross-site"))); // dentro de um site
        assert!(!confiavel(5000, true, h, None, Some("same-site"))); // outra porta deste PC
        assert!(!confiavel(5000, true, Some("site.com"), None, None));
        assert!(!confiavel(5000, false, h, Some("https://site.com"), None));
        assert!(!confiavel(5001, false, h, o, None));
    }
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
