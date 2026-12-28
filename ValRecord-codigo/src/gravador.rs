//! Grava a partida. A imagem vai da captura do Windows direto ao encoder da GPU, já
//! com a cor do monitor. O vídeo codificado chega aqui em pedaços de 1 segundo:
//! o olho procura as kills neles e o montador escreve o vídeo de destaques.
use crate::app::{App, Gravacao};
use crate::detector::Tipo;
use crate::montador::Montador;
use crate::mp4::{Cabecalho, Fragmento, Leitor};
use crate::olho::{Olho, Visto};
use crate::partida::Diario;
use crate::ruido::Nivel;
use crate::tela::{Medida, Plano};
use crate::{audio, cor, ff, janela, registro};
use anyhow::{bail, Context, Result};
use std::io::BufReader;
use std::process::{Child, ChildStdout, Stdio};
use std::sync::atomic::Ordering::SeqCst;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Encoder {
    Nvidia,
    Amd,
    Intel,
    /// Só nos testes automáticos (variável VALRECORD_TESTE).
    Teste,
}

impl Encoder {
    pub fn nome(self) -> &'static str {
        match self {
            Self::Nvidia => "NVIDIA NVENC",
            Self::Amd => "AMD AMF",
            Self::Intel => "Intel QuickSync",
            Self::Teste => "teste",
        }
    }
    pub fn args(self) -> &'static [&'static str] {
        match self {
            // p3 sem B-frames nem lookahead: usa só o chip NVENC, não os núcleos 3D.
            Self::Nvidia => {
                &["-c:v", "h264_nvenc", "-preset", "p3", "-tune", "hq", "-profile:v", "high", "-rc", "vbr", "-multipass", "disabled", "-bf", "0"]
            }
            Self::Amd => &["-c:v", "h264_amf", "-quality", "speed", "-rc", "vbr_peak"],
            Self::Intel => &["-c:v", "h264_qsv", "-preset", "veryfast", "-bf", "0"],
            Self::Teste => &["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-sc_threshold", "0"],
        }
    }
    pub const NO_PROCESSADOR: &'static [&'static str] = &["-c:v", "libx264", "-preset", "veryfast", "-profile:v", "high"];
    /// Testa de verdade cada encoder. Nunca cai para CPU: isso derrubaria o FPS.
    pub fn detectar() -> Option<Self> {
        if std::env::var_os("VALRECORD_TESTE").is_some() {
            return Some(Self::Teste);
        }
        [Self::Nvidia, Self::Amd, Self::Intel].into_iter().find(|e| {
            ff::comando("ffmpeg", false)
                .args(["-v", "error", "-f", "lavfi", "-i", "color=black:s=1280x720:r=60", "-frames:v", "5"])
                .args(e.args())
                .args(["-f", "null", "-"])
                .stdin(Stdio::null())
                .output()
                .is_ok_and(|o| o.status.success())
        })
    }
}

/// Jeitos de capturar, do melhor para o mais compatível.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Captura {
    /// A janela do jogo, com a cor do monitor já convertida para o padrão de vídeo (BT.709).
    Janela,
    /// Igual, mas a conversão fica com o encoder, que só sabe fazer a do padrão antigo.
    JanelaRgb,
    /// O monitor inteiro, para quando a captura de janela não funciona.
    Monitor,
}

/// O começo da gravação, em todos os relógios que ela usa.
#[derive(Clone, Copy)]
struct Inicio {
    instante: Instant,
    /// Relógio do Windows (100 ns), que carimba os quadros da captura e o som.
    relogio: i64,
    unix: Duration,
}

impl Inicio {
    fn agora() -> Result<Self> {
        Ok(Self { instante: Instant::now(), relogio: audio::relogio(), unix: SystemTime::now().duration_since(UNIX_EPOCH)? })
    }
}

/// O que gravar, e com que esforço.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Pedido {
    plano: Plano,
    /// Do vídeo.
    fps: u32,
    /// Quantos quadros pedir ao Windows. Com o mesmo tanto do vídeo, qualquer atraso pequeno
    /// deixava um lugar sem quadro novo, e o anterior aparecia de novo.
    captura_fps: u32,
    mbps: u32,
}

