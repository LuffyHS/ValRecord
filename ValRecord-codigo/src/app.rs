//! Estado do app, biblioteca de vídeos e ações.
use crate::config::{dados, salvar_json, Config, Cor, Limpeza};
use crate::detector::{self, Tipo};
use crate::gravador::Encoder;
use crate::melhores::{clipes, feitos, tem_rounds, Feito};
use crate::montador::Montador;
use crate::partida::Atual;
use crate::enviar::{self, Lugar};
use crate::tela::{self, Tela};
use crate::vertical::{self, Formato};
use crate::{ff, igualar, mp4, registro};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Serialize, Deserialize)]
pub struct Evento {
    pub t: f64,
    pub tipo: Tipo,
    /// Número do recorte do kill feed.
    pub img: Option<usize>,
    pub round: Option<u32>,
}

/// A partida de onde o vídeo saiu.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Resumo {
    pub mapa: Option<String>,
    pub agente: Option<String>,
    /// Só quando não é uma partida comum (mata-mata, por exemplo).
    pub modo: Option<String>,
    pub kills: u32,
    pub mortes: u32,
    pub assists: u32,
    pub venceu: Option<bool>,
    pub rounds: Option<u32>,
    /// Média de FPS medida pelo próprio jogo.
    pub fps: Option<f64>,
    /// Quando a partida começou, em segundos Unix. Não havia até a 0.8.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inicio: Option<u64>,
}

/// O que o app sabe de um vídeo. Fica num arquivo por vídeo, na pasta interna.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Ficha {
    /// `None` = ainda não procurou as kills neste vídeo.
    pub eventos: Option<Vec<Evento>>,
    /// Começo e fim de cada jogada, no vídeo de destaques.
    pub jogadas: Vec<(f64, f64)>,
    /// De que partida veio cada jogada, quando o vídeo junta várias.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub origens: Vec<String>,
    /// Quando cada round começou, na partida inteira.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rounds: Vec<f64>,
    pub partida: Option<Resumo>,
    pub favorito: bool,
    /// Saturação já aplicada na imagem (0 = nenhuma).
    pub saturacao: f64,
    /// Como o jogo aparece no vídeo. Nada se é 16:9 de ponta a ponta.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tela: Option<Tela>,
    /// Quando foi para a lixeira, em segundos Unix.
    pub apagado: Option<u64>,
    /// Os clipes deste vídeo de destaques já foram feitos. Se você apagar um, ele não volta.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub com_clipes: bool,
    /// As jogadas que já entraram neste vídeo das melhores da semana.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub chaves: Vec<String>,
}

#[derive(Serialize)]
pub struct Video {
    pub id: String,
    pub nome: String,
    pub tipo: &'static str,
    pub lixeira: bool,
    pub bytes: u64,
    /// Data em segundos Unix.
    pub data: u64,
    pub duracao: f64,
    /// Double kill, 3K, 4K e Ace.
    pub feitos: Vec<Feito>,
    #[serde(flatten)]
    pub ficha: Ficha,
}

#[derive(Default, Serialize, Clone)]
pub struct Aviso {
    pub erro: Option<String>,
    pub info: Option<String>,
    pub tarefa: Option<String>,
}

/// A partida que está sendo gravada agora.
#[derive(Default, Serialize, Clone)]
pub struct AoVivo {
    pub mapa: Option<String>,
    pub agente: Option<String>,
    pub round: usize,
    pub kills: u32,
    pub mortes: u32,
    pub assists: u32,
}

/// Tudo que uma gravação produziu.
pub struct Gravacao {
    pub montador: Montador,
    pub vistos: Vec<(f64, Tipo, Option<Vec<u8>>)>,
    /// O disco encheu no meio, por exemplo. O que já foi escrito continua valendo.
    pub erro: Option<anyhow::Error>,
}

#[derive(Clone)]
struct Arquivo {
    caminho: PathBuf,
    tipo: &'static str,
    lixeira: bool,
}

const PASTAS: [(&str, &str); 6] = [
    ("Destaques", "destaque"),
    ("Clipes", "clipe"),
    ("Partidas", "partida"),
    ("Melhores", "melhores"),
    ("Verticais", "vertical"),
    ("Para enviar", "envio"),
];
const DIA: u64 = 86400;

/// O nível de cor da placa, lido com o jogo em foco.
#[derive(Default)]
struct CorNoJogo {
    nivel: Option<f64>,
    em_foco_desde: Option<Instant>,
    lida: Option<Instant>,
}

pub struct App {
    config: Mutex<Config>,
    /// Uma mudança de ajustes por vez.
    mudando: Mutex<()>,
    aviso: Mutex<Aviso>,
    gravando: Mutex<Option<Instant>>,
    ao_vivo: Mutex<AoVivo>,
    marcas: Mutex<Vec<f64>>,
    total_marcas: AtomicU64,
    cor_no_jogo: Mutex<CorNoJogo>,
    /// Um trabalho pesado por vez.
    trabalho: Mutex<()>,
    /// Um clipe por vez: dois pedidos juntos não escolhem o mesmo nome.
    cortando: Mutex<()>,
    /// `Some(None)` = testou e nenhum funcionou.
    enc: Mutex<Option<Option<Encoder>>>,
    /// Duração de cada arquivo, para não abrir todos a cada listagem.
    duracoes: Mutex<HashMap<(PathBuf, u64), f64>>,
    /// Muda quando a lista de vídeos muda.
    pub lista: AtomicU64,
    /// Vídeo que a interface deve abrir (o aviso da bandeja foi clicado).
    pub mostrar: Mutex<Option<String>>,
    pub jogo_aberto: AtomicBool,
    /// A cor escolhida, ou a do monitor, mudou: quem está gravando troca na hora.
    pub cor_mudou: AtomicBool,
    pub iniciar: AtomicBool,
    pub parar: AtomicBool,
    saindo: AtomicBool,
}

/// FNV-1a: estável entre versões, ao contrário do hash padrão do Rust.
fn id_de(chave: &str) -> String {
    let h = chave.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    format!("{h:016x}")
}

