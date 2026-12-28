//! O tamanho e a proporção da gravação, e onde o kill feed fica quando a tela não é 16:9.
use crate::detector::{self, Contador, Quadro, Tipo, BYTES, H, W, Y};
use crate::janela;
use serde::{Deserialize, Serialize};

const LARGA: f64 = 16.0 / 9.0;
/// O feed fica preso no canto direito: a esta distância dele, com 1080 linhas.
const DA_DIREITA: u32 = 620;

/// Como o jogo aparece no vídeo, quando não é 16:9 de ponta a ponta.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Tela {
    /// Onde a imagem do jogo está no quadro: esquerda, topo, largura e altura, de 0 a 1.
    pub area: [f64; 4],
    /// Largura dividida pela altura na resolução escolhida no jogo.
    pub aspecto: f64,
}

/// O que se sabe da janela do jogo ao começar a gravar.
#[derive(Clone, Copy, Debug)]
pub struct Medida {
    pub janela: (u32, u32),
    /// A resolução escolhida no jogo, que pode ser menor do que a janela.
    pub jogo: (u32, u32),
    /// O jogo põe barras pretas em volta, em vez de esticar.
    pub barras: bool,
}

impl Medida {
    pub fn agora(hwnd: isize) -> Option<Self> {
        // Nos testes: "2560x1440 1280x960 barras".
        if let Ok(t) = std::env::var("VALRECORD_TESTE_TELA") {
            let mut p = t.split(' ');
            let mut par = || p.next()?.split_once('x').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
            return Some(Self { janela: par()?, jogo: par()?, barras: t.ends_with("barras") });
        }
        let janela = janela::tamanho(hwnd).filter(|t| t.0 >= 320 && t.1 >= 240)?;
        let (jogo, barras) = ajustes_do_jogo().unwrap_or((janela, false));
        Some(Self { janela, jogo, barras })
    }
}

/// A resolução e as barras, no arquivo de ajustes da última conta usada.
fn ajustes_do_jogo() -> Option<((u32, u32), bool)> {
    let base = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("VALORANT").join("Saved").join("Config");
    let arquivos = std::fs::read_dir(base).ok()?.flatten().map(|d| d.path().join("WindowsClient").join("GameUserSettings.ini"));
    let (_, ultimo) = arquivos.filter_map(|a| Some((a.metadata().ok()?.modified().ok()?, a))).max()?;
    ler_ajustes(&String::from_utf8_lossy(&std::fs::read(ultimo).ok()?))
}

fn ler_ajustes(t: &str) -> Option<((u32, u32), bool)> {
    let campo = |n: &str| t.lines().find_map(|l| l.trim().strip_prefix(n)?.strip_prefix('=')).map(str::trim);
    let tamanho = (campo("ResolutionSizeX")?.parse().ok()?, campo("ResolutionSizeY")?.parse().ok()?);
    (tamanho.0 >= 320 && tamanho.1 >= 240).then(|| (tamanho, campo("bShouldLetterbox").is_some_and(|v| v.eq_ignore_ascii_case("true"))))
}

/// O que pedir à captura.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Plano {
    pub largura: u32,
    pub altura: u32,
    /// Quanto tirar da janela: esquerda, topo, direita e base.
    pub corte: [u32; 4],
    pub esticar: bool,
    /// Nada se é 16:9 de ponta a ponta.
    pub tela: Option<Tela>,
}

fn par(x: f64) -> u32 {
    (x / 2.0).round() as u32 * 2
}
fn parecidos(a: f64, b: f64) -> bool {
    (a / b - 1.0).abs() < 0.01
}
/// O maior retângulo de aspecto `dentro`, no meio de outro de aspecto `fora`.
fn encaixar(dentro: f64, fora: f64) -> [f64; 4] {
    let (l, a) = if dentro < fora { (dentro / fora, 1.0) } else { (1.0, fora / dentro) };
    [(1.0 - l) / 2.0, (1.0 - a) / 2.0, l, a]
}

impl Plano {
    /// O de sempre, e o que vale quando algo deu errado.
    pub const SIMPLES: Self = Self { largura: 1920, altura: 1080, corte: [0; 4], esticar: false, tela: None };

