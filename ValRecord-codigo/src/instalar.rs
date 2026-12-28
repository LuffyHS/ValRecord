//! Instalação e atualização, sempre com os mesmos vídeos e ajustes.
//!
//! O instalador (`instalador/ValRecord.nsi`) cuida das telas, dos arquivos e do registro do
//! Windows. O que depende de conhecer o app fica aqui, e ele pede pela linha de comando:
//! achar e encerrar a versão antiga, terminar a instalação e limpar ao desinstalar.
//!
//! Uma cópia solta, aberta de outra pasta, também atualiza a que já existe: encerra a que está
//! em uso, troca os arquivos dela e abre de lá.
use crate::config::{base, dados, salvar_json};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

const NOSSA: &str = env!("CARGO_PKG_VERSION");
const PROGRAMA: &str = "ValRecord.exe";
/// Só a pasta feita pelo instalador tem este arquivo.
const DESINSTALADOR: &str = "Desinstalar.exe";
/// O programa por último: se algo falhar antes dele, a versão antiga continua funcionando.
const ARQUIVOS: [&str; 6] = ["ffmpeg.exe", "ffmpeg-LICENSE.txt", "ffmpeg-captura.patch", "supressor-LICENSE.txt", "README.md", PROGRAMA];
/// Quem é aberto pela atualização avisa que ela deu certo.
pub const ATUALIZADO: &str = "--atualizado";
static FALHA: OnceLock<String> = OnceLock::new();

/// Onde o app mora, e em que versão.
#[derive(Serialize, Deserialize)]
struct Casa {
    pasta: PathBuf,
    versao: String,
}

/// Por que a atualização não deu certo, para mostrar na janela.
pub fn falhou() -> Option<&'static str> {
    FALHA.get().map(String::as_str)
}

fn casa() -> Option<Casa> {
    let c: Casa = serde_json::from_slice(&std::fs::read(base().join("instalado.json")).ok()?).ok()?;
    c.pasta.join(PROGRAMA).exists().then_some(c)
}
fn instalada(pasta: &Path) -> bool {
    pasta.join(DESINSTALADOR).exists()
}
fn morar(pasta: &Path) {
    let _ = salvar_json(&dados().join("instalado.json"), &Casa { pasta: pasta.into(), versao: NOSSA.into() });
}

/// "0.8.1" é mais nova que "0.8.0", e "0.10.0" mais nova que as duas.
pub fn numeros(v: &str) -> Vec<u32> {
    v.split('.').map(|n| n.parse().unwrap_or(0)).collect()
}

/// Troca os arquivos da pasta `para` pelos que estão ao lado de `eu` (o programa novo).
fn trocar(eu: &Path, para: &Path) -> Result<()> {
    let de = eu.parent().context("pasta desconhecida")?;
    let mut prontos = Vec::new();
    // Primeiro copia tudo com outro nome: a parte demorada ainda não mexe na versão antiga.
    for n in ARQUIVOS {
        let origem = if n == PROGRAMA { eu.to_path_buf() } else { de.join(n) };
        if !origem.exists() && !n.ends_with(".exe") {
            continue;
        }
        let novo = para.join(format!("{n}.novo"));
        std::fs::write(&novo, std::fs::read(&origem)?).with_context(|| format!("não consegui gravar em {}", para.display()))?;
        prontos.push((novo, para.join(n)));
    }
    for (novo, destino) in &prontos {
        substituir(novo, destino)?;
    }
    Ok(())
}