/// Tira do nome o que o Windows não aceita. Da segunda vez em diante, ele leva um número.
fn nome_de_arquivo(base: &str, vez: u32) -> String {
    let base: String = base.chars().filter(|c| !r#"<>:"/\|?*"#.contains(*c) && !c.is_control()).take(120).collect();
    let base = match base.trim().trim_end_matches('.') {
        "" => "clipe",
        b => b,
    };
    if vez == 1 { format!("{base}.mp4") } else { format!("{base} {vez}.mp4") }
}
/// Um nome que não se repete em nenhuma das pastas.
pub fn nome_livre(pastas: &[PathBuf], base: &str) -> PathBuf {
    let livre = |n: &String| pastas.iter().all(|p| !p.join(n).exists());
    pastas[0].join((1..).map(|vez| nome_de_arquivo(base, vez)).find(livre).unwrap())
}

/// O nome do vídeo, sem o tipo na frente.
fn nome_curto(p: &Path) -> String {
    let n = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    ["Destaques - ", "Clipe - ", "Partida - ", "Gravação - "].iter().find_map(|t| n.strip_prefix(t)).map(String::from).unwrap_or(n)
}
fn relogio(s: f64) -> String {
    let s = s as u64;
    if s >= 3600 {
        format!("{}h{:02}m{:02}s", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}m{:02}s", s / 60, s % 60)
    }
}
fn agora() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
fn data_do_arquivo(p: &Path) -> Result<u64> {
    Ok(p.metadata()?.modified()?.duration_since(UNIX_EPOCH)?.as_secs())
}
/// O round de um instante, pelos começos de cada um.
fn round_em(rounds: &[f64], t: f64) -> Option<u32> {
    (!rounds.is_empty()).then(|| rounds.iter().filter(|r| **r <= t).count().max(1) as u32)
}
fn conta(ev: &[Evento], t: Tipo) -> u32 {
    ev.iter().filter(|e| e.tipo == t).count() as u32
}

/// O instante mais interessante para a capa: a última kill da jogada com mais kills.
fn capa(f: &Ficha) -> Option<f64> {
    let kills: Vec<f64> = f.eventos.iter().flatten().filter(|e| matches!(e.tipo, Tipo::Kill | Tipo::Marca)).map(|e| e.t).collect();
    let dentro = |j: &(f64, f64)| kills.iter().filter(|k| j.0 <= **k && **k < j.1).count();
    let melhor = f.jogadas.iter().enumerate().max_by_key(|(i, j)| (dentro(j), usize::MAX - i)).map(|(_, j)| *j);
    match melhor {
        Some(j) => kills.iter().rfind(|k| j.0 <= **k && **k < j.1).copied(),
        None => kills.first().copied(),
    }
}

impl App {
    pub fn novo() -> Self {
        // Formato das versões até a 0.4, que ninguém mais lê.
        let _ = std::fs::remove_dir_all(dados().join("analises"));
        Self {
            config: Mutex::new(Config::ler()),
            mudando: Mutex::new(()),
            aviso: Default::default(),
            gravando: Default::default(),
            ao_vivo: Default::default(),
            marcas: Default::default(),
            total_marcas: AtomicU64::new(0),
            cor_no_jogo: Default::default(),
            trabalho: Mutex::new(()),
            cortando: Mutex::new(()),
            enc: Default::default(),
            duracoes: Default::default(),
            lista: AtomicU64::new(1),
            mostrar: Default::default(),
            jogo_aberto: AtomicBool::new(false),
            cor_mudou: AtomicBool::new(false),
            iniciar: AtomicBool::new(false),
            parar: AtomicBool::new(false),
            saindo: AtomicBool::new(false),
        }
    }
    pub fn config(&self) -> Config {
        self.config.lock().unwrap().clone()
    }
    /// Muda só os ajustes que vieram em `novos`: duas mudanças seguidas não se atropelam.
    /// Devolve como eles eram e como ficaram.
    pub fn mudar_config(&self, novos: &serde_json::Value) -> Result<(Config, Config)> {
        let _uma = self.mudando.lock().unwrap_or_else(|e| e.into_inner());
        let antes = self.config();
        let mut j = serde_json::to_value(&antes)?;
        for (k, v) in novos.as_object().into_iter().flatten() {
            if let Some(x) = j.get_mut(k) {
                *x = v.clone();
            }
        }
        let c = serde_json::from_value::<Config>(j)?.validar();
        if c.pasta != antes.pasta {
            std::fs::create_dir_all(&c.pasta).context("não consegui criar essa pasta")?;
        }
        let (velhos, novos) = ([&*antes.atalho_marcar, &*antes.atalho_gravar], [&*c.atalho_marcar, &*c.atalho_gravar]);
        if velhos != novos {
            crate::atalhos::trocar(velhos, novos).map_err(anyhow::Error::msg)?;
        }
        if let Err(e) = c.salvar() {
            let _ = crate::atalhos::trocar(novos, velhos); // o que não foi salvo não fica valendo
            return Err(e);
        }
        *self.config.lock().unwrap() = c.clone();
        if (antes.cor, antes.cor_pct) != (c.cor, c.cor_pct) {
            self.cor_mudou.store(true, SeqCst);
        }
        self.mudou();
        Ok((antes, c))
    }
    /// Uma falha não fica valendo: logo que o PC liga, o driver pode não estar pronto.
    pub fn encoder(&self) -> Option<Encoder> {
        if let Some(Some(e)) = *self.enc.lock().unwrap() {
            return Some(e);
        }
        let e = Encoder::detectar();
        *self.enc.lock().unwrap() = Some(e);
        crate::registro::anotar(&format!("encoder: {}", e.map_or("nenhum", Encoder::nome)));
        e
    }
    pub fn encoder_nome(&self) -> Option<&'static str> {
        self.enc.lock().unwrap().map(|e| e.map_or("nenhum", Encoder::nome))
    }
    pub fn mudou(&self) {
        self.lista.fetch_add(1, SeqCst);
    }

    // ---------- avisos ----------

    pub fn erro(&self, m: &str) {
        crate::registro::anotar(&format!("erro: {m}"));
        self.aviso.lock().unwrap().erro = Some(m.to_string());
    }
    pub fn info(&self, m: &str) {
        self.aviso.lock().unwrap().info = Some(m.to_string());
    }
    pub fn limpar_erro(&self) {
        let mut a = self.aviso.lock().unwrap();
        (a.erro, a.info) = (None, None);
    }
    pub fn aviso(&self) -> Aviso {
        self.aviso.lock().unwrap().clone()
    }

    // ---------- gravação ----------

    pub fn comecou(&self, t: Instant) {
        self.marcas.lock().unwrap().clear();
        self.total_marcas.store(0, SeqCst);
        *self.ao_vivo.lock().unwrap() = AoVivo::default();
        *self.gravando.lock().unwrap() = Some(t);
    }
    pub fn terminou(&self) {
        *self.gravando.lock().unwrap() = None;
    }
    pub fn segundos_gravando(&self) -> Option<u64> {
        self.gravando.lock().unwrap().map(|t| t.elapsed().as_secs())
    }
    pub fn anotar_partida(&self, a: Option<&Atual>) {
        let Some(a) = a else { return };
        let mut v = self.ao_vivo.lock().unwrap();
        (v.mapa, v.agente, v.round) = (Some(a.mapa()), a.agente(), a.rounds.len());
    }
    pub fn contar(&self, t: Tipo) {
        let mut v = self.ao_vivo.lock().unwrap();
        match t {
            Tipo::Kill => v.kills += 1,
            Tipo::Morte => v.mortes += 1,
            Tipo::Assist => v.assists += 1,
            Tipo::Marca => {}
        }
    }
    pub fn ao_vivo(&self) -> AoVivo {
        self.ao_vivo.lock().unwrap().clone()
    }
    /// Marca o momento atual da gravação. Falso se não estiver gravando.
    pub fn marcar(&self) -> bool {
        let Some(t) = *self.gravando.lock().unwrap() else { return false };
        self.marcas.lock().unwrap().push(t.elapsed().as_secs_f64());
        self.total_marcas.fetch_add(1, SeqCst);
        true
    }
    pub fn tirar_marcas(&self) -> Vec<f64> {
        std::mem::take(&mut self.marcas.lock().unwrap())
    }
    pub fn total_marcas(&self) -> u64 {
        self.total_marcas.load(SeqCst)
    }

    /// Com o jogo em foco há alguns segundos, o nível da placa é exatamente o que você vê.
    /// (O vibranceGUI só liga a cor com o jogo em foco.) Lê de vez em quando e guarda.
    pub fn ver_cor(&self, jogo: isize) {
        let mut v = self.cor_no_jogo.lock().unwrap();
        if !crate::janela::em_foco(jogo) {
            v.em_foco_desde = None;
            return;
        }
        let desde = *v.em_foco_desde.get_or_insert_with(Instant::now);
        let intervalo = if desde.elapsed().as_secs() < 60 { 5 } else { 60 };
        if desde.elapsed().as_secs() < 6 || v.lida.is_some_and(|t| t.elapsed().as_secs() < intervalo) {
            return;
        }
        v.lida = Some(Instant::now());
        let n = crate::cor::nivel_da_placa();
        if n.is_some() && n != v.nivel {
            crate::registro::anotar(&format!("cor com o jogo em foco: {:.0}%", 50.0 + 50.0 * n.unwrap()));
            v.nivel = n;
            self.cor_mudou.store(true, SeqCst);
        }
    }
    /// Nível do Digital Vibrance que o seu monitor mostra durante o jogo, de 0 a 1.
    pub fn nivel_no_jogo(&self) -> f64 {
        let visto = self.cor_no_jogo.lock().unwrap().nivel;
        let gui = || crate::cor::nivel_do_vibrance_gui().filter(|_| crate::janela::aberto("vibranceGUI.exe"));
        visto.or_else(gui).or_else(crate::cor::nivel_da_placa).unwrap_or(0.0)
    }
    /// Quanto a cor do jogo é multiplicada na gravação (1 = original).
    pub fn saturacao(&self) -> f64 {
        let c = self.config();
        1.0 + match c.cor {
            Cor::Original => 0.0,
            Cor::Fixa => (c.cor_pct as f64 - 50.0) / 50.0,
            Cor::Monitor => self.nivel_no_jogo(),
        }
    }

    /// Anota a cor já aplicada num arquivo que começa a ser gravado, para o caso de a
    /// gravação ser interrompida.
    pub fn comecou_arquivo(&self, p: &Path, saturacao: f64, tela: Option<Tela>) {
        let _ = self.salvar_ficha(&self.id_do_caminho(p), &Ficha { saturacao, tela, ..Default::default() });
    }
    pub fn terminou_arquivo(&self, p: &Path) {
        let _ = std::fs::remove_file(dados().join("videos").join(format!("{}.json", self.id_do_caminho(p))));
    }

    /// Entrega o vídeo da partida. Aqui só se dá nome e ficha a um arquivo que já está
    /// completo; o que demora fica para depois.
    pub fn publicar(self: &Arc<Self>, g: Gravacao, partida: Option<Atual>, inicio: f64, durou: f64, saturacao: f64, tela: Option<Tela>) -> Result<()> {
        let c = self.config();
        let (m, vistos) = (g.montador, g.vistos);
        let modo = partida.as_ref().and_then(|p| p.modo());
        let com_rounds = partida.as_ref().filter(|p| tem_rounds(&Resumo { modo: modo.clone(), rounds: Some(p.rounds.len() as u32), ..Default::default() }));
        let rounds: Vec<f64> = com_rounds.map_or(vec![], |p| p.rounds.iter().map(|r| r - inicio).collect());
        let todos: Vec<Evento> = vistos.iter().enumerate().map(|(i, v)| Evento { t: v.0, tipo: v.1, img: v.2.as_ref().map(|_| i), round: round_em(&rounds, v.0) }).collect();
        let no_destaque: Vec<Evento> = todos.iter().filter_map(|e| Some(Evento { t: m.no_destaque(e.t)?, ..e.clone() })).collect();
        let resumo = Resumo {
            mapa: partida.as_ref().map(|p| p.mapa()),
            agente: partida.as_ref().and_then(|p| p.agente()),
            modo,
            kills: conta(&todos, Tipo::Kill),
            mortes: conta(&todos, Tipo::Morte),
            assists: conta(&todos, Tipo::Assist),
            venceu: partida.as_ref().and_then(|p| p.venceu()),
            rounds: partida.as_ref().map(|p| p.rounds.len() as u32),
            fps: partida.as_ref().and_then(|p| p.fps()),
            inicio: partida.as_ref().map(|p| p.rounds[0] as u64),
        };
        let quando = chrono::Local::now().format("%Y-%m-%d %Hh%M").to_string();
        let onde: Vec<&str> = [&resumo.agente, &resumo.mapa].into_iter().flatten().map(|s| s.as_str()).collect();
        let (cego, jogadas) = (m.cego, m.jogadas());
        let base = match onde.join(" - ") {
            o if o.is_empty() => quando,
            o if cego => format!("{o} - {quando}"), // o placar ainda vai ser contado
            o => format!("{o} - {}-{}-{} - {quando}", resumo.kills, resumo.mortes, resumo.assists),
        };
        let mut montado = m.fim()?;
        if partida.is_some() && !cego {
            crate::historico::anotar(self, &resumo);
        }
        if cego {
            // Faltam kills nele. O vídeo certo sai da partida inteira, logo em seguida.
            montado.destaque.take().map(|e| e.descartar());
        }
        let guardar = |e: mp4::Escritor, pasta: &str, nome: &str, ficha: Ficha| -> Result<PathBuf> {
            let destino = self.destino(pasta, &format!("{nome} - {base}"));
            e.terminar(&destino)?;
            let id = self.id_do_caminho(&destino);
            for e in ficha.eventos.iter().flatten() {
                if let Some(b) = e.img.and_then(|i| vistos[i].2.as_ref()) {
                    self.salvar_imagem(&id, e.img.unwrap(), b)?;
                }
            }
            self.salvar_ficha(&id, &ficha)?;
            Ok(destino)
        };
        let ficha = |eventos, jogadas| Ficha { eventos: Some(eventos), jogadas, partida: partida.as_ref().map(|_| resumo.clone()), saturacao, tela, ..Default::default() };

        let destaque = montado.destaque.map(|e| guardar(e, "Destaques", "Destaques", ficha(no_destaque, jogadas))).transpose()?;
        let inteira = montado.inteira.map(|e| guardar(e, "Partidas", if partida.is_some() { "Partida" } else { "Gravação" }, Ficha { rounds, ..ficha(todos, vec![]) })).transpose()?;
        self.mudou();

        if let Some(d) = destaque.as_ref().filter(|_| c.destaques && c.avisar) {
            let quem = if onde.is_empty() { String::new() } else { format!("{}: ", onde.join(" em ")) };
            let marcas = vistos.iter().filter(|v| v.1 == Tipo::Marca).count();
            let quanto = match (resumo.kills, marcas) {
                (1, _) => "1 kill".into(),
                (0, 1) => "1 momento marcado".into(),
                (0, n) => format!("{n} momentos marcados"),
                (n, _) => format!("{n} kills"),
            };
            crate::bandeja::avisar(self.id_do_caminho(d), "Destaques prontos", &format!("{quem}{quanto}"));
        }
        crate::registro::anotar(&format!(
            "gravação de {durou:.0} s pronta: {}-{}-{}, destaque: {}, inteira: {}, sem o olho: {cego}",
            resumo.kills,
            resumo.mortes,
            resumo.assists,
            destaque.is_some(),
            inteira.is_some()
        ));
        if destaque.is_none() && inteira.is_none() && durou > 60.0 {
            self.info("Nenhuma kill sua nessa partida, então nada foi salvo.");
        }
        let app = self.clone();
        std::thread::spawn(move || {
            if let Err(e) = app.depois_da_partida(destaque, inteira, cego) {
                app.erro(&format!("{e:#}"));
            }
        });
        Ok(())
    }

    /// O que não tem pressa: arquivos por jogada, miniaturas e limpeza.
    fn depois_da_partida(&self, mut destaque: Option<PathBuf>, inteira: Option<PathBuf>, cego: bool) -> Result<()> {
        let c = self.config();
        if let (true, Some(p)) = (cego, &inteira) {
            // O olho falhou durante o jogo: procura agora, no arquivo guardado.
            let id = self.id_do_caminho(p);
            let ev = self.tarefa("Procurando suas kills", || self.analisar_arquivo(p, &id))?;
            let mut f = self.ficha(&id);
            if let Some(r) = &mut f.partida {
                (r.kills, r.mortes, r.assists) = (conta(&ev, Tipo::Kill), conta(&ev, Tipo::Morte), conta(&ev, Tipo::Assist));
                crate::historico::anotar(self, r);
                self.salvar_ficha(&id, &f)?;
            }
            if conta(&ev, Tipo::Kill) + conta(&ev, Tipo::Marca) > 0 {
                destaque = Some(self.destaques(&id, &[Tipo::Kill, Tipo::Marca])?);
                if !c.inteira {
                    self.remover(p)?;
                }
            }
        }
        let quando = destaque.as_ref().or(inteira.as_ref()).and_then(|p| data_do_arquivo(p).ok()).unwrap_or_else(agora);
        let clipes = match &destaque {
            Some(d) if c.clipes => self.tarefa("Separando as jogadas", || self.clipes_das_jogadas(d, &self.id_do_caminho(d), true)),
            _ => Ok(0),
        };
        if let Some(d) = &destaque {
            let _ = self.miniatura(&self.id_do_caminho(d));
        }
        // Um problema nos clipes não deixa a semana sem esta partida, nem o contrário.
        let semana = self.melhores_da_semana(quando);
        registro::anotar(&format!("clipes da partida: {}", clipes?));
        semana?;
        if let Some(d) = destaque.filter(|_| !c.destaques) {
            self.remover(&d)?;
        }
        self.limpar()
    }

    /// Para a gravação, espera os arquivos fecharem e sai.
    pub fn encerrar(&self) -> ! {
        if self.saindo.swap(true, SeqCst) {
            loop {
                std::thread::park(); // outro pedido já está cuidando disso
            }
        }
        crate::bandeja::remover();
        self.parar.store(true, SeqCst);
        for _ in 0..150 {
            if self.segundos_gravando().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        crate::sistema::esperar_janela();
        crate::sistema::sair()
    }

    /// Executa um trabalho por vez, mostrando a tarefa na interface.
    pub(crate) fn tarefa<T>(&self, nome: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let _um = self.trabalho.lock().unwrap_or_else(|e| e.into_inner());
        self.aviso.lock().unwrap().tarefa = Some(nome.to_string());
        let r = f();
        self.aviso.lock().unwrap().tarefa = None;
        self.mudou();
        r
    }

    // ---------- biblioteca ----------

    fn destino(&self, pasta: &str, base: &str) -> PathBuf {
        let c = self.config();
        let p = c.pasta.join(pasta);
        let _ = std::fs::create_dir_all(&p);
        nome_livre(&[p, c.lixeira_dir().join(pasta)], base)
    }
    /// Vídeos do app são reconhecidos pelo nome: a pasta principal pode mudar de lugar.
    pub(crate) fn id_do_caminho(&self, p: &Path) -> String {
        let nome = p.file_name().unwrap_or_default().to_string_lossy();
        let pasta = p.parent().and_then(|d| d.file_name()).unwrap_or_default().to_string_lossy();
        if p.starts_with(self.config().pasta) && PASTAS.iter().any(|(a, _)| *a == pasta) {
            id_de(&format!("{pasta}/{nome}"))
        } else {
            id_de(&p.to_string_lossy())
        }
    }
    fn arquivos(&self) -> HashMap<String, Arquivo> {
        let c = self.config();
        let mut m = HashMap::new();
        let mut ver = |pasta: PathBuf, tipo, lixeira| {
            for e in std::fs::read_dir(pasta).into_iter().flatten().flatten() {
                let p = e.path();
                let nome = e.file_name().to_string_lossy().to_lowercase();
                if nome.ends_with(".mp4") && !nome.ends_with(".tmp.mp4") && !nome.ends_with(".parte.mp4") && p.is_file() {
                    m.insert(self.id_do_caminho(&p), Arquivo { caminho: p, tipo, lixeira });
                }
            }
        };
        for p in &c.pastas_extras {
            ver(p.clone(), "externo", false);
        }
        // As pastas próprias por último: vencem se alguém repetir a pasta.
        for (pasta, tipo) in PASTAS {
            ver(c.lixeira_dir().join(pasta), tipo, true);
            ver(c.pasta.join(pasta), tipo, false);
        }
        m
    }
    /// A interface só conhece ids; caminhos nunca vêm de fora.
    fn achar(&self, id: &str) -> Result<Arquivo> {
        self.arquivos().remove(id).context("Este vídeo não está mais na pasta.")
    }
    pub fn arquivo(&self, id: &str) -> Result<PathBuf> {
        Ok(self.achar(id)?.caminho)
    }
    fn duracao(&self, p: &Path, bytes: u64) -> f64 {
        let chave = (p.to_path_buf(), bytes);
        if let Some(d) = self.duracoes.lock().unwrap().get(&chave) {
            return *d;
        }
        let d = mp4::duracao(p).unwrap_or(0.0);
        self.duracoes.lock().unwrap().insert(chave, d);
        d
    }
    pub fn videos(&self) -> Vec<Video> {
        let mut v: Vec<Video> = self
            .arquivos()
            .into_iter()
            .filter_map(|(id, a)| {
                let m = a.caminho.metadata().ok()?;
                let ficha = self.ficha(&id);
                Some(Video {
                    nome: a.caminho.file_stem()?.to_string_lossy().into_owned(),
                    tipo: a.tipo,
                    lixeira: a.lixeira,
                    bytes: m.len(),
                    data: m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs(),
                    duracao: self.duracao(&a.caminho, m.len()),
                    feitos: feitos(&ficha),
                    ficha,
                    id,
                })
            })
            .collect();
        v.sort_by(|a, b| b.data.cmp(&a.data).then(b.nome.cmp(&a.nome)));
        v
    }
    pub(crate) fn ficha(&self, id: &str) -> Ficha {
        std::fs::read(dados().join("videos").join(format!("{id}.json"))).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub(crate) fn salvar_ficha(&self, id: &str, f: &Ficha) -> Result<()> {
        salvar_json(&dados().join("videos").join(format!("{id}.json")), f)
    }
    pub(crate) fn salvar_imagem(&self, id: &str, n: usize, bmp: &[u8]) -> Result<()> {
        let pasta = dados().join("videos").join(id);
        std::fs::create_dir_all(&pasta)?;
        Ok(std::fs::write(pasta.join(format!("{n}.bmp")), bmp)?)
    }
    pub fn imagem_evento(&self, id: &str, n: usize) -> Result<Vec<u8>> {
        if !id.chars().all(|c| c.is_ascii_hexdigit()) {
            bail!("não existe");
        }
        Ok(std::fs::read(dados().join("videos").join(id).join(format!("{n}.bmp")))?)
    }
    pub fn miniatura(&self, id: &str) -> Result<Vec<u8>> {
        static UMA: Mutex<()> = Mutex::new(());
        if !id.chars().all(|c| c.is_ascii_hexdigit()) {
            bail!("não existe");
        }
        let j = dados().join("miniaturas").join(format!("{id}.jpg"));
        if !j.exists() {
            let p = self.arquivo(id)?;
            let _um = UMA.lock().unwrap_or_else(|e| e.into_inner());
            if !j.exists() {
                let d = ff::duracao(&p)?;
                ff::miniatura(&p, capa(&self.ficha(id)).unwrap_or(d / 2.0).min(d * 0.95), &j)?;
            }
        }
        Ok(std::fs::read(j)?)
    }

    // ---------- kills, clipes e montagens ----------

    fn analisar_arquivo(&self, p: &Path, id: &str) -> Result<Vec<Evento>> {
        let mut f = self.ficha(id);
        let achados = ff::achar_eventos(p, f.saturacao.max(1.0), f.tela)?.0;
        // O que você marcou à mão continua valendo.
        let mut eventos: Vec<Evento> = f.eventos.iter().flatten().filter(|e| e.tipo == Tipo::Marca).cloned().collect();
        for (n, a) in achados.iter().enumerate() {
            self.salvar_imagem(id, n, &a.bmp)?;
            eventos.push(Evento { t: a.t, tipo: a.tipo, img: Some(n), round: round_em(&f.rounds, a.t) });
        }
        eventos.sort_by(|a, b| a.t.total_cmp(&b.t));
        f.eventos = Some(eventos.clone());
        self.salvar_ficha(id, &f)?;
        let _ = std::fs::remove_file(dados().join("miniaturas").join(format!("{id}.jpg")));
        Ok(eventos)
    }
    pub fn analisar(&self, id: &str) -> Result<()> {
        let p = self.arquivo(id)?;
        self.tarefa("Procurando suas kills", || self.analisar_arquivo(&p, id))?;
        Ok(())
    }

    /// Dá a um vídeo novo os eventos dos pedaços de onde ele saiu:
    /// (vídeo de origem, começo e fim nele, onde o pedaço começa no novo).
    /// Se cada pedaço é uma jogada, `jogadas` diz de que partida ela veio (ou nada, se todas
    /// são da mesma).
    pub(crate) fn herdar(&self, destino: &Path, pedacos: &[(String, f64, f64, f64)], jogadas: Option<Vec<String>>) -> Result<()> {
        let (ficha, imagens) = self.somar_fichas(pedacos, jogadas);
        let id = self.id_do_caminho(destino);
        imagens.iter().enumerate().try_for_each(|(n, b)| self.salvar_imagem(&id, n, b))?;
        self.salvar_ficha(&id, &ficha)
    }
    /// A ficha que um vídeo feito desses pedaços teria, e os recortes do kill feed dela.
    pub(crate) fn somar_fichas(&self, pedacos: &[(String, f64, f64, f64)], jogadas: Option<Vec<String>>) -> (Ficha, Vec<Vec<u8>>) {
        let (mut ficha, mut imagens) = (Ficha::default(), Vec::new());
        for (i, (id, ini, fim, onde)) in pedacos.iter().enumerate() {
            let f = self.ficha(id);
            if i == 0 {
                (ficha.partida, ficha.saturacao, ficha.tela) = (f.partida.clone(), f.saturacao, f.tela);
            } else if ficha.partida.as_ref().map(|p| &p.mapa) != f.partida.as_ref().map(|p| &p.mapa) {
                ficha.partida = None; // montagem com partidas diferentes
            }
            if jogadas.is_some() {
                ficha.jogadas.push((*onde, onde + fim - ini));
            }
            let com_rounds = f.partida.as_ref().is_none_or(tem_rounds);
            let Some(ev) = f.eventos else { continue };
            let lista = ficha.eventos.get_or_insert_default();
            for e in ev.into_iter().filter(|e| *ini <= e.t && e.t < *fim) {
                let img = e.img.and_then(|k| self.imagem_evento(id, k).ok()).map(|b| {
                    imagens.push(b);
                    imagens.len() - 1
                });
                lista.push(Evento { t: e.t - ini + onde, img, round: e.round.filter(|_| com_rounds), ..e });
            }
        }
        ficha.origens = jogadas.unwrap_or_default();
        if ficha.origens.windows(2).any(|o| o[0] != o[1]) {
            ficha.partida = None;
        }
        (ficha, imagens)
    }

    /// Corta um pedaço e já dá a ele o nome e a ficha. O arquivo só aparece completo.
    fn cortar(&self, p: &Path, id: &str, ini: f64, fim: f64, destino: &Path) -> Result<()> {
        let parte = destino.with_extension("parte.mp4");
        let r = ff::cortar(p, ini, fim, &parte);
        let ini = r.inspect_err(|_| drop(std::fs::remove_file(&parte)))?;
        self.herdar(destino, &[(id.to_string(), ini, fim, 0.0)], None)?;
        mp4::renomear(&parte, destino)
    }

    /// Um arquivo para cada jogada de um vídeo de destaques. Os que já existem ficam como estão.
    /// Devolve quantos são novos. `no_dia`: com a data da partida, para ficarem juntos na aba
    /// Clipes, da melhor jogada para a pior.
    fn clipes_das_jogadas(&self, p: &Path, id: &str, no_dia: bool) -> Result<usize> {
        let c = self.config();
        let (minimo, pasta) = (c.minimo_kills as u32, c.clipes_dir());
        let f = self.ficha(id);
        let base = nome_curto(p);
        let (mut nomes, mut novos, mut erro) = (HashMap::new(), 0, None);
        for c in clipes(&f, c.antes_s, c.depois_s) {
            // O que você marcou à mão sempre vira clipe.
            if c.kills < minimo && c.marcas == 0 {
                continue;
            }
            let rotulo = match c.kills {
                0 => "Momento marcado".to_string(),
                1 => "1 kill".to_string(),
                5.. if c.round.is_some() => "Ace".to_string(),
                k => format!("{k} kills"),
            };
            let round = c.round.map_or(String::new(), |r| format!(" - round {r}"));
            let nome = format!("{rotulo}{round} - {base}");
            // O nome diz qual é a jogada: se o arquivo já existe, ela já foi salva.
            let vez = nomes.entry(nome.clone()).and_modify(|n| *n += 1).or_insert(1);
            let destino = pasta.join(nome_de_arquivo(&nome, *vez));
            if destino.exists() {
                continue;
            }
            std::fs::create_dir_all(&pasta)?;
            match self.cortar(p, id, c.ini, c.fim, &destino) {
                Ok(()) => {
                    novos += 1;
                    if no_dia {
                        let _ = p.metadata().and_then(|m| std::fs::File::options().write(true).open(&destino)?.set_modified(m.modified()?));
                    }
                }
                Err(e) => erro = Some(e),
            }
        }
        if let Some(e) = erro {
            return Err(e.context("um dos clipes não pôde ser salvo"));
        }
        self.salvar_ficha(id, &Ficha { com_clipes: true, ..self.ficha(id) })?;
        Ok(novos)
    }

    /// Um vídeo só, com todos os momentos escolhidos de um vídeo que já existe.
    pub fn destaques(&self, id: &str, tipos: &[Tipo]) -> Result<PathBuf> {
        let p = self.arquivo(id)?;
        self.tarefa("Criando o vídeo de destaques", || {
            let c = self.config();
            let ev = match self.ficha(id).eventos {
                Some(e) => e,
                None => self.analisar_arquivo(&p, id)?,
            };
            let ts: Vec<f64> = ev.iter().filter(|e| tipos.contains(&e.tipo)).map(|e| e.t).collect();
            let trechos = detector::trechos(&ts, c.antes_s, c.depois_s, ff::duracao(&p)?);
            if trechos.is_empty() {
                bail!("nenhum momento desse tipo neste vídeo");
            }
            let base = p.file_stem().unwrap_or_default().to_string_lossy();
            let base = base.trim_start_matches("Partida - ").trim_start_matches("Gravação - ");
            let destino = self.destino("Destaques", &format!("Destaques - {base}"));
            let tmp = dados().join("tmp");
            let _ = std::fs::remove_dir_all(&tmp);
            std::fs::create_dir_all(&tmp)?;
            let (mut partes, mut pedacos, mut onde) = (vec![], vec![], 0.0);
            for (i, (ini, fim, _)) in trechos.into_iter().enumerate() {
                let q = tmp.join(format!("{i:03}.mp4"));
                let comeco = ff::cortar(&p, ini, fim, &q)?;
                let d = ff::duracao(&q)?;
                pedacos.push((id.to_string(), comeco, comeco + d, onde));
                onde += d;
                partes.push(q);
            }
            let parte = destino.with_extension("parte.mp4");
            let r = ff::montar(&partes, &parte, true);
            let _ = std::fs::remove_dir_all(&tmp);
            r.inspect_err(|_| drop(std::fs::remove_file(&parte)))?;
            self.herdar(&destino, &pedacos, Some(vec![]))?;
            mp4::renomear(&parte, &destino)?;
            Ok(destino)
        })
    }
    /// Separa em arquivos as jogadas de um vídeo qualquer.
    pub fn separar(&self, id: &str) -> Result<usize> {
        let p = self.arquivo(id)?;
        self.tarefa("Separando as jogadas", || {
            let mut f = self.ficha(id);
            if f.eventos.is_none() {
                f.eventos = Some(self.analisar_arquivo(&p, id)?);
            }
            if f.jogadas.is_empty() {
                let c = self.config();
                let ts: Vec<f64> = f.eventos.iter().flatten().filter(|e| matches!(e.tipo, Tipo::Kill | Tipo::Marca)).map(|e| e.t).collect();
                f.jogadas = detector::trechos(&ts, c.antes_s, c.depois_s, ff::duracao(&p)?).into_iter().map(|t| (t.0, t.1)).collect();
                self.salvar_ficha(id, &f)?;
            }
            self.clipes_das_jogadas(&p, id, false)
        })
    }
    /// Salva um pedaço de um vídeo e devolve o id do clipe. Não entra na fila dos trabalhos
    /// pesados: cortar é só copiar, e leva um instante.
    pub fn clipe(&self, id: &str, ini: f64, fim: f64, nome: &str) -> Result<String> {
        let p = self.arquivo(id)?;
        let (ini, fim) = (ini.max(0.0), fim.min(ff::duracao(&p)?));
        let _um = self.cortando.lock().unwrap_or_else(|e| e.into_inner());
        let padrao = format!("Clipe - {} - {}", nome_curto(&p), relogio(ini));
        let destino = self.destino("Clipes", if nome.trim().is_empty() { &padrao } else { nome });
        self.cortar(&p, id, ini, fim, &destino)?;
        self.mudou();
        registro::anotar(&format!("clipe salvo: {:.1} s", fim - ini));
        Ok(self.id_do_caminho(&destino))
    }
    /// Refaz um vídeo em pé, para TikTok, Shorts e Reels, e devolve o id dele.
    pub fn vertical(&self, id: &str, formato: Formato) -> Result<String> {
        let a = self.achar(id)?;
        if a.tipo == "vertical" {
            bail!("Este vídeo já é vertical.");
        }
        let (id, _) = self.refazer(id, &a.caminho, "Criando o vídeo vertical", ("Verticais", "Vertical"), |parte, livre| {
            // Fora do 16:9, procura antes em que lugar da tela as kills aparecem.
            let f = self.ficha(id);
            let feed = f.tela.filter(|_| formato == Formato::Jogada).map(|t| {
                let certa = ff::achar_eventos(&a.caminho, f.saturacao.max(1.0), f.tela).ok().and_then(|a| a.1);
                tela::leituras(Some(t))[certa.unwrap_or(0)]
            });
            vertical::criar(&a.caminho, formato, feed, self.encoder(), parte, livre)
        })?;
        registro::anotar(&format!("vídeo vertical salvo: {formato:?}"));
        Ok(id)
    }
    /// Faz uma cópia que cabe no Discord ou no WhatsApp e devolve o id e o tamanho dela. Se o
    /// original já cabe, é ele mesmo.
    pub fn enviar(&self, id: &str, lugar: Lugar) -> Result<(String, u64)> {
        let a = self.achar(id)?;
        if a.tipo == "envio" {
            bail!("Este vídeo já é uma cópia para enviar. Use o original.");
        }
        let tem = std::fs::metadata(&a.caminho)?.len();
        if tem <= lugar.limite() {
            return Ok((id.to_string(), tem));
        }
        self.refazer(id, &a.caminho, "Criando a cópia para enviar", ("Para enviar", lugar.nome()), |parte, livre| {
            enviar::criar(&a.caminho, lugar, self.encoder(), parte, livre)
        })
    }
    /// Um vídeo novo, do mesmo tamanho e com as mesmas marcações do original. Usa a placa de
    /// vídeo, e por isso espera a gravação acabar e desiste se outra começar.
    fn refazer(
        &self,
        id: &str,
        de: &Path,
        tarefa: &str,
        (pasta, nome): (&str, &str),
        criar: impl FnOnce(&Path, &dyn Fn() -> bool) -> Result<bool>,
    ) -> Result<(String, u64)> {
        let livre = || self.segundos_gravando().is_none();
        const DEPOIS: &str = "Uma partida está sendo gravada agora. Para não mexer no seu FPS, tente de novo quando ela terminar.";
        if !livre() {
            bail!(DEPOIS);
        }
        self.tarefa(tarefa, || {
            let destino = self.destino(pasta, &format!("{nome} - {}", nome_curto(de)));
            let parte = destino.with_extension("parte.mp4");
            if !criar(&parte, &livre)? {
                bail!(DEPOIS);
            }
            self.herdar(&destino, &[(id.to_string(), 0.0, ff::duracao(&parte)?, 0.0)], None)?;
            mp4::renomear(&parte, &destino)?;
            Ok((self.id_do_caminho(&destino), std::fs::metadata(&destino)?.len()))
        })
    }
    pub fn montagem(&self, ids: &[String]) -> Result<()> {
        let ps = ids.iter().map(|i| self.arquivo(i)).collect::<Result<Vec<_>>>()?;
        if ps.len() < 2 {
            bail!("escolha pelo menos 2 vídeos");
        }
        let destino = self.destino("Clipes", &chrono::Local::now().format("Montagem %Y-%m-%d %Hh%M").to_string());
        self.tarefa("Montando o vídeo", || {
            let parte = destino.with_extension("parte.mp4");
            // Vídeos de versões diferentes, ou de outro gravador, são convertidos antes.
            let livre = || self.segundos_gravando().is_none();
            let Some(iguais) = igualar::igualar(ps.clone(), 0, self.encoder(), self.config().mbps, &livre)? else {
                bail!("Uma partida está sendo gravada agora. Para não mexer no seu FPS, junte estes vídeos quando ela terminar.");
            };
            ff::montar(&iguais, &parte, true).inspect_err(|_| drop(std::fs::remove_file(&parte)))?;
            let (mut pedacos, mut origens, mut onde) = (vec![], vec![], 0.0);
            for ((id, p), q) in ids.iter().zip(&ps).zip(&iguais) {
                let d = ff::duracao(q)?;
                pedacos.push((id.clone(), 0.0, d, onde));
                origens.push(self.origem(id, data_do_arquivo(p)?));
                onde += d;
            }
            let _ = std::fs::remove_dir_all(dados().join("tmp"));
            self.herdar(&destino, &pedacos, Some(origens))?;
            mp4::renomear(&parte, &destino)
        })
    }

    // ---------- organização ----------

    pub fn favoritar(&self, ids: &[String], sim: bool) -> Result<()> {
        for id in ids {
            self.achar(id)?;
            let mut f = self.ficha(id);
            f.favorito = sim;
            self.salvar_ficha(id, &f)?;
        }
        self.mudou();
        Ok(())
    }
    /// Manda para a lixeira do app ou traz de volta.
    pub fn lixeira(&self, ids: &[String], entra: bool) -> Result<()> {
        let c = self.config();
        for id in ids {
            let a = self.achar(id)?;
            if a.tipo == "externo" {
                bail!("o ValRecord não apaga vídeos de outras pastas");
            }
            if a.lixeira == entra {
                continue;
            }
            let pasta = PASTAS.iter().find(|p| p.1 == a.tipo).unwrap().0;
            let para = if entra { c.lixeira_dir().join(pasta) } else { c.pasta.join(pasta) };
            std::fs::create_dir_all(&para)?;
            let para = para.join(a.caminho.file_name().unwrap());
            if entra && a.tipo == "melhores" {
                let _ = std::fs::remove_file(&para); // uma versão mais antiga do vídeo da mesma semana
            }
            if para.exists() {
                bail!("já existe um vídeo com esse nome lá");
            }
            std::fs::rename(&a.caminho, para).context("não consegui mover o vídeo (ele está aberto em outro programa?)")?;
            let mut f = self.ficha(id);
            f.apagado = entra.then(agora);
            self.salvar_ficha(id, &f)?;
        }
        self.mudou();
        Ok(())
    }
    /// Apaga de vez. Só o que já está na lixeira.
    pub fn apagar(&self, ids: &[String]) -> Result<()> {
        for id in ids {
            let a = self.achar(id)?;
            if !a.lixeira {
                bail!("só dá para apagar de vez o que já está na lixeira");
            }
            self.remover(&a.caminho)?;
        }
        self.mudou();
        Ok(())
    }
    fn remover(&self, p: &Path) -> Result<()> {
        let id = self.id_do_caminho(p);
        std::fs::remove_file(p).context("não consegui apagar (o vídeo está aberto em outro programa?)")?;
        self.esquecer(&id);
        self.mudou();
        Ok(())
    }
    /// Apaga tudo o que o app guardou sobre um vídeo.
    pub(crate) fn esquecer(&self, id: &str) {
        let _ = std::fs::remove_file(dados().join("videos").join(format!("{id}.json")));
        let _ = std::fs::remove_dir_all(dados().join("videos").join(id));
        let _ = std::fs::remove_file(dados().join("miniaturas").join(format!("{id}.jpg")));
    }

    /// Gravações interrompidas por queda de energia ou travamento.
    pub fn recuperar(&self) {
        let c = self.config();
        let mut novos = Vec::new();
        for dir in [c.destaques_dir(), c.partidas_dir(), c.clipes_dir(), c.melhores_dir(), c.verticais_dir(), c.envios_dir()] {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let p = e.path();
                let nome = e.file_name().to_string_lossy().into_owned();
                if nome.ends_with(".parte.mp4") || (nome.ends_with(".tmp.mp4") && !mp4::recuperar(&p).unwrap_or(false)) {
                    self.terminou_arquivo(&p);
                    let _ = std::fs::remove_file(p);
                } else if nome.ends_with(".tmp.mp4") {
                    let ficha = self.ficha(&self.id_do_caminho(&p));
                    self.terminou_arquivo(&p);
                    let quando = e.metadata().and_then(|m| m.modified()).map_or_else(|_| chrono::Local::now(), Into::into);
                    let pasta = dir.file_name().unwrap().to_string_lossy().into_owned();
                    let destino = self.destino(&pasta, &quando.format("Recuperado - %Y-%m-%d %Hh%M").to_string());
                    if std::fs::rename(p, &destino).is_ok() {
                        let id = self.id_do_caminho(&destino);
                        let _ = self.salvar_ficha(&id, &ficha);
                        novos.push(id);
                    }
                }
            }
        }
        if !novos.is_empty() {
            self.mudou();
            self.info("Uma gravação interrompida foi recuperada. Ela está nas gravações, com o nome Recuperado.");
        }
        for id in novos {
            let _ = self.analisar(&id);
        }
    }
    /// O que dá para fazer com calma depois de abrir, sem segurar a espera pela partida.
    pub fn arrumar(&self) {
        let _ = std::fs::remove_dir_all(dados().join("enviar")); // cópias para o Discord, até a 0.8
        // A semana passada também: o PC pode ter sido desligado logo depois da última partida dela.
        for r in [self.clipes_que_faltam(), self.melhores_da_semana(agora().saturating_sub(7 * DIA)), self.melhores_da_semana(agora()), self.limpar()] {
            if let Err(e) = r {
                self.erro(&format!("{e:#}"));
            }
        }
    }
    /// Faz os clipes das partidas recentes que ficaram sem: a opção estava desligada, ou o PC
    /// desligou no meio.
    fn clipes_que_faltam(&self) -> Result<()> {
        if !self.config().clipes {
            return Ok(());
        }
        let desde = agora().saturating_sub(7 * DIA);
        let sem = |v: &Video| v.tipo == "destaque" && !v.lixeira && !v.ficha.com_clipes && v.data >= desde && v.ficha.eventos.is_some();
        let faltam: Vec<Video> = self.videos().into_iter().filter(sem).collect();
        if faltam.is_empty() {
            return Ok(());
        }
        let n = self.tarefa("Separando as jogadas", || {
            // Um vídeo com problema não deixa as outras partidas sem clipes.
            let fazer = |v: &Video| self.clipes_das_jogadas(&self.arquivo(&v.id)?, &v.id, true);
            Ok(faltam.iter().filter_map(|v| fazer(v).inspect_err(|e| registro::anotar(&format!("clipes de {}: {e:#}", v.nome))).ok()).sum::<usize>())
        })?;
        registro::anotar(&format!("clipes que faltavam: {n}, de {} partidas", faltam.len()));
        match n {
            0 => {}
            1 => self.info("1 clipe novo das suas últimas partidas, na aba Clipes."),
            n => self.info(&format!("{n} clipes novos das suas últimas partidas, na aba Clipes.")),
        }
        Ok(())
    }

    /// Esvazia a lixeira antiga e respeita o limite de espaço. Favoritos nunca entram.
    fn limpar(&self) -> Result<()> {
        let c = self.config();
        let mut v: Vec<Video> = self.videos().into_iter().filter(|v| v.tipo != "externo").collect();
        let velho = agora().saturating_sub(c.lixeira_dias * DIA);
        let vencido = |x: &Video| x.lixeira && c.lixeira_dias > 0 && x.ficha.apagado.unwrap_or(u64::MAX) < velho;
        for x in v.iter().filter(|x| vencido(x)) {
            self.remover(&self.arquivo(&x.id)?)?;
        }
        v.retain(|x| !vencido(x));
        let limite = c.limite_gb * 1_000_000_000;
        if limite == 0 || c.limpeza == Limpeza::Nada {
            return Ok(());
        }
        let mut soma: u64 = v.iter().map(|x| x.bytes).sum();
        // Primeiro a lixeira, depois partidas inteiras, por último o resto. Do mais velho ao mais novo.
        let ordem = |x: &Video| if x.lixeira { 0 } else if x.tipo == "partida" { 1 } else { 2 };
        v.sort_by_key(|x| (ordem(x), x.data));
        // A partida que acabou de terminar, com os clipes dela, e o vídeo da semana ficam.
        let mais_novo = |tipos: &[&str]| v.iter().filter(|x| !x.lixeira && tipos.contains(&x.tipo)).map(|x| x.data).max().unwrap_or(0);
        let (partida, semana) = (mais_novo(&["destaque", "partida"]), mais_novo(&["melhores"]));
        for x in v {
            if soma <= limite {
                break;
            }
            let pode = ordem(&x) < 2 || c.limpeza == Limpeza::Tudo;
            let novo = !x.lixeira && x.data + 120 >= if x.tipo == "melhores" { semana } else { partida };
            if pode && !x.ficha.favorito && !novo {
                self.remover(&self.arquivo(&x.id)?)?;
                soma -= x.bytes;
            }
        }
        Ok(())
    }
    /// (usado pelos vídeos do app, livre no disco), em bytes.
    pub fn espaco(&self, v: &[Video]) -> (u64, Option<u64>) {
        let c = self.config();
        let _ = std::fs::create_dir_all(&c.pasta);
        (v.iter().filter(|x| x.tipo != "externo").map(|x| x.bytes).sum(), crate::sistema::espaco_livre(&c.pasta))
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    #[test]
    fn nomes_seguros() {
        let p = nome_livre(&["/nao/existe".into()], "..\\a/b:c?");
        assert_eq!(p, Path::new("/nao/existe/..abc.mp4"));
        assert_eq!(nome_livre(&["/x".into()], " / "), Path::new("/x/clipe.mp4"));
        assert_eq!(relogio(3725.4), "1h02m05s");
        assert_eq!(nome_curto(Path::new("/v/Clipe - Yoru - Haven.mp4")), "Yoru - Haven");
    }
    #[test]
    fn capa_e_a_melhor_jogada() {
        let e = |t| Evento { t, tipo: Tipo::Kill, img: None, round: None };
        let f = Ficha { eventos: Some(vec![e(8.0), e(20.0), e(24.0), e(40.0)]), jogadas: vec![(0.0, 12.0), (12.0, 28.0), (32.0, 44.0)], ..Default::default() };
        assert_eq!(capa(&f), Some(24.0));
        assert_eq!(capa(&Ficha::default()), None);
    }
}
