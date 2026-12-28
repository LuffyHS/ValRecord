//! Procura as suas kills enquanto você joga.
//!
//! De cada segundo gravado, só um quadro é decodificado, por um ffmpeg que fica
//! esperando com prioridade baixa. São uns 10 ms de CPU por segundo, sem tocar na GPU.
use crate::cor;
use crate::detector::Tipo;
use crate::ff;
use crate::registro;
use crate::tela::{self, Tela, Vigia};
use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

pub struct Olho {
    fila: Sender<Vec<u8>>,
    /// Só vale terminar depois que alguém mandou fechar.
    fechando: Arc<AtomicBool>,
    tempos: Arc<Mutex<VecDeque<f64>>>,
    linhas: [JoinHandle<()>; 2],
}

/// O que o olho conta: até onde viu, e as linhas novas do kill feed (com a imagem).
pub enum Visto {
    Ate(f64, Vec<(Tipo, Vec<u8>)>),
    /// O decodificador parou antes da hora.
    Parou,
}

impl Olho {
    pub fn abrir(cor: cor::Linha, tela: Option<Tela>, contar: impl Fn(Visto) + Send + 'static) -> Result<Self> {
        // O `scale` só trabalha se a gravação não for 1080p.
        let corte = tela::filtro("", tela);
        // Uma thread só na entrada e na saída: com várias, o ffmpeg segura um quadro
        // por núcleo antes de entregar, e a resposta chegaria muitos segundos depois.
        let mut p = ff::comando("ffmpeg", true)
            .args(["-v", "error", "-threads", "1", "-flags", "low_delay", "-probesize", "32", "-analyzeduration", "0"])
            .args(["-f", "h264", "-i", "pipe:0", "-an", "-vf", &corte, "-fps_mode", "passthrough", "-pix_fmt", "gbrp"])
            .args(["-threads", "1", "-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("ffmpeg.exe não encontrado ao lado do ValRecord")?;
        let (mut entrada, mut saida) = (p.stdin.take().unwrap(), p.stdout.take().unwrap());
        let (fila, pedidos) = channel::<Vec<u8>>();
        let tempos = Arc::new(Mutex::new(VecDeque::new()));

        let escrever = std::thread::spawn(move || {
            while let Ok(q) = pedidos.recv() {
                if entrada.write_all(&q).is_err() {
                    break;
                }
            }
        });
        let t = tempos.clone();
        let fechando = Arc::new(AtomicBool::new(false));
        let fim = fechando.clone();
        let ler = std::thread::spawn(move || {
            let mut vigia = Vigia::novo(tela);
            let mut quadro = vec![0u8; vigia.bytes()];
            while saida.read_exact(&mut quadro).is_ok() {
                let Some(t) = t.lock().unwrap().pop_front() else { break };
                contar(Visto::Ate(t, vigia.quadro(t, &mut quadro, cor.em(t))));
            }
            if tela.is_some() {
                registro::anotar(&format!("tela fora do 16:9: kill feed na leitura {:?}", vigia.certa()));
            }
            let _ = p.wait();
            if !fim.load(SeqCst) || !t.lock().unwrap().is_empty() {
                contar(Visto::Parou);
            }
        });
        Ok(Self { fila, fechando, tempos, linhas: [escrever, ler] })
    }

    /// Manda olhar o quadro-chave gravado no instante `t`.
    pub fn olhar(&self, t: f64, quadro: Vec<u8>) {
        self.tempos.lock().unwrap().push_back(t);
        let _ = self.fila.send(quadro);
    }

    /// Termina de olhar o que falta e fecha.
    pub fn fechar(self) {
        self.fechando.store(true, SeqCst);
        drop(self.fila);
        for l in self.linhas {
            let _ = l.join();
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    /// Durante a partida, com a tela em 4:3: cada quadro é respondido antes de o próximo chegar,
    /// e as kills são as mesmas. `VALRECORD_CLIPE=... cargo test ao_vivo_em_4_3`.
    #[test]
    fn ao_vivo_em_4_3() {
        let Some(clipe) = std::env::var_os("VALRECORD_CLIPE").map(std::path::PathBuf::from) else { return };
        let saturacao = std::env::var("VALRECORD_CLIPE_COR").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0);
        let certo: Vec<_> = ff::achar_eventos(&clipe, saturacao, None).unwrap().0.iter().map(|a| a.tipo).collect();
        let o = ff::comando("ffmpeg", true)
            .args(["-v", "error", "-i"])
            .arg(&clipe)
            .args(["-vf", "crop=1440:1080:480:0,pad=1920:1080:240:0", "-c:v", "libx264", "-preset", "ultrafast", "-crf", "16", "-g", "60", "-sc_threshold", "0", "-bf", "0"])
            .args(["-c:a", "aac", "-f", "mp4", "-movflags", "+empty_moov+default_base_moof+frag_keyframe+skip_trailer", "-"])
            .output()
            .unwrap();
        assert!(o.status.success());
        let (cab, frags) = crate::mp4::testes::tudo(&o.stdout);
        let (tx, rx) = channel();
        let tela = Tela { area: [0.125, 0.0, 0.75, 1.0], aspecto: 4.0 / 3.0 };
        let olho = Olho::abrir(cor::Linha::nova(saturacao), Some(tela), move |v| drop(tx.send(v))).unwrap();
        let (mut achou, mut pior) = (Vec::new(), 0.0f64);
        for f in &frags {
            let antes = std::time::Instant::now();
            olho.olhar(f.t, f.quadro_chave(&cab).unwrap());
            match rx.recv_timeout(std::time::Duration::from_secs(3)) {
                Ok(Visto::Ate(t, novas)) => {
                    assert_eq!(t, f.t);
                    achou.extend(novas.into_iter().map(|n| n.0));
                }
                _ => panic!("sem resposta em {}", f.t),
            }
            // O primeiro ainda espera o ffmpeg abrir.
            if f.n > 0 {
                pior = pior.max(antes.elapsed().as_secs_f64());
            }
        }
        olho.fechar();
        println!("{} quadros, o mais lento em {:.0} ms: {achou:?}", frags.len(), pior * 1000.0);
        assert_eq!(achou, certo);
    }
}
