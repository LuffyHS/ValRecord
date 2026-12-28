//! Encontra as SUAS kills, mortes e assistências no kill feed.
//!
//! O Valorant põe uma moldura amarela em volta do jogador local:
//! - à esquerda, do lado verde, com vermelho à direita = kill sua;
//! - na ponta direita, do lado verde = morte sua;
//! - pequena, antes da linha de um colega = assistência sua.
//!
//! Não depende de nome, idioma, agente, arma ou skin. Roda durante a partida,
//! então cada quadro custa uma fração de milissegundo.

/// Região analisada, em coordenadas de um quadro 1920x1080.
pub const X: usize = 1300;
pub const Y: usize = 88;
pub const W: usize = 604;
pub const H: usize = 288;
/// Bytes de um quadro em planos G, B, R (`gbrp` do ffmpeg).
pub const BYTES: usize = W * H * 3;

/// Ponta direita das linhas do feed.
const FIM: usize = 600;
const ALTURA: std::ops::RangeInclusive<usize> = 31..=36;
const ALTURA_ASSIST: std::ops::RangeInclusive<usize> = 15..=20;

/// Recorte do kill feed em planos separados: o compilador vetoriza a varredura.
#[derive(Clone, Copy)]
pub struct Quadro<'a> {
    g: &'a [u8],
    b: &'a [u8],
    r: &'a [u8],
}

impl<'a> Quadro<'a> {
    pub fn novo(gbr: &'a [u8]) -> Self {
        let (g, resto) = gbr[..BYTES].split_at(W * H);
        let (b, r) = resto.split_at(W * H);
        Self { g, b, r }
    }
    #[inline]
    fn px(&self, x: usize, y: usize) -> (i32, i32, i32) {
        let i = y * W + x;
        (self.r[i] as i32, self.g[i] as i32, self.b[i] as i32)
    }
    /// Amarelo da moldura: vermelho e verde altos e quase iguais, azul bem menor.
    #[inline]
    fn amarelo(&self, x: usize, y: usize) -> bool {
        let (r, g, b) = self.px(x, y);
        r > 180 && g > 180 && r - b > 45 && g - b > 45 && (r - g).abs() <= 36
    }
    /// O mesmo amarelo numa linha de 1 a 2 pixels, que a compressão desbota.
    #[inline]
    fn amarelado(&self, x: usize, y: usize) -> bool {
        let (r, g, b) = self.px(x, y);
        r > 155 && g > 165 && r.min(g) - b >= 18 && (r - g).abs() <= 60
    }
    #[inline]
    fn verde(&self, x: usize, y: usize) -> bool {
        let (r, g, b) = self.px(x, y);
        g > 105 && g - r > 28 && g - b > 4 && b > 60
    }
    #[inline]
    fn vermelho(&self, x: usize, y: usize) -> bool {
        let (r, g, b) = self.px(x, y);
        r > 145 && r - g > 60 && r - b > 50
    }
    /// Quantos por cento de `xs` são amarelados, na melhor das duas linhas.
    /// As duas ficam por dentro da moldura: o cenário em volta não conta.
    fn borda(&self, xs: std::ops::Range<usize>, y: usize, z: usize) -> usize {
        let conta = |y: usize| xs.clone().filter(|&x| self.amarelado(x, y)).count();
        conta(y).max(conta(z)) * 100 / xs.len().max(1)
    }
    /// Há um retrato ali dentro? Um rosto varia muito; uma parede é lisa.
    fn retrato(&self, xs: std::ops::Range<usize>, ys: std::ops::Range<usize>) -> bool {
        let (mut n, mut s, mut s2) = (0i64, 0i64, 0i64);
        for y in ys.step_by(2) {
            for x in xs.clone().step_by(2) {
                let (r, g, b) = self.px(x, y);
                let l = ((2 * r + 5 * g + b) / 8) as i64;
                n += 1;
                s += l;
                s2 += l * l;
            }
        }
        // Desvio padrão acima de 20.
        n > 0 && n * s2 - s * s > 400 * n * n
    }
    /// A moldura é uma linha: por dentro dela o amarelo não pode dominar. Isso separa a
    /// moldura de uma parede clara vista através da linha de um colega.
    fn oca(&self, xs: std::ops::Range<usize>, ys: std::ops::Range<usize>, fraco: bool) -> bool {
        let (mut n, mut am) = (0, 0);
        for y in ys.step_by(2) {
            for x in xs.clone().step_by(2) {
                n += 1;
                am += self.amarelado(x, y) as usize;
            }
        }
        // Em 9 agentes medidos, nunca passou de 30%.
        am * 100 < n * if fraco { 40 } else { 55 }
    }
    /// Topo e base da moldura. A compressão come um pixel aqui e ali, então vale
    /// o maior alcance entre as colunas vizinhas.
    fn alcance(&self, xs: std::ops::RangeInclusive<usize>, topo: usize, alt: usize, max: usize, fraco: bool) -> (usize, usize) {
        let am = |x: usize, y: usize| if fraco { self.amarelado(x, y) } else { self.amarelo(x, y) };
        let (mut t, mut b) = (topo, topo + alt - 1);
        for x in xs {
            let (mut a, mut z) = (topo + alt / 2, topo + alt / 2);
            if !am(x, a) {
                continue;
            }
            while a > 0 && am(x, a - 1) {
                a -= 1;
            }
            while z + 1 < H && am(x, z + 1) {
                z += 1;
            }
            if z - a < max && b.max(z) - t.min(a) < max {
                t = t.min(a);
                b = b.max(z);
            }
        }
        (t, b)
    }
}