    pub fn novo(m: Option<Medida>, linhas: u32, proporcao: &str) -> Self {
        let Some(m) = m else { return Self::SIMPLES };
        // Aumentar a imagem só gastaria disco.
        let altura = if linhas >= 1440 && m.janela.1 >= 1440 { 1440 } else { 1080 };
        let base = Self { largura: altura / 9 * 16, altura, ..Self::SIMPLES };
        let aspecto = |(l, a): (u32, u32)| l as f64 / a as f64;
        let (janela, jogo) = (aspecto(m.janela), aspecto(m.jogo));
        if parecidos(janela, LARGA) && parecidos(jogo, LARGA) {
            return base;
        }
        // Numa tela mais larga que 16:9 não é certo onde o jogo põe as barras: nada é tirado.
        let area = if m.barras && !parecidos(janela, jogo) && jogo < LARGA * 1.01 { encaixar(jogo, janela) } else { [0.0, 0.0, 1.0, 1.0] };
        let visto = janela * area[2] / area[3];
        let inteira = [0.0, 0.0, 1.0, 1.0];
        if proporcao == "barras" {
            let j = encaixar(janela, LARGA);
            let area = [j[0] + area[0] * j[2], j[1] + area[1] * j[3], area[2] * j[2], area[3] * j[3]];
            return Self { tela: Some(Tela { area, aspecto: jogo }), ..base };
        }
        let (l, a) = (m.janela.0 as f64, m.janela.1 as f64);
        let (x, y) = ((area[0] * l).round() as u32, (area[1] * a).round() as u32);
        let corte = [x, y, x, y];
        let tela = Some(Tela { area: inteira, aspecto: jogo });
        if proporcao == "esticar" {
            return Self { corte, esticar: true, tela, ..base };
        }
        // Mais larga do que isto, nem toda placa comprime.
        let largura = par(altura as f64 * visto).min(4096);
        Self { largura, altura: par((largura as f64 / visto).min(altura as f64)), corte, esticar: true, tela }
    }
}

/// Um jeito de achar o feed: que parte do quadro olhar, e em que tamanho ela fica igual a uma
/// tela de 1080 linhas.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Leitura {
    area: [f64; 4],
    largura: u32,
    altura: u32,
}

impl Leitura {
    fn escala(&self) -> String {
        let [x, y, l, a] = self.area;
        let corte = if self.area == [0.0, 0.0, 1.0, 1.0] { String::new() } else { format!("crop=iw*{l:.5}:ih*{a:.5}:iw*{x:.5}:ih*{y:.5},") };
        format!("{corte}scale={}:{}", self.largura, self.altura)
    }
    /// O pedaço do feed com `linhas` de altura.
    pub fn feed(&self, linhas: usize) -> String {
        format!("{},crop={W}:{linhas}:{}:{Y}", self.escala(), self.largura - DA_DIREITA)
    }
}

/// Ninguém documenta como o jogo desenha a interface fora do 16:9. São poucas as
/// possibilidades: todas são olhadas, e vale a que enxergar melhor as linhas.
pub fn leituras(t: Option<Tela>) -> Vec<Leitura> {
    let normal = Leitura { area: [0.0, 0.0, 1.0, 1.0], largura: 1920, altura: 1080 };
    let Some(t) = t else { return vec![normal] };
    let a = t.aspecto.clamp(1.0, 4.0);
    let mut v = vec![
        // Do tamanho da altura da tela, da largura dela, e uma tela 16:9 espremida.
        Leitura { area: t.area, largura: par(1080.0 * a), altura: 1080 },
        Leitura { area: t.area, largura: 1920, altura: par(1920.0 / a) },
        Leitura { area: t.area, ..normal },
    ];
    if a > LARGA * 1.01 {
        // Uma tela 16:9 no meio de outra mais larga.
        let l = t.area[2] * LARGA / a;
        v[1] = Leitura { area: [t.area[0] + (t.area[2] - l) / 2.0, t.area[1], l, t.area[3]], ..normal };
    }
    v.dedup();
    v
}

/// O filtro que entrega ao `Vigia` o feed em cada leitura, um embaixo do outro.
pub fn filtro(antes: &str, t: Option<Tela>) -> String {
    let v = leituras(t);
    if let [so_uma] = v[..] {
        return antes.to_string() + &so_uma.feed(H);
    }
    let n = v.len();
    let ramos = |c: &str| (0..n).map(|i| format!("[{c}{i}]")).collect::<String>();
    let mut f = format!("{antes}split={n}{}", ramos("a"));
    for (i, l) in v.iter().enumerate() {
        f += &format!(";[a{i}]{}[b{i}]", l.feed(H));
    }
    f += &format!(";[b0]pad={W}:{}[c0]", H * n);
    for i in 1..n {
        let nome = if i + 1 < n { format!("[c{i}]") } else { String::new() };
        f += &format!(";[c{}][b{i}]overlay=0:{}{nome}", i - 1, H * i);
    }
    f
}

