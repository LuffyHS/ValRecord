//! Som da partida em f32 estéreo 48 kHz, com cada amostra na hora em que saiu do jogo.
//!
//! O Windows entrega só o que o processo do jogo toca, no volume cheio, sem o resto do
//! PC. Se ele não aceitar, vale tudo o que sai pela placa de som. A voz do microfone, se
//! for pedida, entra somada ao som do jogo, no mesmo relógio.
use crate::registro;
use crate::ruido::{Nivel, Supressor};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const TAXA: i64 = 48_000;
/// Unidades do relógio do Windows em um segundo.
const SEGUNDO: i64 = 10_000_000;
type Amostra = [f32; 2];

/// O relógio que também carimba os quadros da captura, em unidades de 100 ns.
#[cfg(windows)]
pub fn relogio() -> i64 {
    use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    let (mut agora, mut por_segundo) = (0i64, 1i64);
    unsafe {
        QueryPerformanceFrequency(&mut por_segundo);
        QueryPerformanceCounter(&mut agora);
    }
    (agora as i128 * SEGUNDO as i128 / por_segundo as i128) as i64
}
#[cfg(not(windows))]
pub fn relogio() -> i64 {
    static ZERO: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    (ZERO.get_or_init(Instant::now).elapsed().as_nanos() / 100) as i64
}

/// Diferença grande demais para ser só um tranco: houve um buraco no som.
const BURACO: i64 = TAXA * 30 / 1000;
/// De quanto em quanto se confere se a linha saiu do lugar: a primeira vez logo, para
/// tirar o atraso do primeiro pacote, e depois com mais calma.
const PRIMEIRA_CONFERENCIA: i64 = TAXA;
const CONFERENCIA: i64 = 4 * TAXA;
/// 2 ms: menos que isso ninguém percebe.
const TOLERANCIA: i64 = TAXA / 500;
/// Um acerto de uma amostra a cada 10 ms muda o tom em 0,2%: ninguém ouve.
const PASSO: usize = 480;
/// Sem som chegando, o silêncio vem um pouco atrás do relógio, para não atropelar um
/// pacote atrasado.
const ESPERA: i64 = TAXA * 3 / 10;
/// Máximo de silêncio por vez: um buraco grande se fecha em poucas voltas.
const SILENCIO: i64 = TAXA / 2;

/// Uma linha do tempo sem buracos, montada com o que o Windows entrega.
///
/// Um pacote nunca chega antes da hora, só atrasado. Por isso quem manda é o menos
/// atrasado de cada período: ele mostra se a linha saiu do lugar (a placa de som e o PC
/// têm relógios um pouco diferentes) sem se enganar com os trancos de um PC ocupado.
struct Linha {
    inicio: i64,
    /// Posição da próxima amostra, contada do início da gravação.
    proxima: i64,
    /// A linha está em silêncio: o próximo som entra na posição exata dele.
    solta: bool,
    /// O menor atraso deste período, quantas amostras já passaram e de quantas ele é.
    menor: i64,
    vistas: i64,
    periodo: i64,
    /// Amostras a pôr (+) ou tirar (-).
    acerto: i64,
    maior_acerto: i64,
    buracos: u32,
}

impl Linha {
    fn nova(inicio: i64) -> Self {
        Self { inicio, proxima: 0, solta: true, menor: i64::MAX, vistas: 0, periodo: PRIMEIRA_CONFERENCIA, acerto: 0, maior_acerto: 0, buracos: 0 }
    }
    fn posicao(&self, hora: i64) -> i64 {
        (hora - self.inicio) * TAXA / SEGUNDO
    }

    /// Recebe tudo o que chegou até `agora` e devolve o que entra na gravação.
    fn receber(&mut self, agora: i64, novas: &[Amostra]) -> Vec<Amostra> {
        let mut saida = Vec::with_capacity(novas.len() + 1);
        if novas.is_empty() {
            return saida;
        }
        let n = novas.len() as i64;
        let fora = self.posicao(agora) - n - self.proxima;
        if fora.abs() <= BURACO && !self.solta {
            if self.acerto == 0 {
                self.medir(fora, n);
            }
            self.encaixar(novas, &mut saida);
        } else {
            self.buracos += !self.solta as u32;
            (self.menor, self.vistas, self.periodo, self.acerto) = (i64::MAX, 0, PRIMEIRA_CONFERENCIA, 0);
            saida.resize(fora.clamp(0, SILENCIO) as usize, [0.0; 2]);
            if fora <= SILENCIO {
                saida.extend(&novas[(-fora).clamp(0, n) as usize..]);
            }
            // O resto do buraco, ou do silêncio que passou da hora, fica para as próximas voltas.
            self.solta = fora > SILENCIO || -fora > n;
        }
        self.proxima += saida.len() as i64;
        saida
    }

    fn medir(&mut self, fora: i64, n: i64) {
        self.menor = self.menor.min(fora);
        self.vistas += n;
        if self.vistas >= self.periodo {
            if self.menor.abs() > TOLERANCIA {
                self.acerto = self.menor;
                self.maior_acerto = self.maior_acerto.max(self.menor.abs());
            }
            (self.menor, self.vistas, self.periodo) = (i64::MAX, 0, CONFERENCIA);
        }
    }

    /// Estica ou encolhe cada 10 ms em uma amostra, até a linha voltar ao lugar.
    fn encaixar(&mut self, novas: &[Amostra], saida: &mut Vec<Amostra>) {
        for p in novas.chunks(PASSO) {
            let passo = if p.len() == PASSO { self.acerto.signum() } else { 0 };
            if passo == 0 {
                saida.extend_from_slice(p);
                continue;
            }
            self.acerto -= passo;
            let n = (p.len() as i64 + passo) as usize;
            let razao = (p.len() - 1) as f32 / (n - 1) as f32;
            saida.extend((0..n).map(|i| {
                let x = i as f32 * razao;
                let (a, f) = (x as usize, x.fract());
                let b = (a + 1).min(p.len() - 1);
                [p[a][0] + (p[b][0] - p[a][0]) * f, p[a][1] + (p[b][1] - p[a][1]) * f]
            }));
        }
    }

    /// Sem som nenhum chegando, a gravação segue com silêncio, `espera` atrás do relógio.
    fn completar(&mut self, agora: i64, espera: i64) -> Vec<Amostra> {
        let falta = self.posicao(agora) - espera - self.proxima;
        if falta <= 0 {
            return vec![];
        }
        self.buracos += !self.solta as u32;
        self.solta = true;
        let n = falta.min(SILENCIO);
        self.proxima += n;
        vec![[0.0; 2]; n as usize]
    }