/// Desfaz a saturação aplicada na captura (o vibrance do monitor), para o
/// detector ver as cores originais do jogo. Só mexe no recorte analisado.
pub fn dessaturar(gbr: &mut [u8], saturacao: f64) {
    if saturacao <= 1.005 {
        return;
    }
    let k = (65536.0 / saturacao) as i32;
    let (g, resto) = gbr[..BYTES].split_at_mut(W * H);
    let (b, r) = resto.split_at_mut(W * H);
    for ((g, b), r) in g.iter_mut().zip(b).zip(r) {
        let (cr, cg, cb) = (*r as i32, *g as i32, *b as i32);
        let y = (13933 * cr + 46871 * cg + 4732 * cb) >> 16; // luma BT.709
        let volta = |c: i32| (y + (((c - y) * k) >> 16)).clamp(0, 255) as u8;
        (*r, *g, *b) = (volta(cr), volta(cg), volta(cb));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tipo {
    Kill,
    Morte,
    Assist,
    /// Momento marcado por você com o atalho, durante o jogo.
    Marca,
}

/// Aparência resumida de uma linha do feed, para reconhecê-la no quadro seguinte.
type Assinatura = [u8; 60];

#[derive(Debug, Clone, Copy)]
pub struct Linha {
    pub tipo: Tipo,
    pub y: i32,
    /// Onde a linha começa e onde o verde encontra o vermelho.
    pub esq: i32,
    pub meio: i32,
    assinatura: Assinatura,
}

/// Colunas amarelas de alto a baixo do quadro, numa passada só pela imagem.
#[derive(Clone, Copy)]
struct Colunas {
    /// Altura da coluna que passa por cada x, e quantos pixels dela são amarelo forte.
    alt: [u8; W],
    fortes: [u8; W],
}

/// Todas as linhas suas neste quadro, de cima para baixo.
pub fn linhas(q: Quadro) -> Vec<Linha> {
    let mut achadas: Vec<Linha> = Vec::new();
    let vazias = Colunas { alt: [0; W], fortes: [0; W] };
    // Dois jeitos de ver a mesma moldura: só o amarelo forte, que não se mistura com
    // paredes claras, e o amarelo fraco, que resiste à compressão e à cor do monitor.
    let (mut forte, mut fraca) = (vazias, vazias);
    let minimo = *ALTURA_ASSIST.start() as u8;
    for y in 0..=H {
        let (mut fim_forte, mut fim_fraca) = (vazias, vazias);
        let mut terminou = y == H;
        if y == H {
            (fim_forte, fim_fraca) = (forte, fraca);
        } else {
            let (r, g, b) = (&q.r[y * W..][..W], &q.g[y * W..][..W], &q.b[y * W..][..W]);
            for x in 0..W {
                let (r, g, b) = (r[x] as i16, g[x] as i16, b[x] as i16);
                let dif = r - g;
                let f = (r > 180) & (g > 180) & (r - b > 45) & (g - b > 45) & (dif <= 36) & (dif >= -36);
                let a = (r > 155) & (g > 165) & (r - b >= 18) & (g - b >= 18) & (dif <= 60) & (dif >= -60);
                let (m, n) = ((f as u8).wrapping_neg(), (a as u8).wrapping_neg()); // 0xff ou 0
                fim_forte.alt[x] = forte.alt[x] & !m;
                forte.alt[x] = forte.alt[x].saturating_add(1) & m;
                fim_fraca.alt[x] = fraca.alt[x] & !n;
                fim_fraca.fortes[x] = fraca.fortes[x] & !n;
                fraca.alt[x] = fraca.alt[x].saturating_add(1) & n;
                fraca.fortes[x] = fraca.fortes[x].saturating_add(f as u8) & n;
                terminou |= (fim_forte.alt[x] >= minimo) | (fim_fraca.alt[x] >= minimo);
            }
        }
        if !terminou {
            continue;
        }
        for x in 0..W {
            for (a, fraco) in [(fim_forte.alt[x], false), (fim_fraca.alt[x], true)] {
                // No amarelo fraco, a maior parte da coluna ainda precisa ser forte.
                if a < minimo || (fraco && fim_fraca.fortes[x] as u32 * 100 < a as u32 * 55) {
                    continue;
                }
                let a = a as usize;
                let topo = y - a.min(y);
                if ALTURA.contains(&a) {
                    conferir_grande(&q, x, topo, a, fraco, &mut achadas);
                } else if ALTURA_ASSIST.contains(&a) && !fraco {
                    conferir_assist(&q, x, topo, a, &mut achadas);
                }
            }
        }
    }
    achadas.sort_by_key(|l| l.y);
    achadas
}

fn repetida(achadas: &[Linha], topo: usize) -> bool {
    achadas.iter().any(|l| (l.y - topo as i32).abs() < 20)
}

fn conferir_grande(q: &Quadro, x: usize, topo: usize, alt: usize, fraco: bool, achadas: &mut Vec<Linha>) {
    if repetida(achadas, topo) {
        return;
    }
    let max = *ALTURA.end();
    // Kill: a moldura se estende para a direita, em cima e embaixo.
    if x + 120 < FIM {
        let (t, b) = q.alcance(x..=x + 4, topo, alt, max, fraco);
        let xs = x + 3..x + 47;
        let dentro = q.oca(xs.clone(), t + 4..b - 3, fraco);
        if q.borda(xs.clone(), t, t + 1) >= 65 && q.borda(xs.clone(), b, b - 1) >= 65 && dentro && q.retrato(xs, t + 4..b - 3) {
            if let Some(meio) = fronteira(q, x + 50, (x + 400).min(FIM - 45), t, b + 1 - t, false) {
                achadas.push(linha(q, Tipo::Kill, t, x, meio));
                return;
            }
        }
    }
    // Morte: a moldura se estende para a esquerda, e só na ponta da linha.
    if (FIM - 8..FIM + 3).contains(&x) {
        let (t, b) = q.alcance(x - 3..=x + 1, topo, alt, max, fraco);
        let xs = x - 46..x - 2;
        let dentro = q.oca(xs.clone(), t + 4..b - 3, fraco);
        if q.borda(xs.clone(), t, t + 1) >= 65 && q.borda(xs.clone(), b, b - 1) >= 65 && dentro && q.retrato(xs, t + 4..b - 3) {
            let alt = b + 1 - t;
            if let Some(meio) = fronteira(q, 60, x - 50, t, alt, true) {
                achadas.push(linha(q, Tipo::Morte, t, inicio(q, meio, t, alt), meio));
            }
        }
    }
}

fn conferir_assist(q: &Quadro, x: usize, topo: usize, alt: usize, achadas: &mut Vec<Linha>) {
    if x + 200 > FIM || topo + 34 > H || repetida(achadas, topo) {
        return;
    }
    let (t, b) = q.alcance(x..=x + 3, topo, alt, *ALTURA_ASSIST.end(), false);
    let xs = x + 2..x + 20;
    // O retrato pequeno tem meia altura: abaixo dele a moldura não continua.
    if q.borda(xs.clone(), t, t + 1) < 65 || q.borda(xs, b, b - 1) < 65 || q.borda(x..x + 14, b + 6, b + 7) > 30 {
        return;
    }
    // Logo depois vem a linha de um colega: verde de cima a baixo, e depois vermelho.
    let colega = (x + 16..x + 130).find(|&c| (t + 2..t + 32).filter(|&y| q.verde(c, y)).count() >= 24);
    if let Some(c) = colega {
        if let Some(meio) = fronteira(q, c + 40, FIM - 45, t, 34, false) {
            achadas.push(linha(q, Tipo::Assist, t, x, meio));
        }
    }
}

/// Onde o verde encontra o vermelho (ou o contrário, na morte). Perto dessa
/// divisa a linha é opaca, então o cenário atrás não atrapalha.
fn fronteira(q: &Quadro, de: usize, ate: usize, topo: usize, alt: usize, morte: bool) -> Option<usize> {
    if ate <= de + 20 {
        return None;
    }
    // Junto às bordas de cima e de baixo não há texto nem arma.
    let mut xs = [0usize; 6];
    let mut n = 0;
    for y in [topo + 3, topo + 4, topo + 5, topo + alt - 6, topo + alt - 5, topo + alt - 4] {
        let achou = (de + 10..ate - 10).rev().find(|&x| {
            let (a, b) = if morte { (x + 7, x - 7) } else { (x - 7, x + 7) };
            q.verde(a, y) && q.vermelho(b, y) && q.verde(if morte { a + 3 } else { a - 3 }, y) && q.vermelho(if morte { b - 3 } else { b + 3 }, y)
        });
        if let Some(x) = achou {
            xs[n] = x;
            n += 1;
        }
    }
    let v = &mut xs[..n];
    v.sort_unstable();
    let m = *v.get(n / 2)?;
    // Pelo menos metade das amostras no mesmo lugar.
    (v.iter().filter(|&&x| x.abs_diff(m) <= 6).count() >= 3).then_some(m)
}

/// Início da linha numa morte: até onde o interior difere do cenário logo acima e abaixo.
/// Serve só para recortar a imagem da lista.
fn inicio(q: &Quadro, meio: usize, topo: usize, alt: usize) -> usize {
    let (acima, abaixo) = (topo.saturating_sub(3), (topo + alt + 1).min(H - 1));
    let difere = |x: usize| {
        let d = |a: usize, b: usize| {
            let (p, o) = (q.px(x, a), q.px(x, b));
            (p.0 - o.0).abs() + (p.1 - o.1).abs() + (p.2 - o.2).abs()
        };
        d(topo + 2, acima).max(d(topo + alt - 3, abaixo)) > 45
    };
    let mut x = meio.saturating_sub(90);
    let mut falhas = 0;
    while x > 8 && falhas < 7 {
        x -= 1;
        falhas = if difere(x) { 0 } else { falhas + 1 };
    }
    x + falhas
}

fn linha(q: &Quadro, tipo: Tipo, topo: usize, esq: usize, meio: usize) -> Linha {
    let mut s = [0u8; 60];
    if tipo == Tipo::Morte {
        // Nome e arma de quem matou: o texto é branco puro, e o cenário nunca é.
        let x0 = meio.saturating_sub(208);
        for (i, v) in s.iter_mut().enumerate() {
            let (bx, by) = (x0 + i % 20 * 10, topo + 2 + i / 20 * 10);
            let branco = (0..100).filter(|k| {
                let (r, g, b) = q.px(bx + k % 10, (by + k / 10).min(H - 1));
                r.min(g).min(b) > 212
            });
            *v = (branco.count() * 2) as u8;
        }
    } else {
        // O retrato da vítima é opaco: 10 x 6 blocos dele identificam a linha.
        for (i, v) in s.iter_mut().enumerate() {
            let (bx, by) = (FIM - 56 + i % 10 * 5, topo + 2 + i / 10 * 5);
            let soma: i32 = (0..25)
                .map(|k| {
                    let (r, g, b) = q.px(bx + k % 5, (by + k / 5).min(H - 1));
                    2 * r + 5 * g + b
                })
                .sum();
            *v = (soma / 200) as u8;
        }
    }
    Linha { tipo, y: topo as i32, esq: esq as i32, meio: meio as i32, assinatura: s }
}

impl Linha {
    /// O gráfico "Erro de tiro" do HUD fica por cima da 4ª e da 5ª linhas.
    fn coberta(&self) -> bool {
        (96..=182).contains(&self.y)
    }
    fn mesma(&self, o: &Self, agora_mesmo: bool) -> bool {
        if self.tipo != o.tipo || (self.meio - o.meio).abs() > 7 {
            return false;
        }
        // Na morte, `esq` é estimado; nas outras é a borda exata da moldura. Sobre uma
        // parede clara, porém, a borda achada pode ser a do outro lado do retrato: aí só
        // o rosto da vítima, praticamente idêntico e visto há 1 segundo, confirma.
        if self.tipo != Tipo::Morte && (self.esq - o.esq).abs() > 4 {
            return agora_mesmo && self.semelhanca(o) > 0.88;
        }
        self.semelhanca(o) > 0.62 || (self.tipo != Tipo::Morte && (self.coberta() || o.coberta()))
    }
    fn mesmo_lugar(&self, o: &Self) -> bool {
        self.tipo == o.tipo && (self.y - o.y).abs() <= 2 && (self.esq - o.esq).abs() <= 2 && (self.meio - o.meio).abs() <= 4
    }
    /// Correlação entre as assinaturas. Ignora tinta uniforme por cima, como a
    /// vinheta vermelha que aparece quando você toma dano.
    fn semelhanca(&self, o: &Self) -> f32 {
        let media = |s: &Assinatura| s.iter().map(|&v| v as f32).sum::<f32>() / 60.0;
        let (ma, mb) = (media(&self.assinatura), media(&o.assinatura));
        let (mut ab, mut aa, mut bb) = (0f32, 1e-3f32, 1e-3f32);
        for (&a, &b) in self.assinatura.iter().zip(&o.assinatura) {
            let (a, b) = (a as f32 - ma, b as f32 - mb);
            ab += a * b;
            aa += a * a;
            bb += b * b;
        }
        ab / (aa * bb).sqrt()
    }
}

struct Rastro {
    linha: Linha,
    nasceu: f64,
    visto: f64,
}

/// Transforma linhas vistas em vários quadros em eventos únicos.
#[derive(Default)]
pub struct Contador {
    ativos: Vec<Rastro>,
}

impl Contador {
    /// Uma linha some do feed poucos segundos depois; passou disso, é outra.
    const VIDA: f64 = 9.0;
    const SUMIU: f64 = 3.2;
    /// Antes disso nenhuma linha some.
    const MINIMO: f64 = 4.5;

    /// Devolve as linhas que apareceram agora, de cima para baixo.
    pub fn quadro(&mut self, t: f64, linhas: &[Linha]) -> Vec<Linha> {
        self.ativos.retain(|a| t - a.visto <= Self::SUMIU && t - a.nasceu <= Self::VIDA);
        let antigos = self.ativos.len();
        let mut usado = vec![false; antigos];
        let mut par = vec![None; linhas.len()];
        for (l, par) in linhas.iter().zip(&mut par) {
            // O feed é uma fila: a linha fica parada ou sobe, e nunca ultrapassa outra.
            *par = (0..antigos).find(|&i| {
                let a = &self.ativos[i];
                !usado[i] && a.linha.mesma(l, t - a.visto <= 1.3) && l.y <= a.linha.y + 12
            });
            if let Some(i) = *par {
                usado[i] = true;
            }
        }
        // Algo cobriu o rosto da vítima (a transição de fim de partida, por exemplo). No
        // mesmo lugar, com a mesma forma, e cedo demais para a anterior ter sumido: é ela.
        for (l, par) in linhas.iter().zip(&mut par).filter(|(_, p)| p.is_none()) {
            *par = (0..antigos).find(|&i| {
                let a = &self.ativos[i];
                !usado[i] && a.linha.mesmo_lugar(l) && t - a.visto <= 1.3 && t - a.nasceu <= Self::MINIMO
            });
            if let Some(i) = *par {
                usado[i] = true;
            }
        }
        let mut novas = Vec::new();
        for (l, par) in linhas.iter().zip(par) {
            match par {
                // Coberta, a aparência guardada continua sendo a de antes.
                Some(i) => {
                    let assinatura = if self.ativos[i].linha.semelhanca(l) > 0.62 { l.assinatura } else { self.ativos[i].linha.assinatura };
                    self.ativos[i].linha = Linha { assinatura, ..*l };
                    self.ativos[i].visto = t;
                }
                None => {
                    novas.push(*l);
                    self.ativos.push(Rastro { linha: *l, nasceu: t, visto: t });
                }
            }
        }
        novas
    }
}

/// Recorte da linha do kill feed em BMP, para a lista de eventos.
pub fn recorte(q: Quadro, l: &Linha) -> Vec<u8> {
    let x0 = (l.esq - if l.tipo == Tipo::Morte { 1 } else { 10 }).clamp(0, FIM as i32 - 40) as usize;
    let y0 = (l.y - 1).max(0) as usize;
    let (w, h) = (FIM + 1 - x0, 36.min(H - y0));
    let passo = (w * 3).div_ceil(4) * 4;
    let mut b = Vec::with_capacity(54 + passo * h);
    b.extend(b"BM");
    b.extend((54 + (passo * h) as u32).to_le_bytes());
    b.extend([0, 0, 0, 0, 54, 0, 0, 0, 40, 0, 0, 0]);
    b.extend((w as i32).to_le_bytes());
    b.extend((-(h as i32)).to_le_bytes()); // negativo: de cima para baixo
    b.extend([1, 0, 24, 0]);
    b.extend([0; 24]);
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            let i = y * W + x;
            b.extend([q.b[i], q.g[i], q.r[i]]);
        }
        b.resize(b.len() + passo - w * 3, 0);
    }
    b
}