/// Um programa em uso não pode ser apagado, mas o Windows deixa mudar o nome dele.
fn substituir(novo: &Path, destino: &Path) -> Result<()> {
    let velho = destino.with_extension("velho");
    for _ in 0..20 {
        if std::fs::rename(novo, destino).is_ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(&velho);
        if std::fs::rename(destino, &velho).is_ok() {
            if std::fs::rename(novo, destino).is_ok() {
                let _ = std::fs::remove_file(&velho);
                return Ok(());
            }
            let _ = std::fs::rename(&velho, destino);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    bail!("{} está em uso", destino.file_name().unwrap_or_default().to_string_lossy())
}

/// Tira o que uma atualização pode ter deixado para trás.
fn faxina(pasta: &Path) {
    for n in ARQUIVOS {
        let _ = std::fs::remove_file(pasta.join(format!("{n}.novo")));
        let _ = std::fs::remove_file(pasta.join(n).with_extension("velho"));
    }
}

fn guia_do_app(pasta: &Path) -> bool {
    std::fs::read_to_string(pasta.join("README.md")).is_ok_and(|t| t.starts_with("# ValRecord"))
}

/// Tira da pasta só o que veio com o ValRecord. Se houver mais alguma coisa, ela fica.
fn apagar_programa(pasta: &Path) {
    faxina(pasta);
    let nossa_guia = guia_do_app(pasta);
    for n in ARQUIVOS {
        if n != "README.md" || nossa_guia {
            let _ = std::fs::remove_file(pasta.join(n));
        }
    }
    // Estas só somem se estiverem vazias. Ao extrair um ZIP, o Windows cria uma dentro da outra.
    let _ = std::fs::remove_dir(pasta);
    if let Some(p) = pasta.parent().filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("ValRecord"))) {
        let _ = std::fs::remove_dir(p);
    }
}

/// O recado do app para o instalador. As pastas são numeradas a partir de 1. Em UTF-16, o texto
/// do próprio Windows, porque um caminho pode ter acentos.
fn recado(ligar: bool, antigas: &[PathBuf]) -> Vec<u8> {
    let mut t = format!("\u{feff}[v]\r\nligar={}\r\nantigas={}\r\n", ligar as u8, antigas.len());
    for (i, p) in antigas.iter().enumerate() {
        t += &format!("{}={}\r\n", i + 1, p.display());
    }
    t.encode_utf16().flat_map(u16::to_le_bytes).collect()
}
fn antigas_do_recado(b: &[u8]) -> Vec<PathBuf> {
    let t = String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>());
    t.lines().filter_map(|l| l.split_once('=')).filter(|(k, _)| k.parse::<u32>().is_ok()).map(|(_, p)| p.into()).collect()
}

/// Ao desinstalar: apaga o que o app refaz sozinho e, com `tudo`, os ajustes e as marcações
/// das kills. Um vídeo seu nunca é apagado, nem que a pasta dos vídeos seja esta.
fn limpar(base: &Path, tudo: bool) {
    let itens = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let ext = |p: &Path, e: &str| p.extension().is_some_and(|x| x == e);
    for n in ["janela", "janela-segura", "miniaturas", "enviar", "tmp", "carimbos", "analises"] {
        let _ = std::fs::remove_dir_all(base.join(n));
    }
    for p in itens(base) {
        let refaz = ext(&p, "log") || p.ends_with("instalado.json") || p.ends_with("montagem.txt") || p.ends_with("porta.txt");
        if refaz || (tudo && (ext(&p, "json") || ext(&p, "txt") || ext(&p, "novo"))) {
            let _ = std::fs::remove_file(p);
        }
    }
    if tudo {
        // Cada vídeo tem uma ficha e uma pasta com os recortes do kill feed.
        for p in itens(&base.join("videos")) {
            if ext(&p, "json") || ext(&p, "novo") {
                let _ = std::fs::remove_file(p);
            } else if p.is_dir() {
                for r in itens(&p).into_iter().filter(|r| ext(r, "bmp")) {
                    let _ = std::fs::remove_file(r);
                }
                let _ = std::fs::remove_dir(p);
            }
        }
    }
    let _ = std::fs::remove_dir(base.join("videos"));
    let _ = std::fs::remove_dir(base);
}

fn iguais(eu: &Path, casa: &Path) -> bool {
    let tam = |p: PathBuf| p.metadata().map(|m| m.len()).ok();
    let de = eu.parent().unwrap_or(eu);
    tam(eu.into()) == tam(casa.join(PROGRAMA)) && tam(de.join("ffmpeg.exe")) == tam(casa.join("ffmpeg.exe"))
}

