//! MP4 feito em casa, para não depender de nenhuma etapa no fim da partida.
//!
//! O ffmpeg entrega a gravação por um cano, em fragmentos de 1 segundo que começam
//! num quadro-chave. O `Leitor` separa os fragmentos; o `Escritor` copia os que
//! interessam para um MP4 comum, com o índice no começo do arquivo e reescrito a
//! cada jogada. O arquivo está sempre pronto para tocar, até se o PC desligar.
use anyhow::{bail, Context, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Faixa {
    id: u32,
    escala: u32,
    /// Descrição do codec, copiada como veio.
    stsd: Vec<u8>,
    tamanho: (u32, u32),
    dur_padrao: u32,
    tam_padrao: u32,
    flags_padrao: u32,
}

#[derive(Clone, Debug)]
pub struct Cabecalho {
    video: Faixa,
    /// A primeira toca em qualquer lugar. As outras, se houver, são para editores.
    audios: Vec<Faixa>,
    /// SPS e PPS prontos para um decodificador (Annex B).
    parametros: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
struct Amostra {
    tam: u32,
    dur: u32,
    chave: bool,
}

/// Amostras seguidas de uma faixa, dentro dos dados do fragmento.
#[derive(Clone, Debug, Default)]
struct Pedaco {
    inicio: u64,
    pos: usize,
    amostras: Vec<Amostra>,
}

pub struct Fragmento {
    dados: Vec<u8>,
    video: Pedaco,
    audios: Vec<Pedaco>,
    /// Instante do primeiro quadro e do fim, em segundos.
    pub t: f64,
    pub fim: f64,
    /// Ordem na gravação: números seguidos se emendam sem corte.
    pub n: u64,
}

// ---------- leitura ----------

fn u32be(b: &[u8], i: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(b.get(i..i + 4).context("MP4 truncado")?.try_into()?))
}
fn u64be(b: &[u8], i: usize) -> Result<u64> {
    Ok(u64::from_be_bytes(b.get(i..i + 8).context("MP4 truncado")?.try_into()?))
}

/// Percorre as caixas dentro de `b`.
fn caixas(b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut i = 0;
    std::iter::from_fn(move || {
        let tam = u32be(b, i).ok()? as usize;
        let tipo = b.get(i + 4..i + 8)?;
        let (cab, tam) = match tam {
            0 => (8, b.len() - i),
            1 => (16, u64be(b, i + 8).ok()? as usize),
            n => (8, n),
        };
        let corpo = b.get(i + cab..i.checked_add(tam)?)?;
        i += tam;
        Some((tipo, corpo))
    })
}
fn caixa<'a>(b: &'a [u8], caminho: &[&[u8; 4]]) -> Option<&'a [u8]> {
    caminho.iter().try_fold(b, |b, nome| caixas(b).find(|(t, _)| t == nome).map(|(_, c)| c))
}

pub struct Leitor<R> {
    r: R,
    /// O AAC atrasa a gravação em 21 ms; aqui isso é descontado.
    zero: Option<f64>,
    n: u64,
}

impl<R: Read> Leitor<R> {
    pub fn novo(r: R) -> Self {
        Self { r, zero: None, n: 0 }
    }

    /// Próxima caixa inteira: (tipo, corpo, tamanho do cabeçalho). `None` no fim.
    fn caixa(&mut self) -> Result<Option<([u8; 4], Vec<u8>, usize)>> {
        let mut c = [0u8; 8];
        let mut n = 0;
        while n < 8 {
            match self.r.read(&mut c[n..])? {
                0 if n == 0 => return Ok(None),
                0 => bail!("gravação interrompida"),
                k => n += k,
            }
        }
        let mut cab = 8;
        let mut tam = u32be(&c, 0)? as u64;
        if tam == 1 {
            let mut g = [0u8; 8];
            self.r.read_exact(&mut g)?;
            tam = u64::from_be_bytes(g);
            cab = 16;
        }
        if tam < cab as u64 || tam > 512 << 20 {
            bail!("fluxo de vídeo inválido");
        }
        let mut corpo = vec![0u8; tam as usize - cab];
        self.r.read_exact(&mut corpo)?;
        Ok(Some((c[4..8].try_into()?, corpo, cab)))
    }

    pub fn cabecalho(&mut self) -> Result<Cabecalho> {
        while let Some((tipo, corpo, _)) = self.caixa()? {
            if &tipo == b"moov" {
                return ler_moov(&corpo);
            }
        }
        bail!("a captura terminou antes de começar")
    }

    pub fn proximo(&mut self, cab: &Cabecalho) -> Result<Option<Fragmento>> {
        let mut moof: Option<Vec<u8>> = None;
        while let Some((tipo, corpo, tam_cab)) = self.caixa()? {
            match &tipo {
                b"moof" => moof = Some(corpo),
                b"mdat" => {
                    let Some(m) = moof.take() else { continue };
                    if let Some(mut f) = ler_fragmento(cab, &m, corpo, tam_cab)? {
                        // O atraso aparece como um primeiro quadro mais longo que os outros.
                        let zero = *self.zero.get_or_insert_with(|| {
                            let d = |i: usize| f.video.amostras.get(i).map_or(0, |a| a.dur);
                            f.t + d(0).saturating_sub(d(1)) as f64 / cab.video.escala as f64
                        });
                        f.t = (f.t - zero).max(0.0);
                        f.fim -= zero;
                        f.n = self.n;
                        self.n += 1;
                        return Ok(Some(f));
                    }
                }
                _ => {}
            }
        }
        Ok(None)
    }
}