impl Pedido {
    /// `leve`: a captura vem caindo, ou já não é a de sempre. Vai o que menos exige.
    fn novo(cfg: &crate::config::Config, medida: Option<Medida>, leve: bool) -> Self {
        if leve {
            return Self { plano: Plano::novo(medida, 1080, "barras"), fps: 60, captura_fps: 60, mbps: cfg.mbps };
        }
        let plano = Plano::novo(medida, cfg.linhas, &cfg.proporcao);
        // A qualidade foi escolhida para 1080p a 60: mais imagem pede mais dados.
        let vezes = if plano.altura > 1080 { 1.6 } else { 1.0 } * if cfg.fps > 60 { 1.5 } else { 1.0 };
        Self { plano, fps: cfg.fps, captura_fps: cfg.fps * 2, mbps: (cfg.mbps as f64 * vezes).round() as u32 }
    }
}

fn argumentos(enc: Encoder, captura: Captura, hwnd: isize, pedido: &Pedido, inicio: Inicio, saturacao: f64, canal: Option<&cor::Canal>, separados: Option<&audio::Separados>) -> Vec<String> {
    let Pedido { plano, fps, captura_fps, mbps } = *pedido;
    // Nos testes, um vídeo pronto faz o papel do jogo ("captura" usa a captura de verdade).
    let teste = std::env::var("VALRECORD_TESTE_FONTE").ok().filter(|_| enc == Encoder::Teste);
    let fonte = if enc == Encoder::Teste && teste.as_deref() != Some("captura") {
        teste.unwrap_or_else(|| "testsrc2=s=1920x1080:r=60,realtime".into()).replace("{inicio}", &inicio.unix.as_micros().to_string())
    } else if captura == Captura::Monitor {
        "ddagrab=output_idx=0:framerate=60:draw_mouse=0".to_string()
    } else {
        // A saturação é aplicada no mesmo desenho que a captura já faz: não custa nada a mais.
        // Pelo canal, ela pode mudar com a gravação em andamento.
        let ao_vivo = canal.map_or(String::new(), |c| format!(":saturation_map={}", c.nome));
        let cor = format!(":saturation={saturacao:.4}{ao_vivo}");
        let formato = if captura == Captura::Janela { ":output_fmt=nv12:capture_clock=1" } else { "" };
        let [e, t, d, b] = plano.corte;
        let corte = if plano.corte == [0; 4] { String::new() } else { format!(":crop_left={e}:crop_top={t}:crop_right={d}:crop_bottom={b}") };
        let jeito = if plano.esticar { "scale" } else { "scale_aspect" };
        format!("gfxcapture=hwnd={hwnd}:max_framerate={captura_fps}{corte}:width={}:height={}:resize_mode={jeito}{cor}{formato}", plano.largura, plano.altura)
    };
    let intel = if enc == Encoder::Intel { ",hwmap=derive_device=qsv,format=qsv" } else { "" };
    // Cada quadro leva a hora em que o Windows o compôs, no mesmo relógio do som. As outras
    // fontes não a informam: nelas vale a hora em que o quadro chegou aqui.
    let hora = if fonte.contains(":capture_clock=1") {
        format!("PTS-{}", inicio.relogio)
    } else {
        format!("(RTCTIME-{})/1000000/TB", inicio.unix.as_micros())
    };
    let filtro = format!("{fonte},setpts='{hora}',fps={fps}:start_time=0{intel}[v]");
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "warning", "-y"].map(String::from).into();
    if enc == Encoder::Intel {
        a.extend(["-init_hw_device", "d3d11va:,vendor_id=0x8086"].map(String::from));
    }
    a.extend(["-thread_queue_size", "2048", "-f", "f32le", "-ar", "48000", "-ac", "2", "-i", "pipe:0"].map(String::from));
    for c in separados.iter().flat_map(|s| [&s.jogo.nome, &s.voz.nome]) {
        a.extend(["-thread_queue_size", "2048", "-f", "f32le", "-ar", "48000", "-ac", "2", "-i", c].map(String::from));
    }
    a.extend(["-filter_complex".into(), filtro]);
    a.extend(["-map", "[v]", "-map", "0:a"].map(String::from));
    if separados.is_some() {
        a.extend(["-map", "1:a", "-map", "2:a"].map(String::from));
    }
    a.extend(enc.args().iter().map(|s| s.to_string()));
    a.extend(["-b:v".into(), format!("{mbps}M"), "-maxrate".into(), format!("{}M", mbps * 3 / 2), "-bufsize".into(), format!("{}M", mbps * 2)]);
    // Um quadro-chave por segundo, e cada segundo sai pelo cano assim que termina.
    a.extend(["-g".into(), fps.to_string()]);
    a.extend(["-c:a", "aac", "-b:a", "160k", "-shortest", "-f", "mp4"].map(String::from));
    a.extend(["-movflags", "+frag_keyframe+empty_moov+default_base_moof+skip_trailer", "pipe:1"].map(String::from));
    a
}

