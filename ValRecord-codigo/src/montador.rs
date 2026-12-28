//! Monta o vídeo das kills enquanto a partida acontece.
//!
//! Os últimos segundos ficam na memória. Quando o olho vê uma kill, o trecho dela
//! (de antes até depois) é copiado para o vídeo de destaques. No fim da partida não
//! sobra trabalho nenhum: o arquivo já está pronto.
use crate::mp4::{Cabecalho, Escritor, Fragmento};
use anyhow::Result;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

/// Espaço do índice no começo do arquivo: 1 MB guarda uns 35 minutos.
const INDICE_DESTAQUE: u64 = 1 << 20;
const INDICE_INTEIRA: u64 = 4 << 20;
/// Jogadas mais próximas que isso viram uma só, sem corte no meio.
const EMENDA_S: f64 = 2.0;
/// Memória máxima esperando o olho. Passou disso, e ele está atrasado, ele travou.
const LIMITE: usize = 250 << 20;

pub struct Montador {
    cab: Arc<Cabecalho>,
    antes: f64,
    depois: f64,
    arquivo_destaque: PathBuf,
    arquivo_inteira: PathBuf,
    anel: VecDeque<Fragmento>,
    na_memoria: usize,
    /// Fim do último fragmento recebido.
    pub recebido_ate: f64,
    /// Até onde o olho já procurou.
    pub olhado_ate: f64,
    janela: Option<(f64, f64)>,
    destaque: Option<Escritor>,
    ultimo_escrito: Option<u64>,
    escrito_ate: f64,
    /// (instante na gravação, instante no vídeo) do começo de cada trecho.
    emendas: Vec<(f64, f64)>,
    indexado: bool,
    inteira: Option<Escritor>,
    /// O olho falhou: a partida inteira foi guardada para ser analisada no fim.
    pub cego: bool,
}

/// Arquivos prontos, ainda com o nome provisório.
pub struct Montado {
    pub destaque: Option<Escritor>,
    pub inteira: Option<Escritor>,
}

impl Montador {
    pub fn novo(cab: Arc<Cabecalho>, antes: f64, depois: f64, arquivo_destaque: PathBuf, arquivo_inteira: PathBuf, inteira: bool) -> Result<Self> {
        let mut m = Self {
            cab,
            antes,
            depois,
            arquivo_destaque,
            arquivo_inteira,
            anel: VecDeque::new(),
            na_memoria: 0,
            recebido_ate: 0.0,
            olhado_ate: 0.0,
            janela: None,
            destaque: None,
            ultimo_escrito: None,
            escrito_ate: 0.0,
            emendas: Vec::new(),
            indexado: true,
            inteira: None,
            cego: false,
        };
        if inteira {
            m.guardar_inteira()?;
        }
        Ok(m)
    }

    /// Passa a gravar também a partida toda, a partir do que ainda está na memória.
    fn guardar_inteira(&mut self) -> Result<()> {
        if self.inteira.is_none() {
            let mut e = Escritor::novo(&self.arquivo_inteira, self.cab.clone(), INDICE_INTEIRA)?;
            for f in &self.anel {
                e.por(f, false)?;
            }
            self.inteira = Some(e);
        }
        Ok(())
    }

    pub fn fragmento(&mut self, f: Fragmento) -> Result<()> {
        if let Some(e) = &mut self.inteira {
            e.por(&f, false)?;
            // De meio em meio minuto: se faltar luz, perde no máximo isso.
            if f.n % 30 == 29 {
                e.indexar()?;
            }
        }
        self.recebido_ate = f.fim;
        self.na_memoria += f.bytes();
        self.anel.push_back(f);
        if self.na_memoria > LIMITE && self.recebido_ate - self.olhado_ate > 20.0 {
            self.cegar()?;
        }
        self.avancar()
    }

    /// Sem o olho, a segurança vem primeiro: guarda tudo e analisa depois.
    pub fn cegar(&mut self) -> Result<()> {
        if !self.cego {
            self.cego = true;
            self.guardar_inteira()?;
        }
        Ok(())
    }

    /// O olho terminou de procurar até `t`.
    pub fn olhou(&mut self, t: f64) -> Result<()> {
        self.olhado_ate = self.olhado_ate.max(t);
        self.avancar()
    }

    /// Uma kill (ou um momento marcado) em `t`.
    pub fn jogada(&mut self, t: f64) -> Result<()> {
        let (de, ate) = (t - self.antes, t + self.depois);
        self.janela = match self.janela {
            Some((a, b)) if de <= b + EMENDA_S => Some((a, b.max(ate))),
            _ => Some((de, ate)),
        };
        self.avancar()
    }

    /// Falta gravar o fim de alguma jogada?
    pub fn no_meio_de_jogada(&self) -> bool {
        self.janela.is_some_and(|(_, ate)| self.recebido_ate < ate)
    }

    fn avancar(&mut self) -> Result<()> {
        if let Some((de, ate)) = self.janela {
            for f in &self.anel {
                if self.ultimo_escrito.is_some_and(|u| f.n <= u) || f.fim <= de + 1e-3 || f.t >= ate - 1e-3 {
                    continue;
                }
                let e = match &mut self.destaque {
                    Some(e) => e,
                    None => self.destaque.insert(Escritor::novo(&self.arquivo_destaque, self.cab.clone(), INDICE_DESTAQUE)?),
                };
                let corte = self.ultimo_escrito.is_none_or(|u| u + 1 != f.n);
                if corte {
                    self.emendas.push((f.t, e.duracao()));
                }
                e.por(f, corte)?;
                self.ultimo_escrito = Some(f.n);
                self.escrito_ate = f.fim;
                self.indexado = false;
            }
            // Fim da jogada: o arquivo volta a ser um vídeo completo no disco.
            if !self.indexado && self.recebido_ate >= ate {
                if let Some(e) = &mut self.destaque {
                    e.indexar()?;
                }
                self.indexado = true;
            }
        }
        let pronto = if self.cego { self.recebido_ate } else { self.olhado_ate.min(self.recebido_ate) };
        let limite = pronto - self.antes - EMENDA_S - 1.0;
        while self.anel.front().is_some_and(|f| f.fim < limite) {
            self.na_memoria -= self.anel.pop_front().map_or(0, |f| f.bytes());
        }
        Ok(())
    }