fn ler_moov(moov: &[u8]) -> Result<Cabecalho> {
    let mut video = None;
    let mut audios = Vec::new();
    let mut parametros = Vec::new();
    for (_, trak) in caixas(moov).filter(|(t, _)| *t == b"trak") {
        let tkhd = caixa(trak, &[b"tkhd"]).context("sem tkhd")?;
        let mdhd = caixa(trak, &[b"mdia", b"mdhd"]).context("sem mdhd")?;
        let hdlr = caixa(trak, &[b"mdia", b"hdlr"]).context("sem hdlr")?;
        let stsd = caixa(trak, &[b"mdia", b"minf", b"stbl", b"stsd"]).context("sem stsd")?;
        let v1 = tkhd.first() == Some(&1);
        let id = u32be(tkhd, if v1 { 20 } else { 12 })?;
        let fim = tkhd.len();
        let mut f = Faixa {
            id,
            escala: u32be(mdhd, if mdhd.first() == Some(&1) { 20 } else { 12 })?.max(1),
            stsd: stsd.to_vec(),
            tamanho: (u32be(tkhd, fim - 8)?, u32be(tkhd, fim - 4)?),
            dur_padrao: 0,
            tam_padrao: 0,
            flags_padrao: 0,
        };
        if let Some(mvex) = caixa(moov, &[b"mvex"]) {
            for (_, t) in caixas(mvex).filter(|(t, _)| *t == b"trex") {
                if u32be(t, 4)? == id {
                    (f.dur_padrao, f.tam_padrao, f.flags_padrao) = (u32be(t, 12)?, u32be(t, 16)?, u32be(t, 20)?);
                }
            }
        }
        match hdlr.get(8..12) {
            Some(b"vide") => {
                parametros = ler_parametros(stsd).context("vídeo sem SPS/PPS")?;
                video = Some(f);
            }
            Some(b"soun") => audios.push(f),
            _ => {}
        }
    }
    Ok(Cabecalho { video: video.context("gravação sem vídeo")?, audios, parametros })
}

fn ler_parametros(stsd: &[u8]) -> Option<Vec<u8>> {
    // stsd: versão + contagem (8), depois avc1: 78 bytes fixos e as caixas filhas.
    let (_, avc1) = caixas(stsd.get(8..)?).next()?;
    let c = caixa(avc1.get(78..)?, &[b"avcC"])?;
    let mut out = Vec::new();
    let mut i = 6;
    for lista in 0..2 {
        let n = if lista == 0 { c.get(5)? & 31 } else { *c.get(i - 1)? };
        for _ in 0..n {
            let tam = u16::from_be_bytes(c.get(i..i + 2)?.try_into().ok()?) as usize;
            out.extend([0, 0, 0, 1]);
            out.extend(c.get(i + 2..i + 2 + tam)?);
            i += 2 + tam;
        }
        i += 1;
    }
    Some(out)
}

fn ler_fragmento(cab: &Cabecalho, moof: &[u8], dados: Vec<u8>, cab_mdat: usize) -> Result<Option<Fragmento>> {
    // Os deslocamentos contam a partir do início do moof.
    let base = (moof.len() + 8 + cab_mdat) as i64;
    let (mut video, mut audios) = (Pedaco::default(), vec![Pedaco::default(); cab.audios.len()]);
    for (_, traf) in caixas(moof).filter(|(t, _)| *t == b"traf") {
        let tfhd = caixa(traf, &[b"tfhd"]).context("sem tfhd")?;
        let flags = u32be(tfhd, 0)? & 0xff_ffff;
        let id = u32be(tfhd, 4)?;
        let (faixa, saida) = if id == cab.video.id {
            (&cab.video, &mut video)
        } else if let Some(i) = cab.audios.iter().position(|a| a.id == id) {
            (&cab.audios[i], &mut audios[i])
        } else {
            continue;
        };
        let mut i = 8;
        let mut campo = |bit: u32, tam: usize| -> Result<Option<u32>> {
            if flags & bit == 0 {
                return Ok(None);
            }
            i += tam;
            Ok(Some(u32be(tfhd, i - 4)?))
        };
        campo(1, 8)?;
        campo(2, 4)?;
        let dur = campo(8, 4)?.unwrap_or(faixa.dur_padrao);
        let tam = campo(0x10, 4)?.unwrap_or(faixa.tam_padrao);
        let fl = campo(0x20, 4)?.unwrap_or(faixa.flags_padrao);
        if let Some(t) = caixa(traf, &[b"tfdt"]) {
            saida.inicio = if t.first() == Some(&1) { u64be(t, 4)? } else { u32be(t, 4)? as u64 };
        }
        for (k, (_, trun)) in caixas(traf).filter(|(t, _)| *t == b"trun").enumerate() {
            let flags = u32be(trun, 0)? & 0xff_ffff;
            let n = u32be(trun, 4)?;
            let mut i = 8;
            let mut ler = |bit: u32| -> Result<Option<u32>> {
                if flags & bit == 0 {
                    return Ok(None);
                }
                i += 4;
                Ok(Some(u32be(trun, i - 4)?))
            };
            let pos = ler(1)?.map_or(0, |d| d as i32 as i64 - base);
            let primeira = ler(4)?;
            if k == 0 {
                saida.pos = usize::try_from(pos).context("fragmento fora do lugar")?;
            }
            for j in 0..n {
                let d = ler(0x100)?.unwrap_or(dur);
                let t = ler(0x200)?.unwrap_or(tam);
                let f = ler(0x400)?.or(primeira.filter(|_| j == 0)).unwrap_or(fl);
                ler(0x800)?;
                // Bit 16: "não é quadro-chave".
                saida.amostras.push(Amostra { tam: t, dur: d, chave: f & 0x1_0000 == 0 });
            }
        }
        let total: usize = saida.amostras.iter().map(|a| a.tam as usize).sum();
        if saida.pos + total > dados.len() {
            bail!("fragmento incompleto");
        }
    }
    if video.amostras.is_empty() {
        return Ok(None);
    }
    let seg = |x: u64| x as f64 / cab.video.escala as f64;
    let (t, fim) = (seg(video.inicio), seg(video.inicio + video.amostras.iter().map(|a| a.dur as u64).sum::<u64>()));
    Ok(Some(Fragmento { dados, video, audios, t, fim, n: 0 }))
}

