//! O que passa pelo ffmpeg fora da gravação: análise de vídeos prontos, corte,
//! montagem e miniatura. Nada aqui recodifica o vídeo (isso é com o `igualar`).
use crate::detector::Tipo;
use crate::mp4;
use crate::tela::{self, Tela, Vigia};
use anyhow::{bail, Context, Result};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn programa(nome: &str) -> PathBuf {
    let arq = if cfg!(windows) { format!("{nome}.exe") } else { nome.to_string() };
    std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.join(&arq)))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from(arq))
}

/// O ffmpeg está ao lado do app, ou instalado no PC?
#[cfg_attr(not(windows), allow(dead_code))]
pub fn existe() -> bool {
    let p = programa("ffmpeg");
    p.exists() || std::env::var_os("PATH").is_some_and(|v| std::env::split_paths(&v).any(|d| d.join(&p).exists()))
}

/// `leve`: prioridade abaixo do normal, para nunca disputar CPU com o jogo.
pub fn comando(nome: &str, leve: bool) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(programa(nome));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const SEM_JANELA: u32 = 0x0800_0000;
        const ABAIXO_DO_NORMAL: u32 = 0x4000;
        c.creation_flags(SEM_JANELA | if leve { ABAIXO_DO_NORMAL } else { 0 });
    }
    let _ = leve;
    c
}

fn rodar(c: &mut Command) -> Result<()> {
    let s = c.stdin(Stdio::null()).output().context("não consegui executar o ffmpeg")?;
    if !s.status.success() {
        bail!("ffmpeg: {}", String::from_utf8_lossy(&s.stderr).trim());
    }
    Ok(())
}

pub fn duracao(v: &Path) -> Result<f64> {
    if let Some(d) = mp4::duracao(v) {
        return Ok(d);
    }
    // MP4 fora do comum: pergunta ao ffmpeg, que descreve o arquivo no texto de erro.
    let s = comando("ffmpeg", true).arg("-hide_banner").arg("-i").arg(v).stdin(Stdio::null()).output().context("não consegui executar o ffmpeg")?;
    let t = String::from_utf8_lossy(&s.stderr);
    let d = t.split_once("Duration: ").and_then(|(_, r)| r.split_once(',')).map_or("", |(d, _)| d);
    let n: Vec<f64> = d.split(':').filter_map(|x| x.parse().ok()).collect();
    match n[..] {
        [h, m, s] if h * 3600.0 + m * 60.0 + s > 0.0 => Ok(h * 3600.0 + m * 60.0 + s),
        _ => bail!("vídeo ilegível"),
    }
}

pub struct Achado {
    pub t: f64,
    pub tipo: Tipo,
    pub bmp: Vec<u8>,
}