    /// Onde um instante da gravação foi parar no vídeo de destaques.
    pub fn no_destaque(&self, t: f64) -> Option<f64> {
        let i = self.emendas.iter().rposition(|(g, _)| *g <= t + 1e-3)?;
        let (g, v) = self.emendas[i];
        let x = v + t - g;
        let fim = match self.emendas.get(i + 1) {
            Some((_, v)) => *v,
            None => v + self.escrito_ate - g,
        };
        (x < fim).then_some(x)
    }
    /// Começo e fim de cada jogada dentro do vídeo de destaques.
    pub fn jogadas(&self) -> Vec<(f64, f64)> {
        let fim = self.destaque.as_ref().map_or(0.0, |e| e.duracao());
        let v: Vec<f64> = self.emendas.iter().map(|e| e.1).chain([fim]).collect();
        v.windows(2).map(|w| (w[0], w[1])).collect()
    }

    pub fn fim(self) -> Result<Montado> {
        // Parou antes de completar o primeiro segundo: não há vídeo nenhum.
        let com_video = |e: Option<Escritor>| match e {
            Some(e) if e.duracao() == 0.0 => {
                e.descartar();
                None
            }
            e => e,
        };
        let mut m = Montado { destaque: com_video(self.destaque), inteira: com_video(self.inteira) };
        for e in [&mut m.destaque, &mut m.inteira].into_iter().flatten() {
            e.indexar()?;
        }
        Ok(m)
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::mp4::testes::{fluxo, tudo};

    fn montador(nome: &str, cab: &Arc<Cabecalho>, inteira: bool) -> Montador {
        let p = |s: &str| std::env::temp_dir().join(format!("valrecord-{nome}-{s}.tmp.mp4"));
        Montador::novo(cab.clone(), 8.0, 4.0, p("d"), p("i"), inteira).unwrap()
    }

    #[test]
    fn junta_as_jogadas_e_solta_a_memoria() {
        let (cab, v) = tudo(&fluxo(60));
        let mut m = montador("junta", &cab, true);
        let mut maximo = 0;
        // Kills em 12, 14 (mesma jogada), 40 e 59 (nos instantes finais). O olho leva 2 s.
        for f in v {
            let t = f.t.round();
            m.fragmento(f).unwrap();
            for k in [12.0, 14.0, 40.0, 57.0] {
                if t == k + 2.0 {
                    m.jogada(k).unwrap();
                }
            }
            m.olhou(t - 2.0).unwrap();
            maximo = maximo.max(m.anel.len());
        }
        assert!(maximo <= 16, "{maximo} segundos na memória");
        // [4,18) + [32,44) + [49,60)
        assert_eq!(m.jogadas().iter().map(|(a, b)| (b - a).round() as i32).collect::<Vec<_>>(), [14, 12, 11]);
        let perto = |t, v: f64| assert!((m.no_destaque(t).unwrap() - v).abs() < 0.05, "{t}: {:?}", m.no_destaque(t));
        perto(12.0, 8.0);
        perto(40.0, 14.0 + 8.0);
        perto(57.0, 14.0 + 12.0 + 8.0);
        assert_eq!(m.no_destaque(25.0), None);
        assert_eq!(m.no_destaque(2.0), None);
        assert!(!m.cego);
        let r = m.fim().unwrap();
        let (d, i) = (r.destaque.unwrap(), r.inteira.unwrap());
        assert!((d.duracao() - 37.0).abs() < 0.05 && (i.duracao() - 60.0).abs() < 0.05);
        d.descartar();
        i.descartar();
    }

    #[test]
    fn jogadas_quase_coladas_nao_tem_corte() {
        let (cab, v) = tudo(&fluxo(40));
        let mut m = montador("coladas", &cab, false);
        for f in v {
            let t = f.t.round();
            m.fragmento(f).unwrap();
            // Janelas [2,14) e [15,27): 1 segundo de intervalo.
            for k in [10.0, 23.0] {
                if t == k + 1.0 {
                    m.jogada(k).unwrap();
                }
            }
            m.olhou(t - 1.0).unwrap();
        }
        assert_eq!(m.jogadas().len(), 1);
        let r = m.fim().unwrap();
        assert!(r.inteira.is_none());
        let d = r.destaque.unwrap();
        assert!((d.duracao() - 25.0).abs() < 0.05, "{}", d.duracao());
        d.descartar();
    }

    #[test]
    fn sem_o_olho_guarda_tudo() {
        let (cab, v) = tudo(&fluxo(30));
        let mut m = montador("cego", &cab, false);
        for f in v {
            if f.n == 10 {
                m.cegar().unwrap();
            }
            m.fragmento(f).unwrap();
        }
        assert!(m.cego && m.anel.len() <= 13, "{}", m.anel.len());
        let i = m.fim().unwrap().inteira.unwrap();
        assert!((i.duracao() - 30.0).abs() < 0.05, "{}", i.duracao());
        i.descartar();
    }
}