impl Fragmento {
    /// O primeiro quadro, que é um quadro-chave, pronto para decodificar sozinho.
    pub fn quadro_chave(&self, cab: &Cabecalho) -> Option<Vec<u8>> {
        let a = self.video.amostras.first().filter(|a| a.chave)?;
        let mut nal = &self.dados[self.video.pos..self.video.pos + a.tam as usize];
        let mut out = Vec::with_capacity(a.tam as usize + cab.parametros.len() + 16);
        out.extend(&cab.parametros);
        while nal.len() > 4 {
            let n = u32be(nal, 0).ok()? as usize;
            let corpo = nal.get(4..4 + n)?;
            // SPS, PPS e delimitadores já vão no começo e no fim.
            if !matches!(corpo.first()? & 31, 7..=9) {
                out.extend([0, 0, 0, 1]);
                out.extend(corpo);
            }
            nal = &nal[4 + n..];
        }
        // Um delimitador no fim avisa o decodificador que o quadro acabou.
        out.extend([0, 0, 0, 1, 9, 0x10]);
        Some(out)
    }
    pub fn bytes(&self) -> usize {
        self.dados.len()
    }
}

// ---------- escrita ----------

#[derive(Default)]
struct Tabela {
    tams: Vec<u32>,
    /// Durações repetidas: (quantas, quanto).
    durs: Vec<(u32, u32)>,
    chaves: Vec<u32>,
    /// Onde começa cada grupo de amostras e quantas tem.
    grupos: Vec<(u64, u32)>,
    fim: u64,
}

impl Tabela {
    fn por(&mut self, a: Amostra) {
        self.tams.push(a.tam);
        if a.chave {
            self.chaves.push(self.tams.len() as u32);
        }
        self.duracao(a.dur);
    }
    fn duracao(&mut self, d: u32) {
        self.fim += d as u64;
        match self.durs.last_mut() {
            Some(u) if u.1 == d => u.0 += 1,
            _ => self.durs.push((1, d)),
        }
    }
    /// Estica a última amostra até completar `mais`.
    fn esticar(&mut self, mais: u32) {
        if let Some(u) = self.durs.last_mut() {
            let d = u.1;
            u.0 -= 1;
            if u.0 == 0 {
                self.durs.pop();
            }
            self.fim -= d as u64;
            self.duracao(d + mais);
        }
    }
}

pub struct Escritor {
    f: File,
    caminho: PathBuf,
    cab: Arc<Cabecalho>,
    reserva: u64,
    pos: u64,
    video: Tabela,
    audios: Vec<Tabela>,
    /// Quanto somar ao tempo de entrada para chegar ao de saída: no vídeo e em cada som.
    ajuste: Option<(i64, Vec<i64>)>,
}

/// Um bloco AAC-LC estéreo mudo, para as emendas.
const SILENCIO: [u8; 9] = [0x21, 0x00, 0x49, 0x90, 0x02, 0x19, 0x00, 0x23, 0x80];
const FTYP: &[u8] = b"\0\0\0\x20ftypisom\0\0\x02\0isomiso2avc1mp41";

impl Escritor {
    /// `reserva`: espaço guardado no começo para o índice. Com ele na frente, o
    /// vídeo toca na hora em qualquer lugar, e nada precisa ser reescrito no fim.
    pub fn novo(caminho: &Path, cab: Arc<Cabecalho>, reserva: u64) -> Result<Self> {
        let mut f = File::create(caminho).with_context(|| format!("não consegui criar {}", caminho.display()))?;
        f.write_all(FTYP)?;
        let mut livre = vec![0u8; reserva as usize];
        livre[..4].copy_from_slice(&(reserva as u32).to_be_bytes());
        livre[4..8].copy_from_slice(b"free");
        f.write_all(&livre)?;
        f.write_all(b"\0\0\0\x01mdat\0\0\0\0\0\0\0\x10")?;
        let pos = FTYP.len() as u64 + reserva + 16;
        let audios = cab.audios.iter().map(|_| Tabela::default()).collect();
        Ok(Self { f, caminho: caminho.into(), cab, reserva, pos, video: Tabela::default(), audios, ajuste: None })
    }