    /// O último pedaço não coube na fila: ele vira silêncio quando ela andar.
    fn desfazer(&mut self, n: usize) {
        self.proxima -= n as i64;
        self.solta = true;
    }
}

/// De onde o som vem.
trait Fonte {
    /// Dorme até haver som novo, ou por um instante.
    fn esperar(&self);
    /// Traz tudo o que já chegou. Falso se a fonte morreu (fone desconectado, por exemplo).
    fn ler(&mut self, novas: &mut Vec<Amostra>) -> bool;
    /// A hora da última amostra que `ler` trouxe.
    fn hora(&self) -> i64 {
        relogio()
    }
}

/// Um microfone sem o ruído. A voz limpa sai um pouco depois, mas com a hora em que foi falada.
struct Limpa {
    fonte: Box<dyn Fonte>,
    supressor: Supressor,
    hora: i64,
    avisou: bool,
}

impl Fonte for Limpa {
    fn esperar(&self) {
        self.fonte.esperar();
    }
    fn ler(&mut self, novas: &mut Vec<Amostra>) -> bool {
        let mut cruas = Vec::new();
        let viva = self.fonte.ler(&mut cruas);
        let agora = self.fonte.hora();
        novas.extend(self.supressor.limpar(cruas.into_iter().map(mono)).into_iter().map(|v| [v; 2]));
        self.hora = agora - self.supressor.guardadas() as i64 * SEGUNDO / TAXA;
        if let Some(motivo) = self.supressor.parou.as_ref().filter(|_| !self.avisou) {
            registro::anotar(&format!("microfone: a voz segue com ruído, {motivo}"));
            self.avisou = true;
        }
        viva
    }
    fn hora(&self) -> i64 {
        self.hora
    }
}

