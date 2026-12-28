//! Refaz um clipe em pé (1080x1920), pronto para TikTok, YouTube Shorts e Instagram Reels.
//! Recodifica, e por isso nunca roda durante uma gravação.
use crate::detector::{X, Y};
use crate::ff;
use crate::gravador::Encoder;
use crate::tela::Leitura;
use anyhow::{bail, Result};
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Formato {
    /// O meio da tela bem grande, com o quadro de kills em cima.
    Jogada,
    /// A tela inteira, menor, no meio.
    Inteira,
}

impl Formato {
    pub fn ler(s: &str) -> Option<Self> {
        match s {
            "jogada" => Some(Self::Jogada),
            "inteira" => Some(Self::Inteira),
            _ => None,
        }
    }

    /// Em cima e embaixo os aplicativos põem os botões deles: ali fica só o fundo, que é o
    /// próprio vídeo, escuro e desfocado (reduzir a um punhado de pontos e ampliar desfoca).
    /// `feed`: onde estão as kills, se a tela não é 16:9.
    fn grafo(self, feed: Option<Leitura>) -> String {
        let entrada = "[0:v]scale=1920:1080:force_original_aspect_ratio=decrease:force_divisible_by=2:flags=bicubic:out_color_matrix=bt709:out_range=tv,\
                       pad=1920:1080:-1:-1,setparams=range=tv:colorspace=bt709:color_primaries=bt709:color_trc=bt709,fps=60,format=yuv420p";
        let fundo = "crop=608:1080,scale=36:64:flags=area,colorchannelmixer=rr=.45:gg=.45:bb=.45,\
                     scale=1080:1920:flags=bicubic:out_color_matrix=bt709:out_range=tv:reset_sar=1,format=yuv420p";
        let saida = "setparams=range=tv:colorspace=bt709:color_primaries=bt709:color_trc=bt709,format=yuv420p[v]";
        match self {
            Self::Jogada if feed.is_some() => format!(
                "[0:v]split[o][z];{},split[a][b];[a]{fundo}[f];[b]crop=972:1080,scale=1080:1200:flags=bicubic[j];\
                 [z]{},scale=1080:312:flags=bicubic:out_color_matrix=bt709:out_range=tv,setparams=range=tv:colorspace=bt709:color_primaries=bt709:color_trc=bt709,\
                 fps=60,format=yuv420p[k];[f][j]overlay=0:442[x];[x][k]overlay=0:130,{saida}",
                entrada.replacen("[0:v]", "[o]", 1),
                feed.unwrap().feed(174)
            ),
            // No meio cabem a mira, o placar, a vida, as habilidades e a munição. As kills
            // ficam no canto da tela, fora dele: vão para cima, em tamanho maior.
            Self::Jogada => format!(
                "{entrada},split=3[a][b][c];[a]{fundo}[f];[b]crop=972:1080,scale=1080:1200:flags=bicubic[j];\
                 [c]crop=604:174:{X}:{Y},scale=1080:312:flags=bicubic[k];[f][j]overlay=0:442[x];[x][k]overlay=0:130,{saida}"
            ),
            Self::Inteira => format!("{entrada},split[a][b];[a]{fundo}[f];[b]scale=1080:608:flags=bicubic[j];[f][j]overlay=0:656,{saida}"),
        }
    }
}

/// Cria o vídeo em `destino`. Falso se `pode` disse que não é mais hora disso.
pub fn criar(video: &Path, formato: Formato, feed: Option<Leitura>, enc: Option<Encoder>, destino: &Path, pode: &dyn Fn() -> bool) -> Result<bool> {
    converter("vídeo vertical", video, &formato.grafo(feed), ["16M", "24M", "32M"], "192k", enc, destino, pode)
}

/// Refaz um vídeo com o filtro `grafo`, que termina em `[v]`, e as taxas média, máxima e do
/// reservatório. Tenta o encoder da placa e, se ele recusar, o processador.
/// Falso se `pode` disse que não é mais hora disso; aí não sobra arquivo nenhum.
#[allow(clippy::too_many_arguments)]
pub fn converter(
    nome: &str,
    video: &Path,
    grafo: &str,
    taxas: [&str; 3],
    som: &str,
    enc: Option<Encoder>,
    destino: &Path,
    pode: &dyn Fn() -> bool,
) -> Result<bool> {
    let mut erro = String::new();
    for args in enc.map(Encoder::args).into_iter().chain([Encoder::NO_PROCESSADOR]) {
        let mut c = ff::comando("ffmpeg", true);
        c.args(["-v", "error", "-y", "-i"]).arg(video);
        c.args(["-filter_complex", grafo, "-map", "[v]", "-map", "0:a:0?"]).args(args);
        c.args(["-b:v", taxas[0], "-maxrate", taxas[1], "-bufsize", taxas[2], "-g", "60"]);
        c.args(["-c:a", "aac", "-ar", "48000", "-ac", "2", "-b:a", som, "-movflags", "+faststart"]).arg(destino);
        let mut p = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
        let mut fala = p.stderr.take().unwrap();
        let fala = std::thread::spawn(move || {
            let mut t = Vec::new();
            let _ = fala.read_to_end(&mut t);
            String::from_utf8_lossy(&t).lines().last().unwrap_or("o ffmpeg parou").to_string()
        });
        let como = loop {
            if let Some(s) = p.try_wait()? {
                break s;
            }
            if !pode() {
                let _ = p.kill();
                let _ = p.wait();
                let _ = std::fs::remove_file(destino);
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        if como.success() {
            return Ok(true);
        }
        erro = fala.join().unwrap_or_default();
        crate::registro::anotar(&format!("{nome} com {}: {erro}", args[1]));
    }
    let _ = std::fs::remove_file(destino);
    bail!("não consegui criar o arquivo ({nome}): {erro}")
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn sai_em_pe_com_som_e_para_quando_uma_partida_comeca() {
        let d = std::env::temp_dir().join(format!("valrecord-vertical-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (de, para) = (d.join("de.mp4"), d.join("para.mp4"));
        let feito = ff::comando("ffmpeg", true)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=1280x720:r=30:d=2", "-f", "lavfi", "-i", "sine=d=2"])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac"])
            .arg(&de)
            .status()
            .unwrap();
        assert!(feito.success());
        let de_4_3 = crate::tela::leituras(Some(crate::tela::Tela { area: [0.125, 0.0, 0.75, 1.0], aspecto: 4.0 / 3.0 }));
        for (f, feed) in [("jogada", None), ("inteira", None), ("jogada", Some(de_4_3[0])), ("jogada", Some(de_4_3[1]))] {
            assert!(criar(&de, Formato::ler(f).unwrap(), feed, None, &para, &|| true).unwrap());
            let s = ff::comando("ffmpeg", true).arg("-i").arg(&para).output().unwrap();
            let s = String::from_utf8_lossy(&s.stderr);
            assert!(s.contains("1080x1920 [SAR 1:1 DAR 9:16]") && s.contains("60 fps") && s.contains("Audio: aac"), "{s}");
            assert!((ff::duracao(&para).unwrap() - 2.0).abs() < 0.1);
            std::fs::remove_file(&para).unwrap();
        }
        assert!(!criar(&de, Formato::Jogada, None, None, &para, &|| false).unwrap() && !para.exists());
        assert!(Formato::ler("outro").is_none());
        let _ = std::fs::remove_dir_all(d);
    }
}
