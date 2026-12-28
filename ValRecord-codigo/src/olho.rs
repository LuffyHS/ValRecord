//! Procura as suas kills enquanto você joga.
//!
//! De cada segundo gravado, só um quadro é decodificado, por um ffmpeg que fica
//! esperando com prioridade baixa. São uns 10 ms de CPU por segundo, sem tocar na GPU.
use crate::cor;
use crate::detector::{self, Contador, Quadro, Tipo, BYTES, H, W, X, Y};
use crate::ff;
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
    pub fn abrir(cor: cor::Linha, contar: impl Fn(Visto) + Send + 'static) -> Result<Self> {
        // O `scale` só trabalha se a gravação não for 1080p.
        let corte = format!("scale=1920:1080,crop={W}:{H}:{X}:{Y}");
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
            let mut quadro = vec![0u8; BYTES];
            let mut contador = Contador::default();
            while saida.read_exact(&mut quadro).is_ok() {
                let Some(t) = t.lock().unwrap().pop_front() else { break };
                detector::dessaturar(&mut quadro, cor.em(t));
                let q = Quadro::novo(&quadro);
                let novas = contador.quadro(t, &detector::linhas(q));
                contar(Visto::Ate(t, novas.iter().map(|l| (l.tipo, detector::recorte(q, l))).collect()));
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
