//! Tira o ruído da voz do microfone: ventoinha, chiado, teclado, gente ao fundo.
//!
//! Uma rede neural pequena (DeepFilterNet3) roda no processador, dentro do app. Nada sai do PC.
use anyhow::{ensure, Result};
use df::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::{ArrayView2, ArrayViewMut2};
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};

/// A rede trabalha em blocos de 10 ms, a 48 kHz.
const BLOCO: usize = 480;
/// Quanto a voz limpa sai atrás da que entrou: a rede ouve 30 ms à frente para decidir.
pub const ATRASO: usize = 3 * BLOCO;
/// De quanto em quanto se confere se o PC está dando conta: 5 s de voz.
const CONFERENCIA: u32 = 500;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Nivel {
    /// Baixa o ruído em 30 dB: some atrás do jogo, e a voz fica o mais natural possível.
    Normal,
    /// Tira tudo o que a rede não reconhece como voz.
    Forte,
}

impl Nivel {
    pub fn de(nome: &str) -> Option<Self> {
        match nome {
            "normal" => Some(Self::Normal),
            "forte" => Some(Self::Forte),
            _ => None,
        }
    }
}

pub struct Supressor {
    rede: Box<DfTract>,
    /// O que chegou e ainda não completa um bloco.
    resto: Vec<f32>,
    /// A voz como veio, com o mesmo atraso da limpa: assume se a rede falhar.
    crua: VecDeque<f32>,
    /// O vazio de antes da primeira amostra, que ainda falta jogar fora.
    vazio: usize,
    /// Por que a rede parou, se parou.
    pub parou: Option<String>,
    blocos: u32,
    gasto: Duration,
}

impl Supressor {
    pub fn novo(nivel: Nivel) -> Result<Self> {
        // Sem limites a rede roda inteira em todo bloco. Os padrões pulam etapas, e as que têm
        // memória perdem a sequência e abafam a voz.
        let mut p = RuntimeParams::default_with_ch(1).with_thresholds(f32::NEG_INFINITY, f32::INFINITY, f32::INFINITY);
        p = match nivel {
            Nivel::Normal => p.with_atten_lim(30.0),
            Nivel::Forte => p.with_post_filter(0.02),
        };
        let rede = Box::new(DfTract::new(DfParams::default(), &p)?);
        ensure!(rede.sr == 48_000 && rede.hop_size == BLOCO && rede.fft_size == 2 * BLOCO && rede.lookahead == 2, "o modelo de ruído não é o esperado");
        Ok(Self { rede, resto: Vec::with_capacity(BLOCO), crua: vec![0.0; ATRASO].into(), vazio: ATRASO, parou: None, blocos: 0, gasto: Duration::ZERO })
    }

    /// Quantas amostras já entraram e ainda não saíram.
    pub fn guardadas(&self) -> usize {
        ATRASO + self.resto.len()
    }

    /// Recebe a voz e devolve a parte dela que já está pronta.
    pub fn limpar(&mut self, voz: impl Iterator<Item = f32>) -> Vec<f32> {
        let mut saida = Vec::new();
        for v in voz {
            self.resto.push(v);
            if self.resto.len() == BLOCO {
                let bloco = std::mem::replace(&mut self.resto, Vec::with_capacity(BLOCO));
                saida.extend(self.bloco(&bloco));
            }
        }
        // Se ele fosse junto, a voz começaria 30 ms atrasada.
        let fora = self.vazio.min(saida.len());
        saida.drain(..fora);
        self.vazio -= fora;
        saida
    }