#[cfg(windows)]
fn mesma(a: &Path, b: &Path) -> bool {
    a == b || a.canonicalize().is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b))
}

/// Um pedido do instalador ou do desinstalador. `None` no uso normal do app.
#[cfg(windows)]
pub fn pedido() -> Option<i32> {
    let a: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let sim = |n: usize| a.get(n).is_some_and(|x| x.as_os_str() == "sim");
    Some(match a.first()?.to_str()? {
        "--situacao" => situacao(a.get(1)?, a.get(2)?),
        "--encerrar" => encerrar(),
        "--atalho" => !crate::identidade::do_atalho(a.get(1)?) as i32,
        "--instalado" => instalado(sim(1), a.get(2)),
        "--limpar" => {
            limpar(&base(), sim(1));
            0
        }
        _ => return None,
    })
}

/// Conta ao instalador o que ele vai encontrar neste PC: se o app abre com o Windows (sem nenhum
/// ajuste salvo, a caixa começa marcada) e as pastas com versões antigas, fora a de `novo`.
#[cfg(windows)]
fn situacao(resposta: &Path, novo: &Path) -> i32 {
    use crate::sistema;
    // Do que está em uso para o que o Windows só lembra de ter aberto um dia. Deste, só conta o
    // que tem a cara do pacote: o ValRecord com o ffmpeg e a guia ao lado.
    let em_uso = [sistema::outra_copia().map(|c| c.1), casa().map(|c| c.pasta.join(PROGRAMA)), sistema::abre_com_windows()];
    let lembrados = sistema::ja_abertos().into_iter().filter(|p| p.parent().is_some_and(|p| p.join("ffmpeg.exe").exists() && guia_do_app(p)));
    let mut antigas: Vec<PathBuf> = Vec::new();
    for p in em_uso.into_iter().flatten().chain(lembrados) {
        let Some(pasta) = p.parent().filter(|_| p.exists()) else { continue };
        if !instalada(pasta) && novo.parent().is_some_and(|n| !mesma(pasta, n)) && !antigas.iter().any(|a| mesma(a, pasta)) {
            antigas.push(pasta.into());
        }
    }
    let ligar = !base().join("config.json").exists() || crate::config::Config::ler().iniciar_com_windows;
    std::fs::write(resposta, recado(ligar, &antigas)).is_err() as i32
}

/// Encerra o ValRecord que estiver aberto. 0: pode trocar os arquivos. 1: está gravando uma
/// partida, e nada foi feito. 2: não encerrou.
#[cfg(windows)]
fn encerrar() -> i32 {
    use crate::{servidor::pedir, sistema};
    let ate = std::time::Instant::now() + Duration::from_secs(30);
    while std::time::Instant::now() < ate {
        let aberta = sistema::outra_copia();
        match pedir("GET", "/api/estado", 2000).filter(|e| e["app"] == "ValRecord") {
            Some(e) if !e["gravando"].is_null() => return 1,
            Some(_) => drop(pedir("POST", "/api/sair", 300)),
            None if aberta.is_none() => return 0,
            None => {} // ainda abrindo, ou já saindo
        }
        match aberta {
            Some((pid, _)) => drop(sistema::esperar_fim(pid, Duration::from_secs(6))),
            None => std::thread::sleep(Duration::from_millis(300)),
        }
    }
    2
}

/// Os arquivos já estão no lugar: o app passa a morar aqui, e as versões antigas do recado saem.
#[cfg(windows)]
fn instalado(com_windows: bool, recado: Option<&PathBuf>) -> i32 {
    let Some(aqui) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.to_path_buf())) else { return 1 };
    morar(&aqui);
    let mut c = crate::config::Config::ler();
    c.iniciar_com_windows = com_windows;
    let _ = c.salvar();
    crate::sistema::iniciar_com_windows(com_windows);
    for p in recado.and_then(|r| std::fs::read(r).ok()).map(|b| antigas_do_recado(&b)).unwrap_or_default() {
        if !mesma(&p, &aqui) {
            apagar_programa(&p);
        }
    }
    0
}