    /// Duração já escrita, em segundos.
    pub fn duracao(&self) -> f64 {
        self.video.fim as f64 / self.cab.video.escala as f64
    }

    /// Acrescenta um fragmento. `corte`: ele não continua o anterior.
    pub fn por(&mut self, frag: &Fragmento, corte: bool) -> Result<()> {
        self.f.seek(SeekFrom::Start(self.pos))?;
        self.f.write_all(&frag.dados).context("não consegui gravar no disco")?;
        let base = self.pos;
        self.pos += frag.dados.len() as u64;

        let ev = self.cab.video.escala as i64;
        if corte || self.ajuste.is_none() {
            let (saida, entrada) = (self.video.fim as i64, frag.video.inicio as i64);
            let nos_sons = self.cab.audios.iter().map(|a| {
                let em_audio = |v: i64| (v as f64 * a.escala as f64 / ev as f64).round() as i64;
                em_audio(saida) - em_audio(entrada)
            });
            self.ajuste = Some((saida - entrada, nos_sons.collect()));
        }
        let (dv, ref das) = *self.ajuste.as_ref().unwrap();

        // A captura pode pular um trecho (jogo minimizado): o último quadro espera.
        let salto = frag.video.inicio as i64 + dv - self.video.fim as i64;
        if salto > 0 {
            self.video.esticar(salto as u32);
        }
        for a in &frag.video.amostras {
            self.video.por(*a);
        }
        self.video.grupos.push((base + frag.video.pos as u64, frag.video.amostras.len() as u32));

        // O som é realinhado à imagem a cada emenda, em blocos inteiros: o erro fica
        // abaixo de meio bloco (11 ms) e nunca se acumula.
        for ((audio, som), da) in self.audios.iter_mut().zip(&frag.audios).zip(das) {
            let mut sobra = audio.fim as i64 - (som.inicio as i64 + da);
            let mut pos = base + som.pos as u64;
            let mut n = 0;
            for a in &som.amostras {
                let dur = a.dur.max(1) as i64;
                if n == 0 && sobra * 2 > dur {
                    sobra -= dur;
                    pos += a.tam as u64;
                    continue;
                }
                if n == 0 && sobra * 2 < -dur {
                    let mudos = ((-sobra * 2 + dur) / (dur * 2)).min(100_000) as usize;
                    self.f.write_all(&SILENCIO.repeat(mudos))?;
                    audio.grupos.push((self.pos, mudos as u32));
                    self.pos += (SILENCIO.len() * mudos) as u64;
                    for _ in 0..mudos {
                        audio.por(Amostra { tam: SILENCIO.len() as u32, dur: a.dur, chave: false });
                    }
                }
                audio.por(Amostra { chave: false, ..*a });
                n += 1;
            }
            if n > 0 {
                audio.grupos.push((pos, n));
            }
        }
        Ok(())
    }

    /// Grava o índice. Depois disto, o arquivo é um MP4 completo e pode tocar.
    pub fn indexar(&mut self) -> Result<()> {
        let mdat = FTYP.len() as u64 + self.reserva;
        self.f.seek(SeekFrom::Start(mdat + 8))?;
        self.f.write_all(&(self.pos - mdat).to_be_bytes())?;
        let moov = self.moov();
        let resto = self.reserva.checked_sub(moov.len() as u64).filter(|r| *r >= 8);
        if let Some(r) = resto {
            self.f.seek(SeekFrom::Start(FTYP.len() as u64))?;
            let mut b = moov;
            b.extend((r as u32).to_be_bytes());
            b.extend(b"free");
            self.f.write_all(&b)?;
            self.f.set_len(self.pos)?;
        } else {
            // Não coube na frente (gravação muito longa): vai no fim.
            self.f.seek(SeekFrom::Start(self.pos))?;
            self.f.write_all(&moov)?;
            self.f.set_len(self.pos + moov.len() as u64)?;
        }
        Ok(())
    }

    /// Fecha e dá o nome definitivo.
    pub fn terminar(mut self, destino: &Path) -> Result<()> {
        self.indexar()?;
        let de = self.caminho.clone();
        drop(self);
        renomear(&de, destino)
    }
    pub fn descartar(self) {
        let c = self.caminho.clone();
        drop(self);
        let _ = std::fs::remove_file(c);
    }

