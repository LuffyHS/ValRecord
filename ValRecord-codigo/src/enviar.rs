//! Faz uma cópia menor de um vídeo, que cabe no Discord ou no WhatsApp.
//! Recodifica, e por isso nunca roda durante uma gravação.
use crate::ff;
use crate::gravador::Encoder;
use crate::vertical::converter;
use anyhow::{bail, Result};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Lugar {
    Discord,
    Whatsapp,
}

impl Lugar {
    pub fn ler(s: &str) -> Option<Self> {
        match s {
            "discord" => Some(Self::Discord),
            "whatsapp" => Some(Self::Whatsapp),
            _ => None,
        }
    }
    pub fn nome(self) -> &'static str {
        match self {
            Self::Discord => "Discord",
            Self::Whatsapp => "WhatsApp",
        }
    }
    /// O maior arquivo aceito, em bytes: no Discord, sem assinatura; no WhatsApp, em qualquer aparelho.
    pub fn limite(self) -> u64 {
        match self {
            Self::Discord => 20_000_000,
            Self::Whatsapp => 64_000_000,
        }
    }
    /// O WhatsApp reduz para 720p de qualquer jeito.
    fn maior(self) -> Receita {
        match self {
            Self::Discord => Receita { linhas: 1080, fps: 60, bits: 12_000_000 },
            Self::Whatsapp => Receita { linhas: 720, fps: 60, bits: 8_000_000 },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Receita {
    /// O lado menor da imagem: serve para vídeos deitados e em pé.
    linhas: u32,
    fps: u32,
    bits: u64,
}

const SOM: u64 = 128_000;
/// Abaixo disto o jogo vira um borrão.
const MINIMO: u64 = 600_000;
/// A sobra é do índice do arquivo e do encoder: o da AMD passa uns 7% do pedido.
const FOLGA: f64 = 0.92;

fn bits(limite: u64, dur: f64) -> u64 {
    ((limite as f64 * FOLGA * 8.0 / dur.max(0.1)) as u64).saturating_sub(SOM)
}

/// Com poucos bits, uma imagem menor fica melhor que uma grande cheia de quadradinhos.
fn receita(bits: u64, maior: Receita) -> Option<Receita> {
    let bits = bits.min(maior.bits);
    let (linhas, fps) = match bits {
        9_000_000.. => (1080, 60),
        2_500_000.. => (720, 60),
        1_300_000.. => (720, 30),
        MINIMO.. => (480, 30),
        _ => return None,
    };
    Some(Receita { linhas: linhas.min(maior.linhas), fps, bits })
}

fn relogio(s: f64) -> String {
    format!("{}:{:02}", s as u64 / 60, s as u64 % 60)
}

/// Cria a cópia em `destino`. Falso se `pode` disse que não é mais hora disso.
pub fn criar(video: &Path, lugar: Lugar, enc: Option<Encoder>, destino: &Path, pode: &dyn Fn() -> bool) -> Result<bool> {
    caber(video, lugar, lugar.limite(), enc, destino, pode)
}

fn caber(video: &Path, lugar: Lugar, limite: u64, enc: Option<Encoder>, destino: &Path, pode: &dyn Fn() -> bool) -> Result<bool> {
    let dur = ff::duracao(video)?;
    let mut b = bits(limite, dur);
    if b < MINIMO {
        let max = limite as f64 * FOLGA * 8.0 / (MINIMO + SOM) as f64;
        bail!("Este vídeo tem {}, e no {} cabem no máximo {}. Use \"Adicionar clipe\" para separar um pedaço.", relogio(dur), lugar.nome(), relogio(max));
    }
    // O encoder às vezes passa do pedido: aí repete, descontando o que passou.
    for _ in 0..3 {
        let Some(r) = receita(b, lugar.maior()) else { break };
        let l = r.linhas;
        let grafo = format!(
            "[0:v]scale=w='if(gt(iw,ih),-2,trunc(min(iw,{l})/2)*2)':h='if(gt(iw,ih),trunc(min(ih,{l})/2)*2,-2)':flags=bicubic:\
             out_color_matrix=bt709:out_range=tv:reset_sar=1,fps={},\
             setparams=range=tv:colorspace=bt709:color_primaries=bt709:color_trc=bt709,format=yuv420p[v]",
            r.fps
        );
        let taxa = [r.bits, r.bits * 5 / 4, r.bits * 3 / 2].map(|x| x.to_string());
        if !converter("cópia para enviar", video, &grafo, [&taxa[0], &taxa[1], &taxa[2]], &SOM.to_string(), enc, destino, pode)? {
            return Ok(false);
        }
        let deu = std::fs::metadata(destino)?.len();
        crate::registro::anotar(&format!("{}: {}p{}, {} kb/s, {deu} bytes", lugar.nome(), r.linhas, r.fps, r.bits / 1000));
        if deu <= limite {
            return Ok(true);
        }
        b = (r.bits as f64 * limite as f64 / deu as f64 * 0.93) as u64;
    }
    let _ = std::fs::remove_file(destino);
    bail!("não consegui deixar este vídeo pequeno o bastante para o {}. Tente um pedaço menor.", lugar.nome())
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn a_imagem_diminui_com_a_duracao() {
        let r = |l: Lugar, s: f64| receita(bits(l.limite(), s), l.maior()).map(|r| (r.linhas, r.fps));
        assert_eq!(r(Lugar::Discord, 12.0), Some((1080, 60)));
        assert_eq!(r(Lugar::Discord, 32.0), Some((720, 60)));
        assert_eq!(r(Lugar::Discord, 90.0), Some((720, 30)));
        assert_eq!(r(Lugar::Discord, 180.0), Some((480, 30)));
        assert_eq!(r(Lugar::Discord, 240.0), None);
        assert_eq!(r(Lugar::Whatsapp, 12.0), Some((720, 60)));
        assert_eq!(r(Lugar::Whatsapp, 600.0), Some((480, 30)));
        assert_eq!(r(Lugar::Whatsapp, 1700.0), None);
    }

    #[test]
    fn cabe_no_limite_com_som_deitado_e_em_pe() {
        let d = std::env::temp_dir().join(format!("valrecord-enviar-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (de, para) = (d.join("de.mp4"), d.join("para.mp4"));
        for (tam, sai) in [("1920x1080", "1280x720"), ("1080x1920", "720x1280")] {
            let fonte = format!("testsrc2=s={tam}:r=60:d=3");
            let feito = ff::comando("ffmpeg", true)
                .args(["-v", "error", "-y", "-f", "lavfi", "-i", &fonte, "-f", "lavfi", "-i", "sine=d=3"])
                .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac"])
                .arg(&de)
                .status()
                .unwrap();
            assert!(feito.success());
            assert!(caber(&de, Lugar::Discord, 1_200_000, None, &para, &|| true).unwrap());
            assert!(std::fs::metadata(&para).unwrap().len() <= 1_200_000);
            let s = ff::comando("ffmpeg", true).arg("-i").arg(&para).output().unwrap();
            let s = String::from_utf8_lossy(&s.stderr);
            assert!(s.contains(&format!("{sai} [SAR 1:1")) && s.contains("60 fps") && s.contains("Audio: aac"), "{s}");
            assert!((ff::duracao(&para).unwrap() - 3.0).abs() < 0.1);
            std::fs::remove_file(&para).unwrap();
        }
        // Uma partida começou, ou o vídeo é comprido demais: não sobra arquivo.
        assert!(!caber(&de, Lugar::Discord, 1_200_000, None, &para, &|| false).unwrap() && !para.exists());
        assert!(caber(&de, Lugar::Discord, 100_000, None, &para, &|| true).unwrap_err().to_string().contains("no máximo 0:01") && !para.exists());
        assert!(Lugar::ler("outro").is_none());
        let _ = std::fs::remove_dir_all(d);
    }
}
