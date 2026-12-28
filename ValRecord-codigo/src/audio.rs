//! Som da partida em f32 estéreo 48 kHz, com cada amostra na hora em que saiu do jogo.
//!
//! O Windows entrega só o que o processo do jogo toca, no volume cheio, sem o resto do
//! PC. Se ele não aceitar, vale tudo o que sai pela placa de som.
use crate::registro;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{channel, sync_channel, RecvTimeoutError, Sender, TrySendError};
use std::sync::Arc;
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
        if fora.abs() <= BURACO && !(self.solta && fora > 0) {
            if self.acerto == 0 {
                self.medir(fora, n);
            }
            self.encaixar(novas, &mut saida);
        } else {
            self.buracos += !self.solta as u32;
            (self.menor, self.vistas, self.periodo, self.acerto) = (i64::MAX, 0, PRIMEIRA_CONFERENCIA, 0);
            saida.resize(fora.clamp(0, SILENCIO) as usize, [0.0; 2]);
            self.solta = fora > SILENCIO; // o resto do buraco fica para as próximas voltas
            if !self.solta {
                saida.extend(&novas[(-fora).clamp(0, n) as usize..]);
            }
        }
        self.solta &= fora > 0;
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

#[derive(PartialEq)]
enum Colheita {
    /// O Windows respondeu: há de onde tirar som, ou não.
    Abriu(bool),
    /// O que chegou, e a hora em que chegou.
    Som(i64, Vec<Amostra>),
}

/// Abre a fonte e entrega o que ela traz, até ninguém mais querer.
fn colher(abrir: Abrir, inicio: i64, processo: Option<u32>, fim: &AtomicBool, saida: Sender<Colheita>) {
    let mut dito = String::new();
    while !fim.load(SeqCst) {
        let fonte = abrir(inicio, processo, &mut dito);
        if saida.send(Colheita::Abriu(fonte.is_some())).is_err() {
            return;
        }
        if let Some(mut f) = fonte {
            let mut novas = Vec::new();
            while !fim.load(SeqCst) && f.ler(&mut novas) {
                if !novas.is_empty() && saida.send(Colheita::Som(relogio(), std::mem::take(&mut novas))).is_err() {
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

/// Grava o som e o escreve na entrada do ffmpeg.
pub struct Som {
    parar: Arc<AtomicBool>,
    linha: Option<JoinHandle<()>>,
}

impl Som {
    /// `processo`: de quem gravar o som. Sem ele, grava tudo o que toca no PC.
    pub fn gravar(inicio: i64, processo: Option<u32>, destino: impl Write + Send + 'static) -> Self {
        Self::gravar_de(abrir, inicio, processo, destino)
    }
    fn gravar_de(abrir: Abrir, inicio: i64, processo: Option<u32>, mut destino: impl Write + Send + 'static) -> Self {
        // Com o jogo minimizado o ffmpeg para de ler. A fila guarda uns segundos, e quem
        // colhe o som nunca fica preso.
        let (tx, rx) = sync_channel::<Vec<u8>>(400);
        std::thread::spawn(move || {
            while let Ok(b) = rx.recv() {
                if destino.write_all(&b).is_err() {
                    break;
                }
            }
        });
        let parar = Arc::new(AtomicBool::new(false));
        let fim = parar.clone();
        // O Windows é ouvido noutra thread: se ele travar, a gravação segue em silêncio, e
        // não parada à espera do som.
        let colheita = move |processo| {
            let (tx, rx) = channel();
            let fim = fim.clone();
            std::thread::spawn(move || colher(abrir, inicio, processo, &fim, tx));
            rx
        };
        let fim = parar.clone();
        let linha = std::thread::spawn(move || {
            let mut linha = Linha::nova(inicio);
            let mut chegadas = colheita(processo);
            let mut pediu = Instant::now();
            let (mut respondeu, mut aberta) = (false, false);
            while !fim.load(SeqCst) {
                let mut bloco = Vec::new();
                let primeira = chegadas.recv_timeout(Duration::from_millis(20));
                if primeira == Err(RecvTimeoutError::Disconnected) {
                    // Um erro interno derrubou quem colhia: põe outro no lugar.
                    std::thread::sleep(Duration::from_millis(20));
                    aberta = false;
                    if pediu.elapsed().as_secs() >= 2 {
                        chegadas = colheita(processo);
                        (pediu, respondeu) = (Instant::now(), false);
                        continue;
                    }
                }
                for c in primeira.into_iter().chain(chegadas.try_iter()) {
                    match c {
                        Colheita::Abriu(sim) => (respondeu, aberta) = (true, sim),
                        Colheita::Som(agora, novas) => bloco.extend(linha.receber(agora, &novas)),
                    }
                }
                if !respondeu && processo.is_some() && pediu.elapsed().as_secs() >= 3 {
                    registro::anotar("o Windows não respondeu ao pedido do som do jogo");
                    chegadas = colheita(None);
                    (pediu, respondeu) = (Instant::now(), true);
                }
                bloco.extend(linha.completar(relogio(), if aberta { ESPERA } else { 0 }));
                if bloco.is_empty() {
                    continue;
                }
                match tx.try_send(bloco.iter().flatten().flat_map(|v| v.to_le_bytes()).collect()) {
                    Ok(()) => {}
                    Err(TrySendError::Full(_)) => {
                        linha.desfazer(bloco.len());
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    Err(TrySendError::Disconnected(_)) => break,
                }
            }
            registro::anotar(&format!("som: {} buracos, maior acerto {:.1} ms", linha.buracos, linha.maior_acerto as f64 * 1000.0 / TAXA as f64));
        });
        Self { parar, linha: Some(linha) }
    }

    /// Fecha a entrada do ffmpeg, o que encerra a gravação de forma limpa.
    pub fn parar(mut self) {
        self.parar.store(true, SeqCst);
        let _ = self.linha.take().map(JoinHandle::join);
    }
}

impl Drop for Som {
    fn drop(&mut self) {
        self.parar.store(true, SeqCst);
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
        let s = Saida::default();
        let som = Som::gravar_de(abrir, relogio(), Some(7), s.clone());
        std::thread::sleep(Duration::from_secs(segundos));
        som.parar();
        std::thread::sleep(Duration::from_millis(100));
        let v = s.0.lock().unwrap();
        let com = v.chunks_exact(8).filter(|a| a[..4] == 1.0f32.to_le_bytes()).count();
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

    fn continue_em_silencio(l: &mut Linha, v: &mut Vec<Amostra>, agora: i64) -> i64 {
        v.extend(l.completar(agora, ESPERA));
        -1
    }
}