    fn moov(&self) -> Vec<u8> {
        const ESCALA: u64 = 1000;
        let ms = |t: &Tabela, f: &Faixa| t.fim * ESCALA / f.escala as u64;
        let dv = ms(&self.video, &self.cab.video);
        let das: Vec<u64> = self.audios.iter().zip(&self.cab.audios).map(|(t, a)| ms(t, a)).collect();
        let mut b = Vec::with_capacity(self.video.tams.len() * 6 + 4096);
        montar(&mut b, b"moov", |b| {
            montar(b, b"mvhd", |b| {
                nums(b, &[0, 0, 0, ESCALA as u32, das.iter().fold(dv, |a, d| a.max(*d)) as u32, 0x1_0000]);
                b.extend([1, 0]);
                b.extend([0; 10]);
                nums(b, &MATRIZ);
                b.extend([0; 24]);
                nums(b, &[self.audios.len() as u32 + 2]);
            });
            faixa(b, 1, &self.cab.video, &self.video, dv as u32, "ValRecord");
            for (i, (t, a)) in self.audios.iter().zip(&self.cab.audios).enumerate().filter(|(_, (t, _))| !t.tams.is_empty()) {
                // O nome que os editores mostram.
                let nome = if self.audios.len() == 1 { "ValRecord" } else { ["Tudo junto", "Jogo", "Voz"].get(i).unwrap_or(&"Som") };
                faixa(b, i as u32 + 2, a, t, das[i] as u32, nome);
            }
        });
        b
    }
}