/// Junta eventos próximos em trechos (início, fim, quantidade).
pub fn trechos(eventos: &[f64], antes: f64, depois: f64, duracao: f64) -> Vec<(f64, f64, usize)> {
    let mut out: Vec<(f64, f64, usize)> = Vec::new();
    for &k in eventos {
        let (a, b) = ((k - antes).max(0.0), (k + depois).min(duracao));
        match out.last_mut() {
            Some(u) if a <= u.1 => {
                u.1 = b;
                u.2 += 1;
            }
            _ => out.push((a, b, 1)),
        }
    }
    out
}

#[cfg(test)]
pub mod testes {
    use super::*;

    /// Lê de volta um recorte salvo: largura, altura e os pixels (R, G, B).
    fn ler_recorte(b: &[u8]) -> Option<(usize, usize, Vec<[u8; 3]>)> {
        let n = |i: usize| Some(i32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
        let (w, h) = (n(18)? as usize, n(22)?.unsigned_abs() as usize);
        let passo = (w * 3).div_ceil(4) * 4;
        if !b.starts_with(b"BM") || w == 0 || w > W || h > H || b.len() < 54 + passo * h {
            return None;
        }
        let linhas = b[54..].chunks(passo).take(h);
        Some((w, h, linhas.flat_map(|l| l[..w * 3].chunks(3).map(|p| [p[2], p[1], p[0]])).collect()))
    }

    const AM: [u8; 3] = [230, 233, 124];
    const VD: [u8; 3] = [105, 190, 165];
    const VM: [u8; 3] = [235, 85, 85];

    /// Um kill feed desenhado à mão, para testar sem vídeo.
    pub struct Tela(pub Vec<u8>);
    impl Tela {
        pub fn nova(fundo: [u8; 3]) -> Self {
            let mut t = Self(vec![0; BYTES]);
            t.pinta(0..W, 0..H, fundo);
            t
        }
        fn pinta(&mut self, xs: std::ops::Range<usize>, ys: std::ops::Range<usize>, c: [u8; 3]) {
            for y in ys {
                for x in xs.clone() {
                    let i = y * W + x;
                    self.0[i] = c[1];
                    self.0[W * H + i] = c[2];
                    self.0[2 * W * H + i] = c[0];
                }
            }
        }
        fn retrato(&mut self, x: usize, y: usize, tom: u8) {
            let d = tom as usize % 17;
            self.pinta(x + 4 + d..x + 26 + d, y + 6..y + 30, [tom, tom / 2, tom / 3]);
            self.pinta(x + 30 - d..x + 38 - d, y + 8 + d..y + 14 + d, [20, 20, 20]);
        }
        pub fn linha(&mut self, y: usize, esq: usize, meio: usize, tipo: Option<Tipo>, tom: u8) {
            let (a, b) = if tipo == Some(Tipo::Morte) { (VM, VD) } else { (VD, VM) };
            self.pinta(esq..meio, y..y + 34, a);
            self.pinta(meio..600, y..y + 34, b);
            match tipo {
                Some(Tipo::Kill) => {
                    self.pinta(esq..esq + 50, y..y + 34, AM);
                    self.pinta(esq..meio, y..y + 2, AM);
                    self.pinta(esq..meio, y + 32..y + 34, AM);
                    self.pinta(esq + 4..esq + 46, y + 3..y + 31, [40, 40, 90]);
                    self.retrato(552, y, tom);
                }
                Some(Tipo::Morte) => {
                    self.pinta(550..600, y..y + 34, AM);
                    self.pinta(meio..600, y..y + 2, AM);
                    self.pinta(meio..600, y + 32..y + 34, AM);
                    self.pinta(554..596, y + 3..y + 31, [40, 40, 90]);
                    self.retrato(esq, y, tom);
                }
                Some(Tipo::Assist) => {
                    self.pinta(esq - 40..esq - 8, y..y + 18, AM);
                    self.pinta(esq - 35..esq - 10, y + 3..y + 15, [40, 40, 90]);
                    self.retrato(552, y, tom);
                }
                _ => self.retrato(552, y, tom),
            }
        }
        pub fn ver(&self) -> Vec<Linha> {
            linhas(Quadro::novo(&self.0))
        }
    }

    fn tipos(l: &[Linha]) -> Vec<Tipo> {
        l.iter().map(|l| l.tipo).collect()
    }

    #[test]
    fn separa_kill_morte_assistencia_e_colega() {
        let mut t = Tela::nova([40, 40, 40]);
        t.linha(8, 250, 480, Some(Tipo::Kill), 200);
        t.linha(47, 250, 480, None, 90);
        t.linha(86, 260, 500, Some(Tipo::Morte), 150);
        t.linha(125, 300, 470, Some(Tipo::Assist), 220);
        let l = t.ver();
        assert_eq!(tipos(&l), [Tipo::Kill, Tipo::Morte, Tipo::Assist]);
        assert_eq!((l[0].y, l[0].esq), (8, 250));
    }

    #[test]
    fn parede_amarela_ao_lado_de_colega_nao_e_kill() {
        // Caso real de 24/12: faixa amarela do cenário encostada na linha da Clove.
        let mut t = Tela::nova([200, 178, 112]);
        t.pinta(240..262, 60..94, [236, 214, 140]);
        t.linha(60, 262, 480, None, 90);
        assert!(t.ver().is_empty());
        // Outro caso real: a faixa longe da linha, com parede lisa no meio.
        t.pinta(63..67, 60..94, [246, 219, 135]);
        assert!(t.ver().is_empty());
        // E nem com o amarelo exato da moldura.
        t.pinta(240..262, 60..94, AM);
        assert!(t.ver().is_empty());
    }

    #[test]
    fn kill_sobre_fundo_amarelo_ainda_conta() {
        let mut t = Tela::nova([200, 178, 112]);
        t.linha(47, 280, 480, Some(Tipo::Kill), 200);
        assert_eq!(tipos(&t.ver()), [Tipo::Kill]);
    }

    /// Pedaço de um quadro real: 384 x 50 pixels, a partir de x = 220.
    fn amostra(gbr: &[u8], y0: usize) -> Vec<Linha> {
        let mut t = Tela::nova([0, 0, 0]);
        for p in 0..3 {
            for y in 0..50 {
                let de = (p * 50 + y) * 384;
                t.0[p * W * H + (y0 + y) * W + 220..][..384].copy_from_slice(&gbr[de..de + 384]);
            }
        }
        t.ver()
    }

    #[test]
    fn moldura_fina_e_desbotada_ainda_conta() {
        // 24/12, com a cor do monitor aplicada e desfeita. O retrato do Yoru deixa só uma
        // coluna de amarelo, e a ponta de baixo dela desbota.
        assert_eq!(tipos(&amostra(include_bytes!("amostras/yoru.gbr"), 40)), [Tipo::Kill]);
    }

    #[test]
    fn parede_clara_atras_da_linha_do_colega_nao_e_kill() {
        // 24/12: a linha é translúcida, e uma parede laranja a deixa amarelada.
        assert!(amostra(include_bytes!("amostras/colega.gbr"), 155).is_empty());
    }

    #[test]
    fn linha_que_sobe_conta_uma_vez() {
        let mut c = Contador::default();
        let mut a = Tela::nova([30, 30, 30]);
        a.linha(86, 250, 480, Some(Tipo::Kill), 200);
        assert_eq!(c.quadro(0.0, &a.ver()).len(), 1);
        // Subiu, o fundo clareou e entrou outra vítima embaixo.
        let mut b = Tela::nova([190, 190, 230]);
        b.linha(47, 250, 480, Some(Tipo::Kill), 200);
        b.linha(86, 252, 481, Some(Tipo::Kill), 60);
        let n = c.quadro(1.0, &b.ver());
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].y, 86);
        assert!(c.quadro(2.0, &b.ver()).is_empty());
    }

    #[test]
    fn transicao_de_fim_de_partida_nao_conta_de_novo() {
        let mut c = Contador::default();
        let mut a = Tela::nova([30, 30, 30]);
        a.linha(86, 255, 480, Some(Tipo::Kill), 200);
        assert_eq!(c.quadro(0.0, &a.ver()).len(), 1);
        assert!(c.quadro(1.0, &a.ver()).is_empty());
        // Um losango escuro cobre o rosto da vítima.
        a.pinta(540..604, 60..130, [18, 28, 38]);
        assert_eq!(tipos(&a.ver()), [Tipo::Kill]);
        assert!(c.quadro(2.0, &a.ver()).is_empty());
    }

    #[test]
    fn mesma_vitima_duas_vezes_conta_duas() {
        let mut c = Contador::default();
        let mut a = Tela::nova([30, 30, 30]);
        a.linha(8, 250, 480, Some(Tipo::Kill), 200);
        c.quadro(0.0, &a.ver());
        a.linha(47, 250, 480, Some(Tipo::Kill), 200);
        assert_eq!(c.quadro(1.0, &a.ver()).len(), 1);
        assert!(c.quadro(2.0, &a.ver()).is_empty());
    }

    #[test]
    fn dessaturar_devolve_a_cor_original() {
        let mut t = Tela::nova([200, 178, 112]);
        t.linha(8, 250, 480, Some(Tipo::Kill), 200);
        let original = t.0.clone();
        // Aplica o vibrance como o driver faz: croma vezes 1,9 em volta do luma.
        for i in 0..W * H {
            let (g, b, r) = (original[i] as f64, original[W * H + i] as f64, original[2 * W * H + i] as f64);
            let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            for (k, c) in [(0, g), (1, b), (2, r)] {
                t.0[k * W * H + i] = (y + (c - y) * 1.9).round().clamp(0.0, 255.0) as u8;
            }
        }
        dessaturar(&mut t.0, 1.9);
        let amarelo = 10 * W + 251;
        assert!(t.0[amarelo].abs_diff(original[amarelo]) <= 2);
        assert_eq!(tipos(&t.ver()), [Tipo::Kill]);
    }

    #[test]
    fn recorte_e_um_bmp_valido() {
        let mut t = Tela::nova([30, 30, 30]);
        t.linha(8, 250, 480, Some(Tipo::Kill), 200);
        let b = recorte(Quadro::novo(&t.0), &t.ver()[0]);
        assert_eq!(&b[..2], b"BM");
        assert_eq!(u32::from_le_bytes(b[2..6].try_into().unwrap()) as usize, b.len());
        let (w, h, px) = ler_recorte(&b).unwrap();
        assert_eq!((w, h, px.len()), (361, 36, 361 * 36));
        // A moldura amarela começa 10 pixels depois da borda.
        assert_eq!((px[w * 18 + 9], px[w * 18 + 10]), ([30, 30, 30], AM));
        assert!(ler_recorte(&b[..500]).is_none() && ler_recorte(b"").is_none());
    }

    #[test]
    fn multikill_vira_um_trecho() {
        let t = trechos(&[10.0, 15.0, 100.0], 8.0, 4.0, 200.0);
        assert_eq!(t, vec![(2.0, 19.0, 2), (92.0, 104.0, 1)]);
    }
}