/// Recados para quem monta o vídeo.
enum Recado {
    Comecou(Arc<Cabecalho>),
    Fragmento(Fragmento),
    Visto(Visto),
    Marca(f64),
    Fim,
}

/// O que o laço principal precisa saber para decidir a hora de parar.
#[derive(Default, Clone, Copy)]
struct Andamento {
    comecou: bool,
    olhado_ate: f64,
    no_meio_de_jogada: bool,
}

/// Lê o que o ffmpeg grava, até ele terminar.
fn receber(saida: ChildStdout, olho: Option<Olho>, recados: Sender<Recado>) {
    let mut l = Leitor::novo(BufReader::with_capacity(1 << 20, saida));
    let mut tudo = || -> Result<()> {
        let cab = Arc::new(l.cabecalho()?);
        recados.send(Recado::Comecou(cab.clone()))?;
        while let Some(f) = l.proximo(&cab)? {
            if let Some((o, q)) = olho.as_ref().and_then(|o| Some((o, f.quadro_chave(&cab)?))) {
                o.olhar(f.t, q);
            }
            recados.send(Recado::Fragmento(f))?;
        }
        Ok(())
    };
    let _ = tudo();
    if let Some(o) = olho {
        o.fechar();
    }
}

type Novo = Box<dyn Fn(Arc<Cabecalho>) -> Result<Montador> + Send>;

/// Junta os recados num vídeo. Fica numa thread própria: um HD lento nunca trava a captura.
fn montar(app: Arc<App>, novo: Novo, recados: Receiver<Recado>, andamento: Arc<Mutex<Andamento>>) -> Result<Option<Gravacao>> {
    let mut m: Option<Montador> = None;
    let mut vistos = Vec::new();
    let mut parou = false;
    let mut erro = None;
    while let Ok(r) = recados.recv() {
        if matches!(r, Recado::Fim) {
            break;
        }
        if let Recado::Comecou(cab) = r {
            m = Some(novo(cab)?);
            andamento.lock().unwrap().comecou = true;
            continue;
        }
        let Some(m) = &mut m else {
            parou |= matches!(r, Recado::Visto(Visto::Parou));
            continue;
        };
        let tratar = || -> Result<()> {
            match r {
                Recado::Fragmento(f) => {
                    m.fragmento(f)?;
                    if parou {
                        m.cegar()?;
                    }
                }
                Recado::Visto(Visto::Ate(t, novas)) => {
                    for (tipo, bmp) in novas {
                        app.contar(tipo);
                        vistos.push((t, tipo, Some(bmp)));
                        if tipo == Tipo::Kill {
                            m.jogada(t)?;
                        }
                    }
                    m.olhou(t)?;
                }
                Recado::Visto(Visto::Parou) => {
                    parou = true;
                    m.cegar()?;
                }
                Recado::Marca(t) => {
                    vistos.push((t, Tipo::Marca, None));
                    m.jogada(t)?;
                }
                Recado::Comecou(_) | Recado::Fim => {}
            }
            Ok(())
        };
        if let Err(e) = tratar() {
            // Fechar a fila encerra a captura. O que já está no disco é aproveitado.
            erro = Some(e);
            break;
        }
        *andamento.lock().unwrap() =
            Andamento { comecou: true, olhado_ate: if m.cego { f64::MAX } else { m.olhado_ate }, no_meio_de_jogada: m.no_meio_de_jogada() };
    }
    vistos.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(m.map(|montador| Gravacao { montador, vistos, erro }))
}

fn abrir_captura(argumentos: Vec<String>) -> Result<Child> {
    let log = std::fs::File::create(crate::config::dados().join("gravacao.log"))?;
    ff::comando("ffmpeg", false)
        .args(argumentos)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(log)
        .spawn()
        .context("ffmpeg.exe não encontrado ao lado do ValRecord")
}