/// O antivírus pode segurar por um instante um arquivo que acabou de ser escrito.
pub fn renomear(de: &Path, para: &Path) -> Result<()> {
    for _ in 0..25 {
        if std::fs::rename(de, para).is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    std::fs::rename(de, para).with_context(|| format!("não consegui salvar {}", para.display()))
}

const MATRIZ: [u32; 9] = [0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000];

fn nums(b: &mut Vec<u8>, v: &[u32]) {
    for x in v {
        b.extend(x.to_be_bytes());
    }
}
fn montar(b: &mut Vec<u8>, tipo: &[u8; 4], corpo: impl FnOnce(&mut Vec<u8>)) {
    let i = b.len();
    b.extend([0; 4]);
    b.extend(tipo);
    corpo(b);
    let n = (b.len() - i) as u32;
    b[i..i + 4].copy_from_slice(&n.to_be_bytes());
}

/// O vídeo é a faixa 1, e o som principal, a 2.
fn faixa(b: &mut Vec<u8>, id: u32, f: &Faixa, t: &Tabela, dur_ms: u32, nome: &str) {
    let video = id == 1;
    // Só o som principal fica ligado: há players que tocam juntos todos os que estiverem.
    let ligada = if id <= 2 { 3 } else { 2 };
    montar(b, b"trak", |b| {
        montar(b, b"tkhd", |b| {
            nums(b, &[ligada, 0, 0, id, 0, dur_ms, 0, 0]);
            b.extend([0, 0, 0, if video { 0 } else { 1 }]);
            b.extend(if video { [0, 0, 0, 0] } else { [1, 0, 0, 0] });
            nums(b, &MATRIZ);
            nums(b, &[f.tamanho.0, f.tamanho.1]);
        });
        montar(b, b"mdia", |b| {
            montar(b, b"mdhd", |b| {
                nums(b, &[0x100_0000, 0, 0, 0, 0, f.escala]);
                b.extend(t.fim.to_be_bytes());
                b.extend([0x55, 0xc4, 0, 0]);
            });
            montar(b, b"hdlr", |b| {
                nums(b, &[0, 0]);
                b.extend(if video { b"vide" } else { b"soun" });
                nums(b, &[0, 0, 0]);
                b.extend(nome.as_bytes());
                b.push(0);
            });
            montar(b, b"minf", |b| {
                if video {
                    montar(b, b"vmhd", |b| nums(b, &[1, 0, 0]));
                } else {
                    montar(b, b"smhd", |b| nums(b, &[0, 0]));
                }
                montar(b, b"dinf", |b| {
                    montar(b, b"dref", |b| {
                        nums(b, &[0, 1]);
                        montar(b, b"url ", |b| nums(b, &[1]));
                    })
                });
                montar(b, b"stbl", |b| {
                    montar(b, b"stsd", |b| b.extend(&f.stsd));
                    montar(b, b"stts", |b| {
                        nums(b, &[0, t.durs.len() as u32]);
                        for (n, d) in &t.durs {
                            nums(b, &[*n, *d]);
                        }
                    });
                    if video {
                        montar(b, b"stss", |b| {
                            nums(b, &[0, t.chaves.len() as u32]);
                            nums(b, &t.chaves);
                        });
                    }
                    montar(b, b"stsc", |b| {
                        let mut v: Vec<[u32; 3]> = Vec::new();
                        for (i, (_, n)) in t.grupos.iter().enumerate() {
                            if v.last().is_none_or(|u| u[1] != *n) {
                                v.push([i as u32 + 1, *n, 1]);
                            }
                        }
                        nums(b, &[0, v.len() as u32]);
                        for x in v {
                            nums(b, &x);
                        }
                    });
                    montar(b, b"stsz", |b| {
                        nums(b, &[0, 0, t.tams.len() as u32]);
                        nums(b, &t.tams);
                    });
                    montar(b, b"co64", |b| {
                        nums(b, &[0, t.grupos.len() as u32]);
                        for (p, _) in &t.grupos {
                            b.extend(p.to_be_bytes());
                        }
                    });
                });
            });
        });
    });
}

// ---------- consultas rápidas ----------

/// Lê só o índice (`moov`) de um MP4, pulando os dados.
fn indice(p: &Path) -> Option<Vec<u8>> {
    let mut f = File::open(p).ok()?;
    let total = f.metadata().ok()?.len();
    let mut i = 0u64;
    for _ in 0..64 {
        if i + 8 > total {
            return None;
        }
        f.seek(SeekFrom::Start(i)).ok()?;
        let mut c = [0u8; 16];
        let n = f.read(&mut c).ok()?;
        let mut tam = u32be(&c, 0).ok()? as u64;
        let mut cab = 8;
        if tam == 1 && n >= 16 {
            tam = u64be(&c, 8).ok()?;
            cab = 16;
        } else if tam == 0 {
            tam = total - i;
        }
        if tam < cab {
            return None;
        }
        if &c[4..8] == b"moov" {
            if tam > 64 << 20 || i + tam > total {
                return None;
            }
            f.seek(SeekFrom::Start(i + cab)).ok()?;
            let mut b = vec![0u8; (tam - cab) as usize];
            f.read_exact(&mut b).ok()?;
            return Some(b);
        }
        i = i.checked_add(tam)?;
    }
    None
}

/// Duração em segundos, sem abrir nenhum programa. `None` se não for um MP4 comum.
pub fn duracao(p: &Path) -> Option<f64> {
    let m = indice(p)?;
    let h = caixa(&m, &[b"mvhd"])?;
    let (escala, dur) = if h.first() == Some(&1) {
        (u32be(h, 20).ok()?, u64be(h, 24).ok()?)
    } else {
        (u32be(h, 12).ok()?, u32be(h, 16).ok()? as u64)
    };
    (escala > 0 && dur > 0).then(|| dur as f64 / escala as f64)
}

/// Instantes dos quadros-chave do vídeo, em segundos.
pub fn chaves(p: &Path) -> Option<Vec<f64>> {
    let m = indice(p)?;
    let (_, trak) = caixas(&m).filter(|(t, _)| *t == b"trak").find(|(_, t)| caixa(t, &[b"mdia", b"hdlr"]).and_then(|h| h.get(8..12)) == Some(b"vide"))?;
    let mdhd = caixa(trak, &[b"mdia", b"mdhd"])?;
    let escala = u32be(mdhd, if mdhd.first() == Some(&1) { 20 } else { 12 }).ok()? as f64;
    let stbl = caixa(trak, &[b"mdia", b"minf", b"stbl"])?;
    let (stss, stts) = (caixa(stbl, &[b"stss"])?, caixa(stbl, &[b"stts"])?);
    let mut quais = (0..u32be(stss, 4).ok()? as usize).map_while(|i| u32be(stss, 8 + i * 4).ok()).peekable();
    let mut out = Vec::new();
    let (mut amostra, mut t) = (1u64, 0u64);
    for i in 0..u32be(stts, 4).ok()? as usize {
        let (n, d) = (u32be(stts, 8 + i * 8).ok()? as u64, u32be(stts, 12 + i * 8).ok()? as u64);
        while let Some(&k) = quais.peek().filter(|&&k| (k as u64) < amostra + n) {
            out.push((t + (k as u64 - amostra) * d) as f64 / escala);
            quais.next();
        }
        amostra += n;
        t += n * d;
    }
    (!out.is_empty()).then_some(out)
}

/// Configuração dos codecs. Vídeos com a mesma podem ser emendados sem recodificar.
pub fn configuracao(p: &Path) -> Option<Vec<u8>> {
    let m = indice(p)?;
    let mut out = Vec::new();
    let mut com_som = false;
    for (_, trak) in caixas(&m).filter(|(t, _)| *t == b"trak") {
        let tipo = caixa(trak, &[b"mdia", b"hdlr"])?.get(8..12)?;
        let (_, amostra) = caixas(caixa(trak, &[b"mdia", b"minf", b"stbl", b"stsd"])?.get(8..)?).next()?;
        match tipo {
            b"vide" => out.extend(caixa(amostra.get(78..)?, &[b"avcC"]).or_else(|| caixa(&amostra[78..], &[b"hvcC"]))?),
            // Canais, bits e taxa de amostragem.
            // As faixas separadas não contam: sem elas o vídeo ainda pode ser emendado.
            b"soun" if !com_som => {
                com_som = true;
                out.extend(amostra.get(16..28)?)
            }
            _ => {}
        }
    }
    (!out.is_empty()).then_some(out)
}

pub fn sons(p: &Path) -> usize {
    let som = |t: &[u8]| caixa(t, &[b"mdia", b"hdlr"]).and_then(|h| h.get(8..12)) == Some(b"soun");
    indice(p).map_or(0, |m| caixas(&m).filter(|(t, b)| *t == b"trak" && som(b)).count())
}
pub fn tem_som(p: &Path) -> bool {
    sons(p) > 0
}

/// Um arquivo que ficou aberto numa queda: corta o que passou do último índice.
/// Falso se não chegou a ter nenhuma jogada.
pub fn recuperar(p: &Path) -> Result<bool> {
    let f = std::fs::OpenOptions::new().read(true).write(true).open(p)?;
    let mut i = 0u64;
    let total = f.metadata()?.len();
    let mut r = &f;
    while i + 16 <= total {
        r.seek(SeekFrom::Start(i))?;
        let mut c = [0u8; 16];
        r.read_exact(&mut c)?;
        let tam = match u32be(&c, 0)? {
            1 => u64be(&c, 8)?,
            n => n as u64,
        };
        if &c[4..8] == b"mdat" {
            if tam <= 16 {
                return Ok(false);
            }
            // Índice no fim: já vem logo depois dos dados.
            if duracao(p).is_some() {
                let mut d = [0u8; 8];
                let tem = i + tam + 8 <= total && r.seek(SeekFrom::Start(i + tam)).is_ok() && r.read_exact(&mut d).is_ok() && &d[4..8] == b"moov";
                f.set_len(i + tam + if tem { u32be(&d, 0)? as u64 } else { 0 })?;
                return Ok(true);
            }
            return Ok(false);
        }
        if tam < 8 {
            return Ok(false);
        }
        i += tam;
    }
    Ok(false)
}

#[cfg(test)]
pub mod testes {
    use super::*;
    use std::process::Command;

    /// 12 s de vídeo e som de teste, no mesmo formato que sai do gravador.
    pub fn fluxo(seg: u32) -> Vec<u8> {
        let o = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=s=320x180:r=60", "-f", "lavfi", "-i", "sine=440:r=48000"])
            .args(["-t", &seg.to_string(), "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-bf", "0", "-g", "60", "-sc_threshold", "0"])
            .args(["-c:a", "aac", "-f", "mp4", "-movflags", "+empty_moov+default_base_moof+frag_keyframe+skip_trailer", "-"])
            .output()
            .expect("ffmpeg");
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        o.stdout
    }
    pub fn tudo(b: &[u8]) -> (Arc<Cabecalho>, Vec<Fragmento>) {
        let mut l = Leitor::novo(b);
        let c = Arc::new(l.cabecalho().unwrap());
        let mut v = Vec::new();
        while let Some(f) = l.proximo(&c).unwrap() {
            v.push(f);
        }
        (c, v)
    }
    fn conferir(p: &Path) -> (f64, usize, String) {
        // A duração que o ffmpeg vê, e um quadro por linha.
        let o = Command::new("ffmpeg").args(["-hide_banner", "-i"]).arg(p).output().unwrap();
        let t = String::from_utf8_lossy(&o.stderr).into_owned();
        let d = t.split_once("Duration: ").unwrap().1.split_once(',').unwrap().0;
        let d = d.split(':').fold(0.0, |s, x| s * 60.0 + x.parse::<f64>().unwrap());
        let o = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(p).args(["-map", "0:v", "-f", "framemd5", "-", "-map", "0:a", "-f", "null", "-"]).output().unwrap();
        let n = String::from_utf8(o.stdout).unwrap().lines().filter(|l| !l.starts_with('#') && !l.is_empty()).count();
        (d, n, String::from_utf8_lossy(&o.stderr).into_owned())
    }

    #[test]
    fn le_os_fragmentos_de_um_segundo() {
        let (c, v) = tudo(&fluxo(5));
        assert_eq!(v.len(), 5);
        for (i, f) in v.iter().enumerate() {
            assert!((f.t - i as f64).abs() < 1e-4, "{i}: {}", f.t);
            assert!((f.fim - f.t - 1.0).abs() < 1e-4 && f.n == i as u64);
            assert_eq!(f.video.amostras.len(), 60);
            assert!(f.quadro_chave(&c).unwrap().starts_with(&[0, 0, 0, 1, 0x67]));
        }
    }

    #[test]
    fn escreve_mp4_valido_e_sincronizado_depois_de_cortes() {
        let (c, v) = tudo(&fluxo(12));
        let p = std::env::temp_dir().join("valrecord-teste-corte.mp4");
        let mut e = Escritor::novo(&p, c, 1 << 20).unwrap();
        // Segundos 1-3, 6-7 e 10-11: três trechos.
        for (i, corte) in [(1, true), (2, false), (3, false), (6, true), (7, false), (10, true), (11, false)] {
            e.por(&v[i], corte).unwrap();
        }
        e.indexar().unwrap();
        assert!((e.duracao() - 7.0).abs() < 1e-6);
        // O som acompanha a imagem com menos de um quadro de diferença.
        let som = e.audios[0].fim as f64 / 48000.0;
        assert!((som - 7.0).abs() < 0.03, "som com {som}");
        assert!(e.audios[0].durs[0].0 > 320 && e.audios[0].durs.len() <= 2, "blocos de som desiguais: {:?}", e.audios[0].durs);
        let (d, n, erros) = conferir(&p);
        assert!((d - 7.0).abs() < 0.03 && n == 420 && erros.is_empty(), "{d} {n} {erros}");
        assert_eq!(chaves(&p).unwrap(), [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        assert!((duracao(&p).unwrap() - 7.0).abs() < 0.03);
        std::fs::remove_file(p).unwrap();
    }

    /// O som principal, um grave só do jogo e um agudo só da voz: os três continuam lá, cada um
    /// no seu lugar, depois de gravar com cortes, recortar e emendar.
    #[test]
    fn faixas_separadas_seguem_juntas() {
        let o = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=s=320x180:r=60"])
            .args(["440", "220", "880"].iter().flat_map(|f| ["-f".into(), "lavfi".into(), "-i".into(), format!("sine={f}:r=48000")]))
            .args(["-map", "0:v", "-map", "1:a", "-map", "2:a", "-map", "3:a", "-t", "8", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"])
            .args(["-bf", "0", "-g", "60", "-sc_threshold", "0", "-c:a", "aac", "-f", "mp4", "-movflags", "+empty_moov+default_base_moof+frag_keyframe+skip_trailer", "-"])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let (c, v) = tudo(&o.stdout);
        assert_eq!(c.audios.len(), 3);
        let pasta = std::env::temp_dir();
        let (p, corte, junto) = (pasta.join("valrecord-teste-faixas.mp4"), pasta.join("valrecord-teste-faixas-c.mp4"), pasta.join("valrecord-teste-faixas-j.mp4"));
        let mut e = Escritor::novo(&p, c, 1 << 20).unwrap();
        for (i, pula) in [(0, true), (1, false), (4, true), (5, false), (6, false)] {
            e.por(&v[i], pula).unwrap();
        }
        e.indexar().unwrap();
        // O último pedaço já chega do ffmpeg com o som um pouco à frente ou atrás da imagem.
        // Descontado isso, sobra menos do que um bloco de som (21 ms).
        for (a, s) in e.audios.iter().zip(&v[6].audios) {
            let sobra = (s.inicio + s.amostras.iter().map(|x| x.dur as u64).sum::<u64>()) as f64 / 48000.0 - v[6].fim;
            println!("som até {:.4}, sobra do ffmpeg {sobra:.4}", a.fim as f64 / 48000.0);
            assert!((a.fim as f64 / 48000.0 - 5.0 - sobra).abs() < 0.0215 && sobra.abs() < 0.05, "som com {}, sobra {sobra}", a.fim);
        }
        drop(e);
        // Começando em cima de um quadro-chave, é nele que o corte começa, e não no anterior.
        let k = chaves(&p).unwrap()[1];
        assert_eq!(crate::ff::cortar(&p, k, k + 3.0, &corte).unwrap(), k);
        crate::ff::montar(&[p.clone(), corte.clone()], &junto, false).unwrap();
        for (q, d) in [(&p, 5.0), (&corte, 3.0), (&junto, 8.0)] {
            assert_eq!(sons(q), 3, "{}", q.display());
            let dura = duracao(q).unwrap();
            assert!((dura - d).abs() < 0.1, "{} com {dura}", q.display());
            for (i, hz) in [440.0, 220.0, 880.0].into_iter().enumerate() {
                let o = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(q).args(["-map", &format!("0:a:{i}"), "-ac", "1", "-f", "f32le", "-"]).output().unwrap();
                assert!(o.status.success() && o.stderr.is_empty(), "{}", String::from_utf8_lossy(&o.stderr));
                let s: Vec<f32> = o.stdout.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
                assert!((s.len() as f64 / 48000.0 - d).abs() < 0.1, "faixa {i} com {}", s.len());
                let subidas = s.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f64 / (s.len() as f64 / 48000.0);
                assert!((subidas - hz).abs() < hz * 0.03, "faixa {i}: {subidas} Hz");
            }
        }
        // Um vídeo sem as faixas separadas ainda pode ser emendado a um com elas.
        let so_um = pasta.join("valrecord-teste-faixas-1.mp4");
        assert!(Command::new("ffmpeg").args(["-v", "error", "-y", "-i"]).arg(&p).args(["-map", "0:v", "-map", "0:a:0", "-c", "copy"]).arg(&so_um).status().unwrap().success());
        crate::ff::montar(&[p.clone(), so_um.clone()], &junto, false).unwrap();
        assert_eq!(sons(&junto), 1);
        for q in [p, corte, junto, so_um] {
            let _ = std::fs::remove_file(q);
        }
    }

    #[test]
    fn sobrevive_a_uma_queda_no_meio() {
        let (c, v) = tudo(&fluxo(6));
        let p = std::env::temp_dir().join("valrecord-teste-queda.mp4");
        let mut e = Escritor::novo(&p, c, 1 << 20).unwrap();
        e.por(&v[0], true).unwrap();
        assert!(!{
            e.f.flush().unwrap();
            recuperar(&p).unwrap()
        });
        let mut e = Escritor::novo(&p, e.cab.clone(), 1 << 20).unwrap();
        e.por(&v[0], true).unwrap();
        e.por(&v[1], false).unwrap();
        e.indexar().unwrap();
        e.por(&v[2], false).unwrap(); // caiu aqui, sem indexar
        drop(e);
        assert!(recuperar(&p).unwrap());
        let (d, n, erros) = conferir(&p);
        assert!((d - 2.0).abs() < 0.03 && n == 120 && erros.is_empty(), "{d} {n} {erros}");
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn indice_que_nao_cabe_na_frente_vai_para_o_fim() {
        let (c, v) = tudo(&fluxo(4));
        let p = std::env::temp_dir().join("valrecord-teste-fim.mp4");
        let mut e = Escritor::novo(&p, c, 64).unwrap();
        for (i, f) in v.iter().enumerate() {
            e.por(f, i == 0).unwrap();
            e.indexar().unwrap();
        }
        drop(e);
        let (d, n, erros) = conferir(&p);
        assert!((d - 4.0).abs() < 0.03 && n == 240 && erros.is_empty(), "{d} {n} {erros}");
        assert!(recuperar(&p).unwrap());
        assert_eq!(conferir(&p).1, 240);
        std::fs::remove_file(p).unwrap();
    }
}