    fn bloco(&mut self, voz: &[f32]) -> Vec<f32> {
        self.crua.extend(voz);
        let crua: Vec<f32> = self.crua.drain(..BLOCO).collect();
        if self.parou.is_some() {
            return crua;
        }
        let antes = Instant::now();
        // Um chiado de -100 dB: num silêncio total e longo, a rede dividiria zero por zero.
        let entrada: Vec<f32> = voz.iter().zip([1e-5, -1e-5].iter().cycle()).map(|(v, chiado)| chiado + if v.is_finite() { *v } else { 0.0 }).collect();
        let mut limpa = vec![0.0; BLOCO];
        let rede = &mut self.rede;
        let feito = catch_unwind(AssertUnwindSafe(|| -> Result<()> {
            rede.process(ArrayView2::from_shape((1, BLOCO), &entrada)?, ArrayViewMut2::from_shape((1, BLOCO), &mut limpa)?)?;
            Ok(())
        }));
        match feito {
            Ok(Ok(())) if limpa.iter().all(|v| v.is_finite()) => {}
            Ok(Ok(())) => self.parou = Some("a conta deu errado".into()),
            Ok(Err(e)) => self.parou = Some(e.to_string()),
            Err(_) => self.parou = Some("erro interno".into()),
        }
        self.contar(antes.elapsed());
        if self.parou.is_some() { crua } else { limpa }
    }

    /// Se limpar demorar quase tanto quanto falar, a voz crua é melhor que uma voz picotada.
    fn contar(&mut self, gasto: Duration) {
        self.blocos += 1;
        self.gasto += gasto;
        if self.blocos == CONFERENCIA {
            if self.gasto > Duration::from_millis(CONFERENCIA as u64 * 10 * 8 / 10) {
                self.parou.get_or_insert(format!("o PC não deu conta ({:.1} ms para cada 10 ms de voz)", self.gasto.as_secs_f64() * 1000.0 / CONFERENCIA as f64));
            }
            (self.blocos, self.gasto) = (0, Duration::ZERO);
        }
    }
}

#[cfg(test)]
pub mod testes {
    use super::*;

    const N: usize = 6 * 48_000;

    fn acaso() -> impl FnMut() -> f32 {
        let mut s = 1u32;
        move || {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            s as f32 / 2f32.powi(31) - 1.0
        }
    }
    /// Algo parecido com voz: vogais com harmônicos e formantes, em sílabas, com pausas.
    pub fn fala() -> Vec<f32> {
        let (mut v, mut fase) = (vec![0.0; N], 0.0f32);
        for (i, x) in v.iter_mut().enumerate() {
            let t = i as f32 / 48_000.0;
            let silaba = (t * 4.0).fract();
            let ligada = t % 3.0 < 2.0 && silaba < 0.8;
            let tom = 120.0 + 25.0 * (t * 5.0).sin();
            fase = (fase + tom / 48_000.0).fract();
            if ligada {
                let (f1, f2) = [(700.0, 1200.0), (300.0, 2300.0), (450.0, 850.0), (550.0, 1900.0)][(t * 4.0) as usize % 4];
                let soma: f32 = (1..30)
                    .map(|h| {
                        let f = tom * h as f32;
                        let peso = |c: f32, l: f32| (-((f - c) / l).powi(2)).exp();
                        (peso(f1, 130.0) + 0.5 * peso(f2, 200.0) + 0.02) * (fase * h as f32 * std::f32::consts::TAU).sin()
                    })
                    .sum();
                *x = 0.12 * soma * (silaba / 0.8 * std::f32::consts::PI).sin();
            }
        }
        v
    }
    fn passar(nivel: Nivel, v: &[f32]) -> Vec<f32> {
        let mut s = Supressor::novo(nivel).unwrap();
        // Em pedaços de tamanhos quebrados, como o Windows às vezes entrega.
        let mut saida = Vec::new();
        for p in v.chunks(441) {
            saida.extend(s.limpar(p.iter().copied()));
            assert!(s.guardadas() < ATRASO + BLOCO);
        }
        assert_eq!(s.parou, None);
        assert_eq!(saida.len() + s.guardadas(), v.len());
        // De volta ao atraso com que saiu, para conferir também a parte adiantada.
        [vec![0.0; ATRASO], saida].concat()
    }
    fn db(v: impl Iterator<Item = f32>) -> f32 {
        let (mut soma, mut n) = (0.0, 0);
        v.for_each(|x| (soma, n) = (soma + x * x, n + 1));
        10.0 * (soma / n as f32 + 1e-12).log10()
    }
    /// Quanto do que saiu é a voz, em dB, sem contar o volume.
    fn pureza(saida: &[f32], voz: &[f32], atraso: usize) -> f32 {
        let pares = || saida[atraso..].iter().zip(voz).skip(48_000);
        let (c, p) = pares().fold((0.0, 0.0), |(c, p), (s, v)| (c + s * v, p + v * v));
        let g = c / p;
        10.0 * (g * g * p / pares().map(|(s, v)| (s - g * v).powi(2)).sum::<f32>()).log10()
    }