/// Procura kills, mortes e assistências num vídeo pronto. Se ele tem um quadro-chave
/// por segundo, basta ler esses; senão, é preciso decodificar tudo. Diz também em qual das
/// `tela::leituras` o feed estava.
pub fn achar_eventos(v: &Path, saturacao: f64, tela: Option<Tela>) -> Result<(Vec<Achado>, Option<usize>)> {
    let chaves = mp4::chaves(v).filter(|c| c.len() > 1 && c.windows(2).all(|w| w[1] - w[0] < 1.6));
    let filtro = |antes: &str| tela::filtro(antes, tela);
    let mut c = comando("ffmpeg", true);
    c.args(["-v", "error"]);
    if chaves.is_some() {
        c.args(["-threads", "2", "-skip_frame", "nokey"]);
    }
    c.arg("-i").arg(v).args(["-an", "-pix_fmt", "gbrp"]);
    match &chaves {
        Some(_) => c.args(["-vf", &filtro(""), "-fps_mode", "passthrough"]),
        None => c.args(["-vf", &filtro("fps=2:start_time=0:round=down,")]),
    };
    let mut p = c
        .args(["-f", "rawvideo", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("não consegui executar o ffmpeg")?;
    let mut saida = p.stdout.take().unwrap();
    let mut vigia = Vigia::novo(tela);
    let mut quadro = vec![0u8; vigia.bytes()];
    let mut out = Vec::new();
    let mut n = 0;
    while saida.read_exact(&mut quadro).is_ok() {
        let t = chaves.as_ref().map_or(n as f64 / 2.0, |c| c[n.min(c.len() - 1)]);
        out.extend(vigia.quadro(t, &mut quadro, saturacao).into_iter().map(|(tipo, bmp)| Achado { t, tipo, bmp }));
        n += 1;
    }
    if !p.wait()?.success() || n == 0 {
        bail!("não consegui ler o vídeo {}", v.display());
    }
    Ok((out, vigia.certa()))
}

/// Corta sem recodificar: instantâneo e sem perda. Começa no quadro-chave anterior
/// a `ini`; devolve onde o corte começou de verdade.
pub fn cortar(v: &Path, ini: f64, fim: f64, destino: &Path) -> Result<f64> {
    if !(ini >= 0.0 && fim - ini >= 0.5) {
        bail!("trecho inválido");
    }
    let chaves = mp4::chaves(v).unwrap_or_default();
    let antes = chaves.iter().rposition(|c| *c <= ini + 0.005);
    // Pedindo um instante até 0,13 s depois de um quadro-chave, o ffmpeg volta ao anterior.
    let ss = antes.map_or(ini, |i| {
        let folga = chaves.get(i + 1).map_or(0.15, |c| ((c - chaves[i]) / 2.0).min(0.15));
        ini.max(chaves[i] + folga)
    });
    rodar(
        comando("ffmpeg", true)
            .args(["-v", "error", "-y", "-ss", &format!("{ss:.3}"), "-i"])
            .arg(v)
            .args(["-t", &format!("{:.3}", fim - ss), "-map", "0:v:0", "-map", "0:a?"])
            .args(["-c", "copy", "-avoid_negative_ts", "make_zero", "-movflags", "+faststart"])
            .arg(destino),
    )?;
    Ok(antes.map_or(ini, |i| chaves[i]))
}

/// Junta vídeos já gravados num só, também sem recodificar. `enviar`: o índice vai para o
/// começo do arquivo, o que ajuda na internet, mas faz o ffmpeg escrever tudo duas vezes.
pub fn montar(partes: &[PathBuf], destino: &Path, enviar: bool) -> Result<()> {
    // Só dá para emendar vídeos com a mesma configuração.
    let primeiro = mp4::configuracao(&partes[0]);
    if primeiro.is_none() || partes.iter().any(|p| mp4::configuracao(p) != primeiro) {
        bail!("esses vídeos vieram de gravações com configurações diferentes e não podem ser juntados");
    }
    let lista = crate::config::dados().join("montagem.txt");
    let txt: String = partes
        .iter()
        .map(|c| format!("file '{}'\n", c.to_string_lossy().replace('\\', "/").replace('\'', "'\\''")))
        .collect();
    std::fs::write(&lista, txt)?;
    // As faixas separadas só ficam se todos os vídeos as têm.
    let quantos = mp4::sons(&partes[0]);
    let som = if partes.iter().all(|p| mp4::sons(p) == quantos) { "0:a?" } else { "0:a:0?" };
    rodar(
        comando("ffmpeg", true)
            .args(["-v", "error", "-y", "-f", "concat", "-safe", "0", "-i"])
            .arg(&lista)
            .args(["-map", "0:v:0", "-map", som, "-c", "copy"])
            .args(if enviar { &["-movflags", "+faststart"][..] } else { &[] })
            .arg(destino),
    )
}

pub fn miniatura(v: &Path, seg: f64, jpg: &Path) -> Result<()> {
    rodar(
        comando("ffmpeg", true)
            .args(["-v", "error", "-y", "-ss", &format!("{seg:.2}"), "-i"])
            .arg(v)
            // O vídeo é BT.709 e o JPEG é sempre BT.601: sem converter, a cor sai do lugar.
            .args(["-frames:v", "1", "-vf", "scale=640:-2:out_color_matrix=bt601:out_range=pc,format=yuvj420p", "-q:v", "4", "-update", "1"])
            .arg(jpg),
    )
}