/// Sem o supressor, a voz entra como veio: melhor com ruído do que sem voz.
fn limpar(fonte: Box<dyn Fonte>, ruido: Option<Nivel>) -> Box<dyn Fonte> {
    let Some(nivel) = ruido else { return fonte };
    match std::panic::catch_unwind(|| Supressor::novo(nivel)).unwrap_or_else(|_| Err(anyhow::anyhow!("erro interno"))) {
        Ok(supressor) => Box::new(Limpa { fonte, supressor, hora: relogio(), avisou: false }),
        Err(e) => {
            registro::anotar(&format!("microfone: a voz segue com ruído, {e:#}"));
            fonte
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use wasapi::*;

    type Res<T> = Result<T, WasapiError>;

    pub struct Loopback {
        cliente: AudioClient,
        captura: AudioCaptureClient,
        aviso: Option<Handle>,
        bytes: Vec<u8>,
    }

    impl Loopback {
        fn novo(mut cliente: AudioClient, avisa: bool) -> Res<Self> {
            let formato = WaveFormat::new(32, 32, &SampleType::Float, TAXA as usize, 2, None);
            // 2 s de folga: se o PC engasgar, o som espera guardado no Windows.
            let (autoconvert, buffer_duration_hns) = (true, 2 * SEGUNDO);
            let modo = if avisa {
                StreamMode::EventsShared { autoconvert, buffer_duration_hns }
            } else {
                StreamMode::PollingShared { autoconvert, buffer_duration_hns }
            };
            // Uma saída aberta para captura entrega o que ela está tocando.
            cliente.initialize_client(&formato, &Direction::Capture, &modo)?;
            let aviso = avisa.then(|| cliente.set_get_eventhandle()).transpose()?;
            let captura = cliente.get_audiocaptureclient()?;
            cliente.start_stream()?;
            Ok(Self { cliente, captura, aviso, bytes: vec![] })
        }
        /// Só o que este processo toca. Não abre nem toca no processo: quem separa é o Windows.
        pub fn do_processo(id: u32) -> Res<Self> {
            Self::novo(AudioClient::new_application_loopback_client(id, true)?, true)
        }
        pub fn do_pc() -> Res<Self> {
            Self::novo(get_default_device(&Direction::Render)?.get_iaudioclient()?, false)
        }
        pub fn do_microfone(qual: &str) -> Res<Self> {
            let aparelho = if qual == MICROFONE_PADRAO {
                get_default_device(&Direction::Capture)?
            } else {
                let todos = DeviceCollection::new(&Direction::Capture)?;
                let achado = todos.into_iter().flatten().find(|d| d.get_id().is_ok_and(|i| i == qual));
                achado.ok_or_else(|| WasapiError::DeviceNotFound("esse microfone".into()))?
            };
            Self::novo(aparelho.get_iaudioclient()?, true)
        }
        fn tentar_ler(&mut self, novas: &mut Vec<Amostra>) -> Res<()> {
            while let Some(n) = self.captura.get_next_packet_size()?.filter(|n| *n > 0) {
                self.bytes.resize(n as usize * 8, 0);
                let (n, info) = self.captura.read_from_device(&mut self.bytes)?;
                if info.flags.silent {
                    novas.resize(novas.len() + n as usize, [0.0; 2]);
                } else {
                    let v = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                    novas.extend(self.bytes[..n as usize * 8].chunks_exact(8).map(|b| [v(b), v(&b[4..])]));
                }
            }
            Ok(())
        }
    }

    /// O endereço e o nome de cada microfone ligado.
    pub fn microfones() -> Res<Vec<(String, String)>> {
        let todos = DeviceCollection::new(&Direction::Capture)?;
        Ok(todos.into_iter().flatten().filter_map(|d| Some((d.get_id().ok()?, d.get_friendlyname().ok()?))).collect())
    }

    /// O motivo, em palavras que ajudam a resolver.
    pub fn motivo(e: &WasapiError) -> String {
        match e {
            // E_ACCESSDENIED
            WasapiError::Windows(w) if w.code().0 as u32 == 0x8007_0005 => {
                "O Windows não deixou usar o microfone. Libere em Configurações > Privacidade e segurança > Microfone".into()
            }
            WasapiError::DeviceNotFound(_) => "Esse microfone não está conectado".into(),
            e => format!("O microfone não abriu ({e})"),
        }
    }

    impl Fonte for Loopback {
        fn esperar(&self) {
            match &self.aviso {
                Some(a) => drop(a.wait_for_event(20)),
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        fn ler(&mut self, novas: &mut Vec<Amostra>) -> bool {
            self.tentar_ler(novas).is_ok()
        }
    }

    impl Drop for Loopback {
        fn drop(&mut self) {
            let _ = self.cliente.stop_stream();
        }
    }
}

/// Um PC de mentira para os testes: bipa a cada segundo cheio da gravação, com a placa de
/// som num relógio adiantado e entregas atrasadas. `VALRECORD_TESTE_SOM=ppm`.
struct Ensaio {
    inicio: i64,
    ppm: f64,
    entregues: i64,
}

impl Fonte for Ensaio {
    fn esperar(&self) {
        // Às vezes um tranco de 25 ms, como num PC com o jogo ocupando tudo.
        let t = if self.entregues / 480 % 7 == 3 { 25 } else { 9 };
        std::thread::sleep(Duration::from_millis(t));
    }
    fn ler(&mut self, novas: &mut Vec<Amostra>) -> bool {
        let ritmo = TAXA as f64 * (1.0 + self.ppm / 1e6);
        let prontas = ((relogio() - self.inicio) as f64 / SEGUNDO as f64 * ritmo) as i64 / 480 * 480;
        novas.extend((self.entregues..prontas).map(|i| {
            let t = i as f64 / ritmo;
            let v = if t >= 1.0 && t.fract() < 0.05 { (t * 1000.0 * std::f64::consts::TAU).sin() as f32 * 0.6 } else { 0.0 };
            [v, v]
        }));
        self.entregues = self.entregues.max(prontas);
        true
    }
}

type Abrir = fn(i64, Option<u32>, &mut String) -> Option<Box<dyn Fonte>>;

/// `dito`: a última coisa anotada, para não repetir a mesma a cada tentativa.
fn abrir(inicio: i64, processo: Option<u32>, dito: &mut String) -> Option<Box<dyn Fonte>> {
    if let Some(ppm) = std::env::var("VALRECORD_TESTE_SOM").ok().and_then(|p| p.parse().ok()) {
        return Some(Box::new(Ensaio { inicio, ppm, entregues: 0 }));
    }
    #[cfg(windows)]
    {
        let mut fala = String::new();
        let _ = wasapi::initialize_mta();
        let mut fonte = None;
        if let Some(id) = processo {
            match windows::Loopback::do_processo(id) {
                Ok(f) => (fonte, fala) = (Some(f), "som: só o jogo".into()),
                Err(e) => fala = format!("o Windows não separou o som do jogo ({e}). "),
            }
        }
        if fonte.is_none() {
            match windows::Loopback::do_pc() {
                Ok(f) => (fonte, fala) = (Some(f), fala + "som: tudo o que toca no PC"),
                Err(e) => fala += &format!("sem som: {e}"),
            }
        }
        if fala != *dito {
            registro::anotar(&fala);
            *dito = fala;
        }
        return fonte.map(|f| Box::new(f) as _);
    }
    #[cfg(not(windows))]
    {
        let _ = (processo, dito);
        None
    }
}

/// O microfone que o Windows usa por padrão, seja ele qual for.
pub const MICROFONE_PADRAO: &str = "padrao";

/// De qual microfone gravar a voz, e em que volume (1 = como ela chega).
pub struct Microfone {
    pub qual: String,
    pub volume: f32,
    /// Quanto do ruído tirar. Nada: a voz como ela chega.
    pub ruido: Option<Nivel>,
}

/// Um microfone de mentira para os testes: repete um arquivo f32 mono de 48 kHz.
/// `VALRECORD_TESTE_VOZ=arquivo`.
struct Gravada {
    voz: Vec<f32>,
    inicio: i64,
    entregues: i64,
}

impl Fonte for Gravada {
    fn esperar(&self) {
        std::thread::sleep(Duration::from_millis(9));
    }
    fn ler(&mut self, novas: &mut Vec<Amostra>) -> bool {
        let prontas = (relogio() - self.inicio) * TAXA / SEGUNDO / 480 * 480;
        novas.extend((self.entregues..prontas).map(|i| [self.voz[i as usize % self.voz.len()]; 2]));
        self.entregues = self.entregues.max(prontas);
        true
    }
}

fn abrir_microfone(qual: &str, ruido: Option<Nivel>, dito: &mut String) -> Option<Box<dyn Fonte>> {
    if let Some(b) = std::env::var_os("VALRECORD_TESTE_VOZ").and_then(|a| std::fs::read(a).ok()).filter(|b| b.len() >= 4) {
        let voz = b.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        return Some(limpar(Box::new(Gravada { voz, inicio: relogio(), entregues: 0 }), ruido));
    }
    #[cfg(windows)]
    {
        let _ = wasapi::initialize_mta();
        let (fonte, fala) = match windows::Loopback::do_microfone(qual) {
            Ok(f) => (Some(limpar(Box::new(f), ruido)), "microfone: gravando a voz".into()),
            Err(e) => (None, windows::motivo(&e)),
        };
        if fala != *dito {
            registro::anotar(&fala);
            *dito = fala;
        }
        fonte
    }
    #[cfg(not(windows))]
    {
        let _ = (qual, ruido, dito);
        None
    }
}

/// Os microfones ligados agora: endereço e nome.
pub fn microfones() -> Vec<(String, String)> {
    #[cfg(windows)]
    {
        // Numa thread só dela: quem chama pode já ter preparado o Windows de outro jeito.
        let lista = std::thread::spawn(|| {
            let _ = wasapi::initialize_mta();
            windows::microfones().unwrap_or_default()
        });
        lista.join().unwrap_or_default()
    }
    #[cfg(not(windows))]
    vec![]
}

/// O teste do microfone nos ajustes. Nada é guardado: só o volume mais alto de cada instante.
struct Escuta {
    qual: String,
    ruido: Option<Nivel>,
    /// Quando a tela perguntou pela última vez, o pico desde então e o que deu errado.
    visto: Mutex<(Instant, f32, Option<String>)>,
    acabou: AtomicBool,
}
static ESCUTA: Mutex<Option<Arc<Escuta>>> = Mutex::new(None);

/// O pico da voz, já sem o ruído, desde a última pergunta, de 0 a 1. O microfone fecha sozinho quando a tela
/// para de perguntar.
pub fn nivel(qual: &str, ruido: Option<Nivel>) -> Result<f32, String> {
    let e = {
        let mut atual = ESCUTA.lock().unwrap_or_else(|e| e.into_inner());
        match &*atual {
            Some(e) if e.qual == qual && e.ruido == ruido && (!e.acabou.load(SeqCst) || e.visto.lock().unwrap().2.is_some()) => e.clone(),
            _ => {
                if let Some(velha) = &*atual {
                    velha.acabou.store(true, SeqCst);
                }
                let e = Arc::new(Escuta { qual: qual.into(), ruido, visto: Mutex::new((Instant::now(), 0.0, None)), acabou: AtomicBool::new(false) });
                let nova = e.clone();
                std::thread::spawn(move || escutar(&nova));
                *atual = Some(e.clone());
                e
            }
        }
    };
    let mut v = e.visto.lock().unwrap();
    v.0 = Instant::now();
    v.2.take().map_or(Ok(std::mem::take(&mut v.1)), Err)
}

fn escutar(e: &Escuta) {
    let mut dito = String::new();
    let mut fonte = abrir_microfone(&e.qual, e.ruido, &mut dito);
    let mut novas = Vec::new();
    while let Some(f) = fonte.as_mut().filter(|_| !e.acabou.load(SeqCst) && e.visto.lock().unwrap().0.elapsed().as_secs() < 2) {
        if !f.ler(&mut novas) {
            (fonte, dito) = (None, "O microfone foi desconectado".into());
            break;
        }
        let pico = novas.drain(..).map(|a| mono(a).abs()).fold(0.0, f32::max);
        let mut v = e.visto.lock().unwrap();
        v.1 = v.1.max(pico);
        drop(v);
        f.esperar();
    }
    if fonte.is_none() {
        e.visto.lock().unwrap().2 = Some(dito);
    }
    e.acabou.store(true, SeqCst);
}

fn mono(a: Amostra) -> f32 {
    (a[0] + a[1]) / 2.0
}

/// O jogo no volume cheio mais a voz podem passar do máximo: perto dele o som é segurado aos
/// poucos, em vez de estalar.
fn segurar(x: f32) -> f32 {
    const LIVRE: f32 = 0.8;
    let a = x.abs();
    if a <= LIVRE {
        x
    } else {
        (LIVRE + (1.0 - LIVRE) * ((a - LIVRE) / (1.0 - LIVRE)).tanh()).copysign(x)
    }
}

/// A voz vai igual para os dois lados.
fn misturar(jogo: impl Iterator<Item = Amostra>, voz: impl Iterator<Item = Amostra>, volume: f32) -> Vec<Amostra> {
    jogo.zip(voz)
        .map(|(j, v)| {
            let v = mono(v) * volume;
            [segurar(j[0] + v), segurar(j[1] + v)]
        })
        .collect()
}

fn so_a_voz(v: &[Amostra], volume: f32) -> Vec<u8> {
    em_bytes(&v.iter().map(|a| [segurar(mono(*a) * volume); 2]).collect::<Vec<_>>())
}

fn em_bytes(v: &[Amostra]) -> Vec<u8> {
    v.iter().flatten().flat_map(|v| v.to_le_bytes()).collect()
}

#[derive(PartialEq)]
enum Colheita {
    /// O Windows respondeu: há de onde tirar som, ou não.
    Abriu(bool),
    /// O que chegou, e a hora em que chegou.
    Som(i64, Vec<Amostra>),
}

/// Abre a fonte e entrega o que ela traz, até ninguém mais querer.
fn colher(abrir: Ouvir, processo: Option<u32>, fim: &AtomicBool, saida: Sender<Colheita>) {
    let mut dito = String::new();
    while !fim.load(SeqCst) {
        let fonte = abrir(processo, &mut dito);
        if saida.send(Colheita::Abriu(fonte.is_some())).is_err() {
            return;
        }
        if let Some(mut f) = fonte {
            let mut novas = Vec::new();
            while !fim.load(SeqCst) && f.ler(&mut novas) {
                if !novas.is_empty() && saida.send(Colheita::Som(f.hora(), std::mem::take(&mut novas))).is_err() {
                    return;
                }
                f.esperar();
            }
        }
        // Sem fone, ou ele acabou de sair: tenta de novo daqui a pouco.
        for _ in 0..20 {
            if fim.load(SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Como abrir uma fonte de som. Diz também o que anotou por último.
type Ouvir = Arc<dyn Fn(Option<u32>, &mut String) -> Option<Box<dyn Fonte>> + Send + Sync>;

/// Um som (o do jogo ou o da voz) e a linha do tempo dele.
///
/// O Windows é ouvido noutra thread: se ele travar, a gravação segue em silêncio, e não
/// parada à espera do som.
struct Trilha {
    abrir: Ouvir,
    processo: Option<u32>,
    fim: Arc<AtomicBool>,
    linha: Linha,
    chegadas: Receiver<Colheita>,
    pediu: Instant,
    respondeu: bool,
    aberta: bool,
}

impl Trilha {
    fn nova(abrir: Ouvir, inicio: i64, processo: Option<u32>, fim: Arc<AtomicBool>) -> Self {
        let chegadas = Self::colheita(&abrir, processo, &fim);
        Self { abrir, processo, fim, linha: Linha::nova(inicio), chegadas, pediu: Instant::now(), respondeu: false, aberta: false }
    }
    fn colheita(abrir: &Ouvir, processo: Option<u32>, fim: &Arc<AtomicBool>) -> Receiver<Colheita> {
        let (tx, rx) = channel();
        let (abrir, fim) = (abrir.clone(), fim.clone());
        std::thread::spawn(move || colher(abrir, processo, &fim, tx));
        rx
    }

    /// O próximo pedaço da linha do tempo, esperando até `espera` por som novo.
    fn ouvir(&mut self, espera: Duration) -> Vec<Amostra> {
        let mut bloco = Vec::new();
        let primeira = self.chegadas.recv_timeout(espera);
        if primeira == Err(RecvTimeoutError::Disconnected) {
            // Um erro interno derrubou quem colhia: põe outro no lugar.
            std::thread::sleep(Duration::from_millis(20));
            self.aberta = false;
            if self.pediu.elapsed().as_secs() >= 2 {
                self.chegadas = Self::colheita(&self.abrir, self.processo, &self.fim);
                (self.pediu, self.respondeu) = (Instant::now(), false);
                return bloco;
            }
        }
        for c in primeira.into_iter().chain(self.chegadas.try_iter()) {
            match c {
                Colheita::Abriu(sim) => (self.respondeu, self.aberta) = (true, sim),
                Colheita::Som(agora, novas) => bloco.extend(self.linha.receber(agora, &novas)),
            }
        }
        if !self.respondeu && self.processo.is_some() && self.pediu.elapsed().as_secs() >= 3 {
            registro::anotar("o Windows não respondeu ao pedido do som do jogo");
            self.chegadas = Self::colheita(&self.abrir, None, &self.fim);
            (self.pediu, self.respondeu) = (Instant::now(), true);
        }
        bloco.extend(self.linha.completar(relogio(), if self.aberta { ESPERA } else { 0 }));
        bloco
    }

    fn anotar(&self, nome: &str) {
        registro::anotar(&format!("{nome}: {} buracos, maior acerto {:.1} ms", self.linha.buracos, self.linha.maior_acerto as f64 * 1000.0 / TAXA as f64));
    }
}

/// A voz que entra junto com o som do jogo.
struct Voz {
    abrir: Ouvir,
    volume: f32,
}

/// O que espera para ser escrito. Com o jogo minimizado o ffmpeg para de ler: a fila guarda uns
/// segundos, e quem colhe o som nunca fica preso.
struct Fila {
    entrada: Sender<Vec<u8>>,
    esperando: Arc<AtomicUsize>,
}

impl Fila {
    const MAXIMO: usize = 400;

    fn nova(mut destino: Box<dyn Write + Send>) -> Self {
        let (entrada, saida) = channel::<Vec<u8>>();
        let esperando = Arc::new(AtomicUsize::new(0));
        let e = esperando.clone();
        std::thread::spawn(move || {
            while let Ok(b) = saida.recv() {
                if destino.write_all(&b).is_err() {
                    break;
                }
                e.fetch_sub(1, SeqCst);
            }
            drop(saida);
            e.store(0, SeqCst); // ninguém mais lê: não segura as outras filas
        });
        Self { entrada, esperando }
    }
    fn cheia(&self) -> bool {
        self.esperando.load(SeqCst) >= Self::MAXIMO
    }
    /// Falso se ninguém mais lê.
    fn por(&self, v: Vec<u8>) -> bool {
        self.esperando.fetch_add(1, SeqCst);
        self.entrada.send(v).is_ok()
    }
}

/// O jogo e a voz, cada um no seu cano, além da mistura.
pub struct Separados {
    pub jogo: Cano,
    pub voz: Cano,
}

/// Um cano com nome, por onde o ffmpeg lê um segundo som. A entrada normal dele é uma só.
#[cfg(windows)]
pub struct Cano {
    pub nome: String,
    f: std::fs::File,
    ligado: bool,
}
#[cfg(windows)]
impl Cano {
    pub fn novo(qual: &str) -> std::io::Result<Self> {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_OUTBOUND};
        use windows_sys::Win32::System::Pipes::*;
        static VEZ: AtomicUsize = AtomicUsize::new(0);
        let nome = format!(r"\\.\pipe\valrecord-{}-{}-{qual}", std::process::id(), VEZ.fetch_add(1, SeqCst));
        let w: Vec<u16> = nome.encode_utf16().chain([0]).collect();
        unsafe {
            let modo = PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
            let h = CreateNamedPipeW(w.as_ptr(), PIPE_ACCESS_OUTBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE, modo, 1, 1 << 16, 0, 0, std::ptr::null());
            if h == INVALID_HANDLE_VALUE {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self { nome, f: std::fs::File::from_raw_handle(h), ligado: false })
        }
    }
}
#[cfg(windows)]
impl Write for Cano {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if !self.ligado {
            use std::os::windows::io::AsRawHandle;
            // Espera o ffmpeg abrir a outra ponta. Falha se ele já abriu, e aí está tudo certo.
            unsafe { windows_sys::Win32::System::Pipes::ConnectNamedPipe(self.f.as_raw_handle(), std::ptr::null_mut()) };
            self.ligado = true;
        }
        self.f.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
#[cfg(not(windows))]
pub struct Cano {
    pub nome: String,
}
#[cfg(not(windows))]
impl Cano {
    pub fn novo(_: &str) -> std::io::Result<Self> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}
#[cfg(not(windows))]
impl Write for Cano {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Grava o som e o escreve na entrada do ffmpeg.
pub struct Som {
    parar: Arc<AtomicBool>,
    linha: Option<JoinHandle<()>>,
    /// Canos que o ffmpeg pode nunca ter aberto.
    canos: Vec<String>,
}

impl Som {
    /// `processo`: de quem gravar o som. Sem ele, grava tudo o que toca no PC.
    /// `microfone`: a voz que entra junto, se houver.
    /// `separados`: por onde vão também o jogo e a voz sozinhos. Só com microfone.
    pub fn gravar(inicio: i64, processo: Option<u32>, microfone: Option<Microfone>, destino: impl Write + Send + 'static, separados: Option<Separados>) -> Self {
        let voz = microfone.map(|m| Voz { abrir: Arc::new(move |_, dito: &mut String| abrir_microfone(&m.qual, m.ruido, dito)), volume: m.volume });
        let canos = separados.iter().flat_map(|s| [s.jogo.nome.clone(), s.voz.nome.clone()]).collect();
        let extras = separados.map(|s| [Box::new(s.jogo) as _, Box::new(s.voz) as _]);
        let mut som = Self::gravar_de(abrir, inicio, processo, voz, destino, extras);
        som.canos = canos;
        som
    }
    fn gravar_de(
        abrir: Abrir,
        inicio: i64,
        processo: Option<u32>,
        voz: Option<Voz>,
        destino: impl Write + Send + 'static,
        extras: Option<[Box<dyn Write + Send>; 2]>,
    ) -> Self {
        // Uma fila e uma thread para cada: o ffmpeg pode adiantar um som e deixar o outro
        // esperando, e quem escrevesse nos dois ficaria preso.
        let principal = Fila::nova(Box::new(destino));
        let extras = extras.map(|e| e.map(Fila::nova));
        let parar = Arc::new(AtomicBool::new(false));
        let fim = parar.clone();
        let linha = std::thread::spawn(move || {
            let mut jogo = Trilha::nova(Arc::new(move |p, dito: &mut String| abrir(inicio, p, dito)), inicio, processo, fim.clone());
            let mut voz = voz.map(|v| (Trilha::nova(v.abrir, inicio, None, fim.clone()), v.volume));
            // O que uma trilha já trouxe e a outra ainda não: as duas andam juntas.
            let (mut do_jogo, mut da_voz) = (Vec::new(), Vec::new());
            while !fim.load(SeqCst) {
                let mut bloco = jogo.ouvir(Duration::from_millis(20));
                let mut sozinhos = None;
                if let Some((t, volume)) = &mut voz {
                    do_jogo.append(&mut bloco);
                    da_voz.extend(t.ouvir(Duration::ZERO));
                    let n = do_jogo.len().min(da_voz.len());
                    sozinhos = extras.as_ref().map(|_| [em_bytes(&do_jogo[..n]), so_a_voz(&da_voz[..n], *volume)]);
                    bloco = misturar(do_jogo.drain(..n), da_voz.drain(..n), *volume);
                }
                if bloco.is_empty() {
                    continue;
                }
                // Ou o bloco entra em todas, ou em nenhuma: as faixas nunca se desencontram.
                if principal.cheia() || extras.iter().flatten().any(Fila::cheia) {
                    jogo.linha.desfazer(bloco.len() + do_jogo.len());
                    do_jogo.clear();
                    if let Some((t, _)) = &mut voz {
                        t.linha.desfazer(bloco.len() + da_voz.len());
                        da_voz.clear();
                    }
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                for (f, b) in extras.iter().flatten().zip(sozinhos.into_iter().flatten()) {
                    f.por(b);
                }
                if !principal.por(em_bytes(&bloco)) {
                    break;
                }
            }
            // O fim do som do jogo não se perde por causa de uma voz que ainda não chegou.
            if let Some((_, volume)) = voz.as_ref().filter(|_| !do_jogo.is_empty()) {
                da_voz.resize(do_jogo.len(), [0.0; 2]);
                if let Some([j, v]) = &extras {
                    j.por(em_bytes(&do_jogo));
                    v.por(so_a_voz(&da_voz, *volume));
                }
                principal.por(em_bytes(&misturar(do_jogo.into_iter(), da_voz.into_iter(), *volume)));
            }
            jogo.anotar("som");
            if let Some((t, _)) = voz {
                t.anotar("microfone");
            }
        });
        Self { parar, linha: Some(linha), canos: vec![] }
    }

    /// Fecha a entrada do ffmpeg, o que encerra a gravação de forma limpa.
    pub fn parar(mut self) {
        self.parar.store(true, SeqCst);
        let _ = self.linha.take().map(JoinHandle::join);
        self.soltar();
    }
    /// Se o ffmpeg caiu antes de abrir um cano, a thread dele ainda espera: abre no lugar dele.
    fn soltar(&mut self) {
        for c in self.canos.drain(..) {
            let _ = std::fs::File::open(c);
        }
    }
}

impl Drop for Som {
    fn drop(&mut self) {
        self.parar.store(true, SeqCst);
        self.soltar();
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    /// Cada amostra leva a hora em que foi tocada, e assim dá para ver onde ela caiu.
    fn tocadas(de: i64, ate: i64, ritmo: f64) -> Vec<Amostra> {
        (de..ate).map(|i| [(i as f64 / ritmo) as f32, 0.0]).collect()
    }
    /// Maior distância, em ms, entre a hora de cada amostra e o lugar dela na gravação.
    fn pior(v: &[Amostra], depois_s: usize) -> f64 {
        let t = |i: usize| i as f64 / TAXA as f64;
        v.iter().enumerate().skip(depois_s * TAXA as usize).filter(|(_, a)| a[0] > 0.0).map(|(i, a)| (t(i) - a[0] as f64).abs() * 1000.0).fold(0.0, f64::max)
    }
    /// Simula uma gravação: pacotes de 10 ms, relógio da placa desviado e entregas atrasadas.
    fn simular(segundos: i64, ppm: f64, atraso: impl Fn(i64) -> i64) -> (Vec<Amostra>, Linha) {
        let ritmo = TAXA as f64 * (1.0 + ppm / 1e6);
        let (mut l, mut out, mut lidas, mut agora) = (Linha::nova(0), Vec::new(), 0, 0);
        for volta in 0.. {
            // Acorda no próximo pacote, mais o atraso daquela volta (em ms).
            agora = ((lidas + 480) as f64 / ritmo * SEGUNDO as f64) as i64 + 1 + atraso(volta) * SEGUNDO / 1000;
            if agora > segundos * SEGUNDO {
                break;
            }
            let prontas = (agora as f64 / SEGUNDO as f64 * ritmo) as i64 / 480 * 480;
            out.extend(l.receber(agora, &tocadas(lidas, prontas, ritmo)));
            out.extend(l.completar(agora, ESPERA));
            lidas = prontas;
        }
        let _ = agora;
        (out, l)
    }

    #[test]
    fn o_som_fica_no_lugar_mesmo_com_trancos_e_relogio_desviado() {
        for ppm in [-300.0, -40.0, 0.0, 40.0, 300.0] {
            let (v, l) = simular(120, ppm, |n| [9, 1, 0, 3, 0, 18, 0, 7, 2, 60][(n * 7 % 10) as usize]);
            assert!(pior(&v, 0) < 11.0 && pior(&v, 7) < 5.0, "{ppm} ppm: {:.2} e {:.2} ms", pior(&v, 0), pior(&v, 7));
            assert_eq!(l.buracos, 0);
        }
    }

    #[test]
    fn um_silencio_no_meio_nao_tira_nada_do_lugar() {
        let mut l = Linha::nova(0);
        let mut v = Vec::new();
        for p in 0..3000i64 {
            let agora = (p + 1) * SEGUNDO / 100;
            // Entre 7 e 19 segundos o Windows não entrega nada.
            let novas = if (700..1903).contains(&p) { vec![] } else { tocadas(p * 480, (p + 1) * 480, TAXA as f64) };
            v.extend(l.receber(agora, &novas));
            v.extend(l.completar(agora, ESPERA));
        }
        assert!(pior(&v, 0) < 0.1, "{:.2} ms", pior(&v, 0));
        assert!((v.len() as i64 - 30 * TAXA).abs() <= ESPERA);
        assert_eq!(l.buracos, 1);
    }

    #[test]
    fn sem_som_nenhum_a_gravacao_segue_em_silencio() {
        let mut l = Linha::nova(0);
        let total: usize = (1..=1000).map(|p| l.completar(p * SEGUNDO / 100, ESPERA).len()).sum();
        assert_eq!(total as i64, 10 * TAXA - ESPERA);
        // Um buraco enorme (o PC dormiu) se fecha em pedaços pequenos.
        assert_eq!(l.completar(600 * SEGUNDO, ESPERA).len() as i64, SILENCIO);
    }

    #[test]
    fn fila_cheia_vira_silencio_e_o_resto_continua_na_hora() {
        let (mut l, mut v) = (Linha::nova(0), Vec::new());
        for p in 0..2000i64 {
            let agora = (p + 1) * SEGUNDO / 100;
            let mut b = l.receber(agora, &tocadas(p * 480, (p + 1) * 480, TAXA as f64));
            b.extend(l.completar(agora, ESPERA));
            if (500..900).contains(&p) {
                l.desfazer(b.len());
            } else {
                v.extend(b);
            }
        }
        assert!(pior(&v, 0) < 0.1, "{:.2} ms", pior(&v, 0));
    }

    #[test]
    fn um_microfone_que_abre_tarde_ja_entra_na_hora() {
        // O silêncio foi até 1 s; o som chega em pacotes de 10 ms com 30 ms de atraso certo.
        let (mut l, mut v) = (Linha::nova(0), Vec::new());
        v.extend(l.completar(SEGUNDO / 2, 0));
        v.extend(l.completar(SEGUNDO, 0));
        for p in 97..1000i64 {
            v.extend(l.receber((p + 1) * SEGUNDO / 100, &tocadas(p * 480, (p + 1) * 480, TAXA as f64)));
        }
        assert!(pior(&v, 0) < 0.1, "{:.2} ms", pior(&v, 0));
    }

    #[test]
    fn um_atraso_que_ja_virou_silencio_nao_empurra_o_que_vem_depois() {
        let (mut l, mut v) = (Linha::nova(0), Vec::new());
        for p in 0..1000i64 {
            let agora = (p + 1) * SEGUNDO / 100;
            // O som de 3,0 a 3,4 s só chega em 3,4 s, quando parte dele já virou silêncio.
            let de = match p {
                300..339 => continue_em_silencio(&mut l, &mut v, agora),
                339 => 300,
                _ => p,
            };
            if de >= 0 {
                v.extend(l.receber(agora, &tocadas(de * 480, (p + 1) * 480, TAXA as f64)));
                v.extend(l.completar(agora, ESPERA));
            }
        }
        assert!(pior(&v, 0) < 0.1, "{:.2} ms", pior(&v, 0));
        assert!((v.len() as i64 - 10 * TAXA).abs() < 480);
    }
    /// Uma fonte contínua de amostras de valor 1.
    struct Um(i64);
    impl Fonte for Um {
        fn esperar(&self) {
            std::thread::sleep(Duration::from_millis(10));
        }
        fn ler(&mut self, novas: &mut Vec<Amostra>) -> bool {
            let ate = relogio() * TAXA / SEGUNDO;
            novas.resize((ate - self.0) as usize, [1.0; 2]);
            self.0 = ate;
            true
        }
    }
    #[derive(Clone, Default)]
    struct Saida(Arc<std::sync::Mutex<Vec<u8>>>);
    impl Write for Saida {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    /// Segundos gravados, e quantos deles com som.
    fn gravado(abrir: Abrir, segundos: u64) -> (f64, f64) {
        gravado_com(abrir, None, 1.0, segundos)
    }
    /// `valor`: o que conta como som.
    fn gravado_com(abrir: Abrir, voz: Option<Voz>, valor: f32, segundos: u64) -> (f64, f64) {
        let s = Saida::default();
        let som = Som::gravar_de(abrir, relogio(), Some(7), voz, s.clone(), None);
        std::thread::sleep(Duration::from_secs(segundos));
        som.parar();
        std::thread::sleep(Duration::from_millis(100));
        let v = s.0.lock().unwrap();
        let com = v.chunks_exact(8).filter(|a| a[..4] == valor.to_le_bytes() && a[4..] == a[..4]).count();
        (v.len() as f64 / 8.0 / TAXA as f64, com as f64 / TAXA as f64)
    }

    #[test]
    fn se_o_windows_travar_a_gravacao_continua_e_o_som_do_pc_assume() {
        let (total, com) = gravado(
            |_, processo, _| {
                if processo.is_some() {
                    std::thread::sleep(Duration::from_secs(3600));
                }
                Some(Box::new(Um(relogio() * TAXA / SEGUNDO)))
            },
            5,
        );
        assert!((total - 5.0).abs() < 0.4 && (1.5..2.1).contains(&com), "{total:.2} s, {com:.2} com som");
    }

    #[test]
    fn se_quem_colhe_o_som_cair_outro_assume() {
        static VEZES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let (total, com) = gravado(
            |_, _, _| {
                assert!(VEZES.fetch_add(1, SeqCst) > 0, "queda de propósito, só na primeira vez");
                Some(Box::new(Um(relogio() * TAXA / SEGUNDO)))
            },
            4,
        );
        assert!((total - 4.0).abs() < 0.4 && (1.5..2.1).contains(&com), "{total:.2} s, {com:.2} com som");
    }

    fn um() -> Option<Box<dyn Fonte>> {
        Some(Box::new(Um(relogio() * TAXA / SEGUNDO)))
    }

    #[test]
    fn a_voz_entra_mesmo_com_o_jogo_calado() {
        let voz = Voz { abrir: Arc::new(|_, _| um()), volume: 0.5 };
        let (total, com) = gravado_com(|_, _, _| None, Some(voz), 0.5, 3);
        assert!((total - 3.0).abs() < 0.4 && com > 2.4, "{total:.2} s, {com:.2} com voz");
    }

    #[test]
    fn sem_microfone_o_som_do_jogo_segue_inteiro() {
        let voz = Voz { abrir: Arc::new(|_, _| None), volume: 1.0 };
        let (total, com) = gravado_com(|_, _, _| um(), Some(voz), segurar(1.0), 3);
        assert!((total - 3.0).abs() < 0.4 && com > 2.4, "{total:.2} s, {com:.2} com o jogo");
    }

    /// A mesma fala gravada duas vezes ao mesmo tempo, com e sem o supressor.
    #[test]
    fn a_voz_limpa_fica_na_mesma_hora_da_crua() {
        let gravada = |ruido: Option<Nivel>| {
            let s = Saida::default();
            let inicio = relogio();
            let voz = Voz { abrir: Arc::new(move |_, _: &mut String| Some(limpar(Box::new(Gravada { voz: crate::ruido::testes::fala(), inicio, entregues: 0 }), ruido))), volume: 1.0 };
            let som = Som::gravar_de(|_, _, _| None, inicio, None, Some(voz), s.clone(), None);
            std::thread::sleep(Duration::from_secs(6));
            som.parar();
            std::thread::sleep(Duration::from_millis(100));
            let v = s.0.lock().unwrap();
            v.chunks_exact(8).map(|a| f32::from_le_bytes([a[0], a[1], a[2], a[3]])).collect::<Vec<_>>()
        };
        let (crua, limpa) = std::thread::scope(|t| {
            let a = t.spawn(|| gravada(None));
            let limpa = gravada(Some(Nivel::Normal));
            (a.join().unwrap(), limpa)
        });
        let fala = crate::ruido::testes::fala();
        let onde = |v: &[f32]| {
            let soma = |d: i64| (72_000..230_000i64).step_by(7).map(|i| fala[i as usize] * v[(i + d) as usize]).sum::<f32>();
            (-2400..2400i64).step_by(4).max_by(|a, b| soma(*a).total_cmp(&soma(*b))).unwrap() as f64 / 48.0
        };
        let (a, b) = (onde(&crua), onde(&limpa));
        println!("crua {a:.1} ms, limpa {b:.1} ms da hora certa");
        assert!(a.abs() < 12.0 && b.abs() < 12.0 && (a - b).abs() < 12.0);
        assert!(crua.len().abs_diff(limpa.len()) < 48_000 / 4);
    }

    #[test]
    fn a_mistura_soma_no_lugar_certo_e_nunca_estala() {
        let v = misturar([[0.25, -0.25], [1.0, -1.0]].into_iter(), [[0.5, 0.0], [2.0, 2.0]].into_iter(), 1.0);
        assert_eq!(v[0], [0.5, 0.0]);
        assert!(v.iter().flatten().all(|x| x.abs() <= 1.0) && v[1][0] > 0.99 && v[1][1] > 0.8);
    }

    /// O ffmpeg de verdade lendo a mistura, o jogo e a voz ao mesmo tempo, por três canos.
    #[cfg(windows)]
    #[test]
    fn jogo_e_voz_chegam_cada_um_no_seu_cano() {
        struct Tom(f32, i64, i64);
        impl Fonte for Tom {
            fn esperar(&self) {
                std::thread::sleep(Duration::from_millis(9));
            }
            fn ler(&mut self, novas: &mut Vec<Amostra>) -> bool {
                let prontas = (relogio() - self.1) * TAXA / SEGUNDO;
                novas.extend((self.2..prontas).map(|i| [(i as f32 / TAXA as f32 * self.0 * std::f32::consts::TAU).sin() * 0.3; 2]));
                self.2 = self.2.max(prontas);
                true
            }
        }
        // Na mesma pasta de sempre: o ffmpeg precisa achar os canos pelo nome.
        let s = Separados { jogo: Cano::novo("jogo").unwrap(), voz: Cano::novo("voz").unwrap() };
        let mut c = crate::ff::comando("ffmpeg", false);
        c.args(["-v", "error"]);
        for e in ["pipe:0", &s.jogo.nome, &s.voz.nome] {
            c.args(["-thread_queue_size", "2048", "-f", "f32le", "-ar", "48000", "-ac", "2", "-i", e]);
        }
        let destino = std::env::temp_dir().join("valrecord-teste-canos.mkv");
        c.args(["-map", "0:a", "-map", "1:a", "-map", "2:a", "-c:a", "pcm_f32le", "-y"]).arg(&destino);
        let mut p = c.stdin(std::process::Stdio::piped()).spawn().unwrap();
        let voz = Voz { abrir: Arc::new(|_, _: &mut String| Some(Box::new(Tom(880.0, relogio(), 0)) as _)), volume: 0.5 };
        let abrir: Abrir = |_, _, _| Some(Box::new(Tom(220.0, relogio(), 0)));
        let som = Som::gravar_de(abrir, relogio(), None, Some(voz), p.stdin.take().unwrap(), Some([Box::new(s.jogo), Box::new(s.voz)]));
        std::thread::sleep(Duration::from_secs(4));
        som.parar();
        assert!(p.wait().unwrap().success());
        let faixa = |i: usize| -> Vec<f32> {
            let o = crate::ff::comando("ffmpeg", false).args(["-v", "error", "-i"]).arg(&destino).args(["-map", &format!("0:a:{i}"), "-f", "f32le", "-"]).output().unwrap();
            o.stdout.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect()
        };
        let (junto, jogo, voz) = (faixa(0), faixa(1), faixa(2));
        println!("{} {} {}", junto.len(), jogo.len(), voz.len());
        assert!(junto.len() > 3 * 96000 && junto.len() == jogo.len() && jogo.len() == voz.len());
        assert!(junto.iter().zip(jogo.iter().zip(&voz)).all(|(m, (j, v))| (m - segurar(j + v)).abs() < 1e-4), "as faixas se desencontraram");
        assert!(jogo.iter().any(|x| x.abs() > 0.25) && voz.iter().any(|x| x.abs() > 0.1));
        std::fs::remove_file(destino).unwrap();
    }

    /// Um ffmpeg que cai antes de abrir os canos não deixa nada preso.
    #[cfg(windows)]
    #[test]
    fn canos_que_ninguem_abriu_se_soltam() {
        let s = Separados { jogo: Cano::novo("jogo").unwrap(), voz: Cano::novo("voz").unwrap() };
        let nomes = [s.jogo.nome.clone(), s.voz.nome.clone()];
        let mic = Microfone { qual: "nenhum microfone tem este nome".into(), volume: 1.0, ruido: None };
        let som = Som::gravar(relogio(), None, Some(mic), std::io::sink(), Some(s));
        std::thread::sleep(Duration::from_millis(400));
        som.parar();
        std::thread::sleep(Duration::from_millis(400));
        for n in nomes {
            assert!(std::fs::File::open(&n).is_err(), "{n} ainda existe");
        }
    }

    /// Ouve um microfone de verdade: `VALRECORD_MICROFONE=padrao cargo test microfone_real -- --nocapture`.
    #[test]
    fn microfone_real() {
        let Ok(qual) = std::env::var("VALRECORD_MICROFONE") else { return };
        let ruido = std::env::var("VALRECORD_RUIDO").ok().and_then(|n| Nivel::de(&n));
        let s = Saida::default();
        let voz = Voz { abrir: Arc::new(move |_, dito: &mut String| abrir_microfone(&qual, ruido, dito)), volume: 1.0 };
        let som = Som::gravar_de(|_, _, _| None, relogio(), None, Some(voz), s.clone(), None);
        std::thread::sleep(Duration::from_secs(12));
        som.parar();
        std::thread::sleep(Duration::from_millis(100));
        let v: Vec<f32> = s.0.lock().unwrap().chunks_exact(8).map(|a| f32::from_le_bytes([a[0], a[1], a[2], a[3]])).collect();
        for (i, p) in v.chunks(TAXA as usize).enumerate() {
            let zeros = p.iter().filter(|x| **x == 0.0).count();
            let rms = (p.iter().map(|x| x * x).sum::<f32>() / p.len() as f32).sqrt();
            println!("{i:2} s: {:.0} dB, {:.0}% em silêncio total", 20.0 * (rms + 1e-9).log10(), 100.0 * zeros as f32 / p.len() as f32);
        }
        assert!(v.iter().any(|x| *x != 0.0), "nada chegou do microfone");
    }

    fn continue_em_silencio(l: &mut Linha, v: &mut Vec<Amostra>, agora: i64) -> i64 {
        v.extend(l.completar(agora, ESPERA));
        -1
    }
}
