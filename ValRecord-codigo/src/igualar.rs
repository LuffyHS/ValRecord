//! Deixa vídeos de versões, placas ou gravadores diferentes com a mesma configuração, para
//! poderem ser emendados. É o único lugar que recodifica, e nunca durante uma gravação.
use crate::config::dados;
use crate::gravador::Encoder;
use crate::{ff, mp4};
use anyhow::{bail, Result};
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// Começa convertendo só os vídeos diferentes do `modelo`; se não bastar, converte todos.
/// Os originais não são tocados. `None` se `pode` disse que não é mais hora disso.
pub fn igualar(videos: Vec<PathBuf>, modelo: usize, enc: Option<Encoder>, mbps: u32, pode: &dyn Fn() -> bool) -> Result<Option<Vec<PathBuf>>> {
    let alvo = mp4::configuracao(&videos[modelo]);
    let mut prontos = videos.clone();
    let tmp = dados().join("tmp").join("iguais");
    let _ = std::fs::remove_dir_all(&tmp);
    let igual = |p: &PathBuf| alvo.is_some() && mp4::configuracao(p) == alvo;
    for so_os_diferentes in [true, false] {
        for (i, v) in videos.iter().enumerate() {
            if prontos[i] != *v || (so_os_diferentes && igual(v)) {
                continue;
            }
            if !pode() {
                return Ok(None);
            }
            std::fs::create_dir_all(&tmp)?;
            prontos[i] = tmp.join(format!("{i:03}.mp4"));
            como_a_gravacao(v, enc, mbps, &prontos[i])?;
        }
        if prontos.iter().all(igual) {
            break;
        }
    }
    Ok(Some(prontos))
}

/// Refaz o vídeo com a mesma configuração que a gravação usa. Tenta o encoder da placa e, se
/// ele recusar, o processador: aqui não há jogo para atrapalhar.
fn como_a_gravacao(video: &Path, enc: Option<Encoder>, mbps: u32, destino: &Path) -> Result<()> {
    // Um vídeo de outro gravador pode ter outro formato de tela: sobra preto em volta. A cor
    // sai no padrão de vídeo (BT.709), como na gravação.
    let grafo = "[0:v]scale=1920:1080:force_original_aspect_ratio=decrease:force_divisible_by=2:flags=bicubic:out_color_matrix=bt709:out_range=tv,\
                 pad=1920:1080:-1:-1,setparams=range=tv:colorspace=bt709:color_primaries=bt709:color_trc=bt709,fps=60,format=yuv420p[v]";
    // Um vídeo mudo ganha uma faixa de silêncio: todos saem com som, e assim se emendam.
    let mudo = mp4::duracao(video).is_some() && !mp4::tem_som(video);
    let durou = ff::duracao(video)?;
    let mut erro = String::new();
    for args in enc.map(Encoder::args).into_iter().chain([Encoder::NO_PROCESSADOR]) {
        let mut c = ff::comando("ffmpeg", true);
        c.args(["-v", "error", "-y", "-i"]).arg(video);
        if mudo {
            c.args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"]);
        }
        c.args(["-filter_complex", grafo, "-map", "[v]", "-map", if mudo { "1:a:0" } else { "0:a:0?" }, "-t", &format!("{durou:.3}")]).args(args);
        c.args(["-b:v", &format!("{mbps}M"), "-maxrate", &format!("{}M", mbps * 3 / 2), "-bufsize", &format!("{}M", mbps * 2), "-g", "60"]);
        c.args(["-c:a", "aac", "-ar", "48000", "-ac", "2", "-b:a", "160k", "-movflags", "+faststart"]).arg(destino);
        let s = c.stdin(Stdio::null()).output()?;
        if s.status.success() {
            return Ok(());
        }
        erro = String::from_utf8_lossy(&s.stderr).lines().last().unwrap_or("o ffmpeg parou").to_string();
        crate::registro::anotar(&format!("converter com {}: {erro}", args[1]));
    }
    let _ = std::fs::remove_file(destino);
    bail!("não consegui converter um dos vídeos: {erro}")
}