/// Procura as jogadas em todas as leituras e conta as da melhor: a que viu linhas em mais
/// quadros. Contar jogadas não serve: numa leitura torta as linhas piscam, e cada volta
/// pareceria uma jogada nova.
pub struct Vigia {
    contadores: Vec<(Contador, usize)>,
    certa: usize,
    separado: Vec<u8>,
}

impl Vigia {
    pub fn novo(t: Option<Tela>) -> Self {
        Self { contadores: leituras(t).iter().map(|_| Default::default()).collect(), certa: 0, separado: vec![0; BYTES] }
    }
    pub fn bytes(&self) -> usize {
        BYTES * self.contadores.len()
    }
    /// A melhor leitura, se alguma viu uma linha.
    pub fn certa(&self) -> Option<usize> {
        (self.contadores[self.certa].1 > 0).then_some(self.certa)
    }
    pub fn quadro(&mut self, t: f64, gbr: &mut [u8], saturacao: f64) -> Vec<(Tipo, Vec<u8>)> {
        let n = self.contadores.len();
        let mut achadas = Vec::new();
        for (i, (contador, vistas)) in self.contadores.iter_mut().enumerate() {
            let parte = if n == 1 {
                &mut *gbr
            } else {
                // Os planos de cor vêm inteiros, um depois do outro.
                for p in 0..3 {
                    let de = (p * n + i) * W * H;
                    self.separado[p * W * H..(p + 1) * W * H].copy_from_slice(&gbr[de..de + W * H]);
                }
                &mut self.separado[..]
            };
            detector::dessaturar(parte, saturacao);
            let q = Quadro::novo(parte);
            let linhas = detector::linhas(q);
            let novas = contador.quadro(t, &linhas);
            *vistas += linhas.len();
            achadas.push(novas.iter().map(|l| (l.tipo, detector::recorte(q, l))).collect::<Vec<_>>());
        }
        for i in 0..n {
            if self.contadores[i].1 > self.contadores[self.certa].1 {
                self.certa = i;
            }
        }
        achadas.swap_remove(self.certa)
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn plano(janela: (u32, u32), jogo: (u32, u32), barras: bool, linhas: u32, p: &str) -> Plano {
        Plano::novo(Some(Medida { janela, jogo, barras }), linhas, p)
    }

    #[test]
    fn em_16_9_nada_muda() {
        for p in ["barras", "jogo", "esticar"] {
            assert_eq!(plano((1920, 1080), (1920, 1080), true, 1080, p), Plano::SIMPLES);
            assert_eq!(plano((1920, 1080), (1280, 720), true, 1440, p), Plano::SIMPLES);
            assert_eq!(plano((1366, 768), (1366, 768), false, 1080, p), Plano::SIMPLES);
            assert_eq!(plano((2560, 1440), (2560, 1440), true, 1440, p), Plano { largura: 2560, altura: 1440, ..Plano::SIMPLES });
        }
        assert_eq!(Plano::novo(None, 1440, "jogo"), Plano::SIMPLES);
        assert_eq!(filtro("", None), "scale=1920:1080,crop=604:288:1300:88");
    }

    #[test]
    fn quatro_por_tres_com_barras_dentro_da_janela() {
        let (j, g) = ((1920, 1080), (1280, 960));
        let b = plano(j, g, true, 1080, "barras");
        assert_eq!((b.largura, b.altura, b.corte, b.esticar), (1920, 1080, [0; 4], false));
        assert_eq!(b.tela.unwrap().area, [0.125, 0.0, 0.75, 1.0]);
        let d = plano(j, g, true, 1080, "jogo");
        assert_eq!((d.largura, d.altura, d.corte), (1440, 1080, [240, 0, 240, 0]));
        let e = plano(j, g, true, 1080, "esticar");
        assert_eq!((e.largura, e.altura, e.corte, e.esticar), (1920, 1080, [240, 0, 240, 0], true));
        // O jogo já estica: não há barras para tirar.
        let s = plano(j, g, false, 1080, "jogo");
        assert_eq!((s.largura, s.altura, s.corte), (1920, 1080, [0; 4]));
        assert!((s.tela.unwrap().aspecto - 4.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn outras_telas() {
        // A janela inteira é 4:3: as barras são as que a gravação põe.
        assert_eq!(plano((1280, 960), (1280, 960), true, 1080, "barras").tela.unwrap().area, [0.125, 0.0, 0.75, 1.0]);
        let p = plano((2560, 1600), (2560, 1600), true, 1440, "jogo");
        assert_eq!((p.largura, p.altura, p.corte), (2304, 1440, [0; 4]));
        let u = plano((3440, 1440), (3440, 1440), true, 1440, "jogo");
        assert_eq!((u.largura, u.altura, u.corte), (3440, 1440, [0; 4]));
        let s = plano((5120, 1440), (5120, 1440), true, 1440, "jogo");
        assert_eq!((s.largura, s.altura), (4096, 1152));
        let b = plano((3440, 1440), (3440, 1440), true, 1080, "barras").tela.unwrap().area;
        assert!(b[0] == 0.0 && b[2] == 1.0 && (b[3] - 0.744).abs() < 0.001, "{b:?}");
        assert_eq!(leituras(Some(Tela { area: [0.0, 0.0, 1.0, 1.0], aspecto: 1.6 })).len(), 3);
    }

    #[test]
    fn le_os_ajustes_do_jogo() {
        let t = "[/Script/ShooterGame.ShooterGameUserSettings]\r\nbShouldLetterbox=True\r\nbLastConfirmedShouldLetterbox=False\r\n\
                 ResolutionSizeX=1280\r\nResolutionSizeY=960\r\nLastUserConfirmedResolutionSizeX=1920\r\n";
        assert_eq!(ler_ajustes(t), Some(((1280, 960), true)));
        assert_eq!(ler_ajustes("ResolutionSizeX=0\nResolutionSizeY=0"), None);
    }

    /// Conta as jogadas de um vídeo de verdade refeito como se fosse de outras telas:
    /// `VALRECORD_CLIPE=... cargo test outras_telas_de_verdade -- --nocapture`.
    #[test]
    fn outras_telas_de_verdade() {
        let Some(clipe) = std::env::var_os("VALRECORD_CLIPE").map(std::path::PathBuf::from) else { return };
        let saturacao = std::env::var("VALRECORD_CLIPE_COR").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0);
        let conta = |v: &std::path::Path, t| crate::ff::achar_eventos(v, saturacao, t).unwrap().0.iter().map(|a| a.tipo).collect::<Vec<_>>();
        let certo = conta(&clipe, None);
        println!("original: {certo:?}");
        assert!(!certo.is_empty());
        let inteira = [0.0, 0.0, 1.0, 1.0];
        let saida = std::env::temp_dir().join(format!("valrecord-teste-tela-{}.mp4", std::process::id()));
        let so = std::env::var("VALRECORD_CLIPE_CASO").unwrap_or_default();
        for (nome, refeito, area, aspecto) in [
            ("4:3, interface pela altura", "crop=1440:1080:480:0", inteira, 4.0 / 3.0),
            ("4:3, interface pela largura", "pad=1920:1440:0:0,scale=1440:1080", inteira, 4.0 / 3.0),
            ("4:3, 16:9 espremido", "scale=1440:1080", inteira, 4.0 / 3.0),
            ("4:3 com barras", "crop=1440:1080:480:0,pad=1920:1080:240:0", [0.125, 0.0, 0.75, 1.0], 4.0 / 3.0),
            ("4:3 esticado", "crop=1440:1080:480:0,scale=1920:1080", inteira, 4.0 / 3.0),
            ("16:10, pela altura, 1440 linhas", "crop=1728:1080:192:0,scale=2304:1440", inteira, 1.6),
            ("21:9, interface na ponta", "pad=2580:1080:660:0", inteira, 2580.0 / 1080.0),
            ("21:9, 16:9 no meio", "pad=2580:1080:330:0", inteira, 2580.0 / 1080.0),
        ]
        .into_iter()
        .filter(|c| c.0.contains(&so))
        {
            let s = crate::ff::comando("ffmpeg", true)
                .args(["-v", "error", "-y", "-i"])
                .arg(&clipe)
                .args(["-an", "-vf", refeito, "-c:v", "libx264", "-preset", "ultrafast", "-crf", "16", "-g", "60", "-sc_threshold", "0"])
                .arg(&saida)
                .status()
                .unwrap();
            assert!(s.success(), "{nome}");
            let achou = conta(&saida, Some(Tela { area, aspecto }));
            println!("{nome}: {achou:?}");
            assert_eq!(achou, certo, "{nome}");
        }
        let _ = std::fs::remove_file(saida);
    }
}