#[cfg(not(windows))]
pub fn tomar_o_lugar() -> bool {
    let _ = (morar as fn(&Path), casa as fn() -> Option<Casa>, instalada as fn(&Path) -> bool, apagar_programa as fn(&Path), limpar as fn(&Path, bool));
    let _ = (recado as fn(bool, &[PathBuf]) -> Vec<u8>, antigas_do_recado as fn(&[u8]) -> Vec<PathBuf>);
    let _ = (trocar as fn(&Path, &Path) -> Result<()>, faxina as fn(&Path), iguais as fn(&Path, &Path) -> bool, numeros as fn(&str) -> Vec<u32>);
    false
}
#[cfg(not(windows))]
pub fn pedido() -> Option<i32> {
    None
}

/// Verdadeiro se outro processo assumiu, e este só tem que terminar.
#[cfg(windows)]
pub fn tomar_o_lugar() -> bool {
    use crate::servidor::pedir;
    use crate::sistema;
    let Some((eu, aqui)) = std::env::current_exe().ok().and_then(|e| Some((e.clone(), e.parent()?.to_path_buf()))) else { return false };
    let guardada = casa();
    // Aberto da pasta onde mora: é o dia a dia. A que o instalador fez vale mais que qualquer outra.
    if instalada(&aqui) || guardada.as_ref().is_some_and(|c| mesma(&c.pasta, &aqui)) {
        faxina(&aqui);
        morar(&aqui);
        return false;
    }
    let mut aberta = sistema::outra_copia();
    let da_guardada = || guardada.as_ref().map(|c| c.pasta.clone());
    let da_aberta = || aberta.as_ref().and_then(|a| a.1.parent().map(Path::to_path_buf));
    let casa = da_guardada().filter(|c| instalada(c)).or_else(da_aberta).or_else(da_guardada).filter(|c| !mesma(c, &aqui));
    if !crate::ff::existe() {
        // Copiaram só o programa, ou ele foi aberto de dentro de um ZIP.
        sistema::mensagem("Falta o ffmpeg.exe, que fica na mesma pasta deste programa. Abra o instalador do ValRecord para arrumar.");
        return true;
    }
    let Some(casa) = casa else {
        morar(&aqui);
        return false;
    };
    // Dois cliques seguidos: um só cuida disso.
    let Some(_unico) = sistema::sou_o_unico("ValRecordAtualizando") else { return true };
    let mut estado = serde_json::Value::Null;
    if let Some((pid, _)) = aberta {
        match (0..3).find_map(|_| pedir("GET", "/api/estado", 2000)) {
            Some(e) => estado = e,
            // Sem resposta porque já estava encerrando.
            None if sistema::esperar_fim(pid, Duration::from_secs(8)) => aberta = None,
            None => {
                sistema::mensagem("O ValRecord que já está aberto não respondeu. Encerre-o no Gerenciador de Tarefas e abra este de novo.");
                return true;
            }
        }
    }
    if !estado["gravando"].is_null() {
        sistema::mensagem("O ValRecord está gravando uma partida agora. Abra a versão nova quando ela terminar.");
        return true;
    }
    let dela = estado["versao"].as_str().map(String::from).or(guardada.map(|c| c.versao)).unwrap_or_default();
    let passar_a_vez = || {
        sistema::ceder_foco();
        if aberta.is_none() || pedir("POST", "/api/abrir", 3000).is_none() {
            abrir(&casa, &[]);
        }
        true
    };
    if numeros(NOSSA) < numeros(&dela) {
        let onde = casa.display();
        if !sistema::pergunta(&format!("O ValRecord {dela}, mais novo que este, já está em {onde}.\n\nQuer voltar para a versão {NOSSA}?")) {
            return passar_a_vez();
        }
    } else if dela == NOSSA && iguais(&eu, &casa) {
        return passar_a_vez();
    }
    let _cartaz = sistema::cartaz("Atualizando o ValRecord…");
    if let Some((pid, _)) = aberta {
        pedir("POST", "/api/sair", 300);
        if !sistema::esperar_fim(pid, Duration::from_secs(25)) {
            sistema::mensagem("O ValRecord antigo não encerrou. Encerre-o no Gerenciador de Tarefas e abra este de novo.");
            std::process::exit(0);
        }
    }
    match trocar(&eu, &casa) {
        Ok(()) => {
            crate::registro::anotar(&format!("atualizado de {} para {NOSSA}", if dela.is_empty() { "?" } else { &dela }));
            morar(&casa);
            if instalada(&casa) {
                sistema::anotar_versao(NOSSA);
            }
            sistema::ceder_foco();
            if abrir(&casa, &[ATUALIZADO]) {
                // Termina já: fechar o aviso antes tiraria o foco da janela que está abrindo.
                std::process::exit(0);
            }
            false
        }
        Err(e) => {
            // A versão nova funciona de onde está: melhor que ficar sem nenhuma.
            faxina(&casa);
            crate::registro::anotar(&format!("a atualização falhou: {e:#}"));
            let _ = FALHA.set(format!("Não consegui trocar a versão antiga ({e:#}). Abri a nova da pasta em que ela está: {}", aqui.display()));
            morar(&aqui);
            false
        }
    }
}