/// O que já saiu pelo cano está salvo: se o ffmpeg demorar a fechar, não faz falta.
fn encerrar_captura(p: &mut Child) -> Result<()> {
    let prazo = Instant::now();
    while p.try_wait()?.is_none() {
        if prazo.elapsed().as_secs() >= 3 {
            let _ = p.kill();
            let _ = p.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn ultimas_linhas_do_log() -> String {
    let log = std::fs::read_to_string(crate::config::dados().join("gravacao.log")).unwrap_or_default();
    log.lines().rev().take(2).collect::<Vec<_>>().join(" | ")
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum Motivo {
    /// A partida acabou.
    Partida,
    /// Alguém mandou parar.
    Pedido,
    /// O jogo fechou ou trocou de janela.
    Jogo,
    /// O ffmpeg terminou sozinho, com o jogo ainda aberto.
    Caiu,
    /// Nenhuma imagem chegou.
    SemImagem,
}
/// Sem imagem depois disso, este jeito de capturar não funciona.
const ESPERA_IMAGEM_S: u64 = 10;

/// As quedas seguidas da gravação numa mesma partida.
#[derive(Default)]
struct Quedas {
    partida: f64,
    vezes: u32,
}

impl Quedas {
    /// Uma queda passageira não pode custar a partida inteira.
    const MAXIMO: u32 = 6;

    /// Depois de duas quedas, o pedido mais leve.
    fn leve(&self, partida: f64) -> bool {
        self.partida == partida && self.vezes >= 2
    }
    /// A gravação caiu depois de `durou` segundos. Vale a pena tentar de novo?
    fn mais_uma(&mut self, partida: f64, durou: u64) -> bool {
        if self.partida != partida || durou > 30 {
            (self.partida, self.vezes) = (partida, 0);
        }
        self.vezes += 1;
        self.vezes < Self::MAXIMO
    }
}

/// Guarda o que o ffmpeg disse ao cair: a próxima gravação começa o log do zero.
fn guardar_queda(como: std::process::ExitStatus) {
    let dados = crate::config::dados();
    let log = std::fs::read(dados.join("gravacao.log")).unwrap_or_default();
    let log = String::from_utf8_lossy(&log);
    let _ = std::fs::write(dados.join("ultima-queda.log"), format!("{} {como}\n{log}", chrono::Local::now().format("%d/%m %H:%M:%S")));
    let fim: Vec<_> = log.lines().rev().take(6).collect();
    registro::anotar(&format!("o ffmpeg terminou sozinho ({como}): {}", fim.into_iter().rev().collect::<Vec<_>>().join(" | ")));
}

/// Grava uma partida e entrega o vídeo pronto. `livre`: sem partida, até mandar parar.
fn gravar(app: &Arc<App>, enc: Encoder, captura: Captura, hwnd: isize, leve: bool, diario: &mut Diario, livre: bool) -> Result<(Motivo, u64)> {
    app.cor_mudou.store(false, SeqCst);
    let cfg = app.config();
    let saturacao = if captura == Captura::Monitor { 1.0 } else { app.saturacao() };
    let nome = chrono::Local::now().format("gravando-%Y%m%d-%H%M%S.tmp.mp4").to_string();
    let (destaque, inteira) = (cfg.destaques_dir().join(&nome), cfg.partidas_dir().join(&nome));
    for d in [&destaque, &inteira] {
        std::fs::create_dir_all(d.parent().unwrap()).context("não consegui criar a pasta de vídeos")?;
    }

    // Capturando o monitor inteiro não há como mexer na cor.
    let cor = cor::Linha::nova(saturacao);
    let canal = if captura == Captura::Monitor { None } else { cor::Canal::novo(saturacao) };
    let medida = if captura == Captura::Monitor { None } else { Medida::agora(hwnd) };
    let pedido = Pedido::novo(&cfg, medida, leve || captura != Captura::Janela);
    let tela = pedido.plano.tela;
    let zero = Inicio::agora()?;
    // Sem as faixas separadas a gravação ainda vale: um problema nelas não a impede.
    let separados = (cfg.faixas_separadas && !cfg.microfone.is_empty()).then(|| Ok(audio::Separados { jogo: audio::Cano::novo("jogo")?, voz: audio::Cano::novo("voz")? }));
    let separados = separados.and_then(|s: std::io::Result<_>| s.inspect_err(|e| registro::anotar(&format!("sem faixas separadas: {e}"))).ok());
    let mut p = abrir_captura(argumentos(enc, captura, hwnd, &pedido, zero, saturacao, canal.as_ref(), separados.as_ref()))?;
    let (inicio, inicio_unix) = (zero.instante, zero.unix.as_secs_f64());
    registro::anotar(&format!("começou a gravar: {captura:?}, {}x{} a {} ({}), saturação {saturacao:.3}, livre: {livre}", pedido.plano.largura, pedido.plano.altura, pedido.fps, pedido.captura_fps));
    if let Some(t) = tela {
        registro::anotar(&format!("tela fora do 16:9: {medida:?} -> {t:?}"));
    }
    for d in [&destaque, &inteira] {
        app.comecou_arquivo(d, saturacao, tela);
    }
    let dono = janela::processo(hwnd).filter(|_| cfg.so_som_do_jogo);
    let voz = (!cfg.microfone.is_empty()).then(|| audio::Microfone { qual: cfg.microfone.clone(), volume: cfg.microfone_volume as f32 / 100.0, ruido: Nivel::de(&cfg.microfone_ruido) });
    let som = audio::Som::gravar(zero.relogio, dono, voz, p.stdin.take().unwrap(), separados);
    let saida = p.stdout.take().unwrap();

    let (tx, rx) = channel();
    let t = tx.clone();
    let olho = Olho::abrir(cor.clone(), tela, move |v| {
        let _ = t.send(Recado::Visto(v));
    });
    if olho.is_err() {
        let _ = tx.send(Recado::Visto(Visto::Parou));
    }
    let andamento = Arc::new(Mutex::new(Andamento::default()));
    let guardar_tudo = cfg.inteira || livre;
    let provisorios = [destaque.clone(), inteira.clone()];
    let novo: Novo = Box::new(move |cab| Montador::novo(cab, cfg.antes_s, cfg.depois_s, destaque.clone(), inteira.clone(), guardar_tudo));
    let (a, b) = (app.clone(), andamento.clone());
    let montagem = std::thread::spawn(move || montar(a, novo, rx, b));
    let t = tx.clone();
    let recepcao = std::thread::spawn(move || receber(saida, olho.ok(), t));

    app.comecou(inicio);
    let mut ver_diario = Instant::now();
    let mut acabou_em: Option<f64> = None;
    let mut viu_imagem = false;
    let motivo = loop {
        std::thread::sleep(Duration::from_millis(20));
        if app.parar.load(SeqCst) {
            break Motivo::Pedido;
        }
        if let Some(como) = p.try_wait()? {
            if !janela::existe(hwnd) {
                break Motivo::Jogo;
            }
            guardar_queda(como);
            break Motivo::Caiu;
        }
        if !viu_imagem {
            viu_imagem = andamento.lock().unwrap().comecou;
            if viu_imagem {
                registro::anotar(&format!("primeira imagem em {:.1} s", inicio.elapsed().as_secs_f64()));
            } else if inicio.elapsed().as_secs() >= ESPERA_IMAGEM_S {
                let _ = p.kill();
                break Motivo::SemImagem;
            }
        }
        for t in app.tirar_marcas() {
            let _ = tx.send(Recado::Marca(t));
        }
        app.ver_cor(hwnd);
        if app.cor_mudou.swap(false, SeqCst) {
            let nova = app.saturacao();
            if let Some(c) = canal.as_ref().filter(|_| (nova - cor.ultima()).abs() > 0.005) {
                c.mudar(nova);
                cor.mudar(inicio.elapsed().as_secs_f64(), nova);
                provisorios.iter().for_each(|p| app.comecou_arquivo(p, nova, tela));
                registro::anotar(&format!("a cor mudou durante a gravação: saturação {nova:.3}"));
            }
        }
        if !livre && ver_diario.elapsed().as_millis() >= 250 {
            ver_diario = Instant::now();
            // Capturando o monitor, o ffmpeg não percebe que o jogo fechou.
            if !janela::existe(hwnd) {
                break Motivo::Jogo;
            }
            diario.atualizar();
            app.anotar_partida(diario.atual());
            if diario.confiavel() && !diario.em_partida() && acabou_em.is_none() {
                let agora = inicio.elapsed().as_secs_f64();
                registro::anotar("fim da partida");
                acabou_em = Some(diario.atual().and_then(|a| a.fim).map_or(agora, |f| (f - inicio_unix).clamp(0.0, agora)));
            }
        }
        // Fim da partida: falta só olhar até 1 segundo depois (a kill decisiva ainda está
        // aparecendo no feed) e terminar a última jogada.
        if let Some(fim) = acabou_em {
            let a = *andamento.lock().unwrap();
            if (a.olhado_ate >= fim + 1.0 && !a.no_meio_de_jogada) || inicio.elapsed().as_secs_f64() > fim + 15.0 {
                break Motivo::Partida;
            }
        }
    };
    let durou = inicio.elapsed();
    registro::anotar(&format!("parou de gravar: {motivo:?}, {:.1} s depois do fim da partida", acabou_em.map_or(0.0, |f| durou.as_secs_f64() - f)));

    // No fim da partida o vídeo sai na hora; o ffmpeg fecha depois, sem pressa.
    let fechar = |som: audio::Som, p: &mut Child, recepcao: std::thread::JoinHandle<()>| -> Result<()> {
        som.parar(); // o fim do som encerra a gravação de forma limpa
        encerrar_captura(p)?;
        let _ = recepcao.join();
        Ok(())
    };
    let mut pendente = Some((som, recepcao));
    if motivo != Motivo::Partida || andamento.lock().unwrap().olhado_ate == f64::MAX {
        let (e, r) = pendente.take().unwrap();
        fechar(e, &mut p, r)?;
    }
    let _ = tx.send(Recado::Fim);
    let feito = montagem.join().unwrap_or_else(|_| bail!("a montagem do vídeo falhou"));
    let resultado = match feito {
        Ok(Some(mut g)) => {
            let erro = g.erro.take();
            let partida = diario.atual().filter(|_| !livre && diario.confiavel()).cloned();
            app.publicar(g, partida, inicio_unix, durou.as_secs_f64(), cor.principal(durou.as_secs_f64()), tela).and_then(|_| erro.map_or(Ok(()), Err))
        }
        Ok(None) => {
            app.terminou();
            for p in &provisorios {
                app.terminou_arquivo(p);
            }
            return Ok((if matches!(motivo, Motivo::Pedido | Motivo::Caiu) { motivo } else { Motivo::SemImagem }, durou.as_secs()));
        }
        Err(e) => Err(e),
    };
    for p in provisorios.iter().filter(|p| !p.exists()) {
        app.terminou_arquivo(p);
    }
    app.terminou();
    if let Some((e, r)) = pendente {
        fechar(e, &mut p, r)?;
    }
    resultado.map(|_| (motivo, durou.as_secs()))
}

/// Laço de fundo: espera a partida, grava, entrega, repete.
pub fn vigiar(app: Arc<App>) {
    let teste = std::env::var_os("VALRECORD_TESTE").is_some();
    let mut diario = Diario::novo();
    // Partida que não deve ser gravada de novo (parada na mão ou com erro).
    let mut ignorar: Option<f64> = None;
    let mut quedas = Quedas::default();
    let mut jogo_desde: Option<Instant> = None;
    let mut captura = Captura::Janela;
    // Procurar a janela percorre todos os processos: de 2 em 2 segundos basta.
    let mut procurar = Instant::now();
    let mut jogo = None;
    loop {
        // Com o jogo aberto, olha o diário 4 vezes por segundo; sem ele, quase nada.
        std::thread::sleep(Duration::from_millis(if jogo_desde.is_some() || teste { 250 } else { 2000 }));
        let pedido = app.iniciar.swap(false, SeqCst);
        if jogo.is_none() || procurar.elapsed().as_secs() >= 2 {
            procurar = Instant::now();
            jogo = janela::valorant().or(teste.then_some(0));
        }
        app.jogo_aberto.store(jogo.is_some(), SeqCst);
        let Some(hwnd) = jogo else {
            if jogo_desde.is_some() {
                diario.soltar();
            }
            (ignorar, jogo_desde) = (None, None);
            if pedido {
                app.erro("Abra o Valorant primeiro. Se ele estiver minimizado, volte para o jogo.");
            }
            continue;
        };
        let desde = *jogo_desde.get_or_insert_with(Instant::now);
        app.ver_cor(hwnd);
        diario.atualizar();
        let agora = diario.atual().map_or(0.0, |a| a.rounds[0]);
        // Diário ausente ou num formato novo: volta ao jeito antigo, de gravar a sessão toda.
        let sem_diario = !diario.confiavel() && desde.elapsed().as_secs() > 60;
        let em_partida = diario.em_partida();
        let sozinho = app.config().gravar_sozinho && ignorar != Some(agora) && (em_partida || (sem_diario && !teste));
        if !(pedido || sozinho) {
            continue;
        }
        let Some(enc) = app.encoder() else {
            app.erro("Nenhum encoder de GPU funcionou (NVENC, AMF ou QuickSync). Atualize o driver de vídeo.");
            ignorar = Some(agora);
            continue;
        };
        app.parar.store(false, SeqCst);
        app.limpar_erro();
        let livre = !em_partida && !sem_diario;
        let mut r = gravar(&app, enc, captura, hwnd, quedas.leve(agora), &mut diario, livre);
        // Não veio imagem: tenta o próximo jeito, e fica nele se funcionar.
        let primeira = captura;
        while matches!(r, Ok((Motivo::SemImagem, _))) && captura != Captura::Monitor && !app.parar.load(SeqCst) && janela::na_tela(hwnd) {
            registro::anotar(&format!("sem imagem com {captura:?}: {}", ultimas_linhas_do_log()));
            captura = if captura == Captura::Janela { Captura::JanelaRgb } else { Captura::Monitor };
            r = gravar(&app, enc, captura, hwnd, true, &mut diario, livre);
        }
        app.terminou();
        jogo = None; // a janela pode ter fechado durante a gravação
        if matches!(r, Ok((Motivo::SemImagem, _))) && !janela::na_tela(hwnd) {
            captura = primeira;
            continue; // o jogo foi minimizado ou fechou: tenta quando ele voltar
        }
        if matches!(r, Ok((Motivo::SemImagem, _))) {
            captura = primeira; // nenhum funcionou: o problema é outro
            registro::anotar(&format!("nenhuma captura funcionou: {}", ultimas_linhas_do_log()));
            r = Err(anyhow::anyhow!("O Windows não entregou a imagem do jogo. No Valorant, use o modo \"Tela cheia em janela\" e atualize o driver de vídeo."));
        } else if r.is_ok() && captura == Captura::Monitor && captura != primeira {
            app.erro("A captura da janela do jogo falhou, então gravei o monitor principal inteiro, com a cor original do jogo.");
        }
        match r {
            // A captura caiu no meio da partida (troca de modo de tela, por exemplo): continua gravando.
            Ok((Motivo::Jogo, s)) if s > 30 => {}
            Ok((Motivo::Caiu, s)) if sozinho && quedas.mais_uma(agora, s) => {
                // Um instante para a placa de vídeo respirar.
                std::thread::sleep(Duration::from_secs(2));
            }
            Ok((Motivo::Caiu, _)) => {
                app.erro("A gravação parou sozinha. Clique em gravar para tentar de novo.");
                ignorar = Some(agora);
            }
            Ok((Motivo::Partida, _)) => {}
            Ok(_) => ignorar = Some(agora),
            Err(e) => {
                app.erro(&format!("{e:#}"));
                ignorar = Some(agora);
            }
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn uma_queda_nao_custa_a_partida_e_muitas_param() {
        let mut q = Quedas::default();
        assert!(!q.leve(10.0));
        assert!(q.mais_uma(10.0, 0) && !q.leve(10.0));
        // Na segunda queda, pede menos quadros; noutra partida, volta ao normal.
        assert!(q.mais_uma(10.0, 0) && q.leve(10.0));
        assert!(!q.leve(99.0));
        assert!((3..Quedas::MAXIMO).all(|_| q.mais_uma(10.0, 1)));
        assert!(!q.mais_uma(10.0, 1));
        // Uma gravação que durou começa a conta de novo, e outra partida também.
        assert!(q.mais_uma(10.0, 600) && q.vezes == 1);
        assert!(q.mais_uma(20.0, 0) && q.vezes == 1);
    }
}