    #[test]
    fn o_ruido_sai_e_a_voz_fica_no_lugar() {
        let (voz, mut r) = (fala(), acaso());
        let suja: Vec<f32> = voz.iter().map(|v| v + r() * 0.02).collect();
        for (nivel, queda) in [(Nivel::Normal, 22.0), (Nivel::Forte, 30.0)] {
            let limpa = passar(nivel, &suja);
            // A pausa entre 5,3 e 5,9 s só tem ruído.
            let pausa = |v: &[f32], d: usize| db(v[254_400 + d..283_200 + d].iter().copied());
            let (antes, depois) = (pausa(&suja, 0), pausa(&limpa, ATRASO));
            println!("{nivel:?}: ruído {antes:.0} -> {depois:.0} dB, pureza {:.1} -> {:.1} dB", pureza(&suja, &voz, 0), pureza(&limpa, &voz, ATRASO));
            assert!(antes - depois > queda);
            let melhor = (0..2 * ATRASO).step_by(4).max_by(|a, b| pureza(&limpa, &voz, *a).total_cmp(&pureza(&limpa, &voz, *b))).unwrap();
            assert!(melhor.abs_diff(ATRASO) <= 4, "a voz saiu {melhor} amostras atrás, e não {ATRASO}");
        }
    }

    /// Limpa um arquivo f32 mono de 48 kHz, para ouvir ou medir: `VALRECORD_VOZ=voz.raw cargo test limpa_um_arquivo`.
    #[test]
    fn limpa_um_arquivo() {
        let Ok(nome) = std::env::var("VALRECORD_VOZ") else { return };
        let v: Vec<f32> = std::fs::read(&nome).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
        for (nivel, fim) in [(Nivel::Normal, "normal"), (Nivel::Forte, "forte")] {
            let limpa = &passar(nivel, &v)[ATRASO..];
            std::fs::write(format!("{nome}.{fim}"), limpa.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>()).unwrap();
        }
    }

    #[test]
    fn silencio_total_e_longo_nao_quebra_a_rede() {
        let mut s = Supressor::novo(Nivel::Forte).unwrap();
        for _ in 0..40 {
            assert!(s.limpar(std::iter::repeat_n(0.0, 48_000)).iter().all(|v| v.abs() < 1e-3));
        }
        s.limpar([f32::NAN; 960].into_iter());
        assert_eq!(s.parou, None);
        assert!(db(s.limpar(fala().into_iter()).into_iter()) > -45.0, "a voz não voltou depois do silêncio");
    }

    #[test]
    fn se_a_rede_falhar_a_voz_crua_continua_sem_pular() {
        let voz: Vec<f32> = (0..N).map(|i| (i % 4000) as f32 / 8000.0).collect();
        let mut s = Supressor::novo(Nivel::Normal).unwrap();
        s.limpar(voz[..96_100].iter().copied());
        for _ in 0..2 * CONFERENCIA {
            s.contar(Duration::from_millis(9));
        }
        assert!(s.parou.as_ref().unwrap().contains("não deu conta"));
        let feitas = 96_100 - (s.guardadas() - ATRASO);
        let resto = s.limpar(voz[96_100..].iter().copied());
        assert!(resto.iter().zip(&voz[feitas - ATRASO..]).all(|(a, b)| a == b));
    }
}