/// Abre a cópia instalada, sem prender a pasta desta.
#[cfg(windows)]
fn abrir(casa: &Path, args: &[&str]) -> bool {
    std::process::Command::new(casa.join(PROGRAMA)).args(args).current_dir(casa).spawn().is_ok()
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn compara_versoes() {
        assert!(numeros("0.8.1") > numeros("0.8.0") && numeros("0.10.0") > numeros("0.9.9") && numeros("1.0.0") > numeros("0.99.0"));
        assert!(numeros("0.8.0") > numeros("0.7.2") && numeros("0.8.0") > numeros(""));
    }

    #[test]
    fn troca_os_arquivos_da_versao_antiga() {
        let base = std::env::temp_dir().join(format!("valrecord-instalar-{}", std::process::id()));
        let (nova, casa) = (base.join("baixada"), base.join("casa"));
        for p in [&nova, &casa] {
            std::fs::create_dir_all(p).unwrap();
        }
        let ler = |p: PathBuf| std::fs::read_to_string(p).unwrap();
        for n in ARQUIVOS {
            std::fs::write(casa.join(n), "antigo").unwrap();
            std::fs::write(nova.join(n), format!("novo {n}")).unwrap();
        }
        std::fs::write(casa.join("coisa do usuario.txt"), "minha").unwrap();
        // O programa baixado pode ter ganhado outro nome.
        let eu = nova.join("ValRecord (1).exe");
        std::fs::rename(nova.join(PROGRAMA), &eu).unwrap();
        std::fs::write(&eu, "novo ValRecord.exe").unwrap();
        trocar(&eu, &casa).unwrap();
        for n in ARQUIVOS {
            assert_eq!(ler(casa.join(n)), format!("novo {n}"));
        }
        assert_eq!(ler(casa.join("coisa do usuario.txt")), "minha");
        assert_eq!(std::fs::read_dir(&casa).unwrap().count(), ARQUIVOS.len() + 1);
        assert!(iguais(&eu, &casa));
        // Faltou o ffmpeg no pacote: nada muda na casa.
        std::fs::write(casa.join(PROGRAMA), "antigo").unwrap();
        std::fs::remove_file(nova.join("ffmpeg.exe")).unwrap();
        assert!(trocar(&eu, &casa).is_err());
        assert_eq!(ler(casa.join(PROGRAMA)), "antigo");
        faxina(&casa);
        assert_eq!(std::fs::read_dir(&casa).unwrap().count(), ARQUIVOS.len() + 1);
        std::fs::remove_dir_all(base).unwrap();
    }

    fn arvore(p: &Path) -> Vec<String> {
        let mut v = Vec::new();
        for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
            v.push(e.file_name().to_string_lossy().into_owned());
            v.extend(arvore(&e.path()).into_iter().map(|f| format!("{}/{f}", e.file_name().to_string_lossy())));
        }
        v.sort();
        v
    }
    fn criar(base: &Path, arquivos: &[&str]) {
        for a in arquivos {
            std::fs::create_dir_all(base.join(a).parent().unwrap()).unwrap();
            std::fs::write(base.join(a), if a.ends_with("README.md") { "# ValRecord\n" } else { "x" }).unwrap();
        }
    }

    #[test]
    fn apaga_a_versao_antiga_e_mais_nada() {
        let base = std::env::temp_dir().join(format!("valrecord-apagar-{}", std::process::id()));
        let nossos = ["ValRecord.exe", "ffmpeg.exe", "README.md", "ffmpeg-LICENSE.txt", "ffmpeg-captura.patch", "supressor-LICENSE.txt", "ffmpeg.exe.novo", "ValRecord.velho"];
        // Uma pasta só dele: some inteira, com a de fora que o Windows criou ao extrair.
        criar(&base.join("ValRecord (2)/ValRecord"), &nossos);
        apagar_programa(&base.join("ValRecord (2)/ValRecord"));
        assert!(!base.join("ValRecord (2)").exists() && base.exists());
        // A de fora fica se tiver outra coisa, ou se o nome dela não vier do app.
        criar(&base.join("ValRecord/ValRecord"), &nossos);
        criar(&base.join("ValRecord"), &["nota.txt"]);
        criar(&base.join("Jogos/ValRecord"), &nossos);
        apagar_programa(&base.join("ValRecord/ValRecord"));
        apagar_programa(&base.join("Jogos/ValRecord"));
        assert_eq!(arvore(&base), ["Jogos", "ValRecord", "ValRecord/nota.txt"]);
        // Extraído no meio das suas coisas: só saem os arquivos do app.
        criar(&base.join("mista"), &nossos);
        criar(&base.join("mista"), &["foto.png", "Destaques/partida.mp4"]);
        std::fs::write(base.join("mista/README.md"), "# Meu projeto").unwrap();
        apagar_programa(&base.join("mista"));
        assert_eq!(arvore(&base.join("mista")), ["Destaques", "Destaques/partida.mp4", "README.md", "foto.png"]);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn o_recado_vai_e_volta() {
        let pastas = [PathBuf::from("D:\\Vídeos\\ValRecord 0.7.2\\ValRecord"), "E:\\a=b".into()];
        assert_eq!(antigas_do_recado(&recado(true, &pastas)), pastas);
        assert!(antigas_do_recado(&recado(false, &[])).is_empty() && antigas_do_recado(&[]).is_empty());
    }

    #[test]
    fn desinstalar_nunca_apaga_um_video() {
        let base = std::env::temp_dir().join(format!("valrecord-limpar-{}", std::process::id()));
        let refaz = ["janela/Default/Cache/a", "miniaturas/1.jpg", "enviar/copia.mp4", "tmp/p.mp4", "registro.log", "registro.antigo.log", "instalado.json"];
        let seus = ["config.json", "semana.txt", "videos/ab.json", "videos/ab/0.bmp", "videos/ab/1.bmp"];
        criar(&base, &refaz);
        criar(&base, &seus);
        limpar(&base, false);
        assert_eq!(arvore(&base), ["config.json", "semana.txt", "videos", "videos/ab", "videos/ab.json", "videos/ab/0.bmp", "videos/ab/1.bmp"]);
        // Alguém escolheu esta mesma pasta para os vídeos.
        criar(&base, &refaz);
        criar(&base, &["videos/Destaques/a.mp4", "Partidas/b.mp4"]);
        limpar(&base, true);
        assert_eq!(arvore(&base), ["Partidas", "Partidas/b.mp4", "videos", "videos/Destaques", "videos/Destaques/a.mp4"]);
        std::fs::remove_dir_all(&base).unwrap();
        // O caso comum: não sobra nada.
        criar(&base, &refaz);
        criar(&base, &seus);
        limpar(&base, true);
        assert!(!base.exists());
    }
}
