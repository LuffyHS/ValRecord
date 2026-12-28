//! Sabe quando a partida começa e termina lendo o diário (log) que o próprio
//! Valorant escreve em %LOCALAPPDATA%. É só leitura de um arquivo de texto:
//! nada é lido da memória do jogo nem colocado dentro dele.
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::time::Instant;

/// A partida em andamento, ou a que acabou de terminar.
#[derive(Clone, Default, Debug)]
pub struct Atual {
    mapa: String,
    modo: String,
    agentes: HashMap<String, u32>,
    /// Quantas vezes o chat do time azul e do vermelho apareceram.
    times: [u32; 2],
    vencedor: Option<usize>,
    /// Início de cada round, em segundos Unix.
    pub rounds: Vec<f64>,
    quadros: f64,
    ms: f64,
    ms_do_round: f64,
    /// Quando o jogo anunciou o fim, em segundos Unix.
    pub fim: Option<f64>,
}

impl Atual {
    pub fn mapa(&self) -> String {
        traduzir(MAPAS, &self.mapa)
    }
    pub fn agente(&self) -> Option<String> {
        self.agentes.iter().max_by_key(|(n, v)| (**v, n.as_str())).map(|(n, _)| traduzir(AGENTES, n))
    }
    /// Nome do modo, quando não é uma partida normal.
    pub fn modo(&self) -> Option<String> {
        (self.modo != "Bomb").then(|| traduzir(MODOS, &self.modo))
    }
    /// `None` quando o jogo não registrou em que time você estava.
    pub fn venceu(&self) -> Option<bool> {
        let [azul, vermelho] = self.times;
        let v = self.vencedor?;
        (azul != vermelho).then_some((vermelho > azul) == (v == 1))
    }
    /// Média de FPS medida pelo próprio jogo.
    pub fn fps(&self) -> Option<f64> {
        (self.ms > 0.0).then(|| self.quadros * 1000.0 / self.ms)
    }
    fn treino(&self) -> bool {
        self.modo.contains("Range") || self.mapa.contains("Range") || self.modo.starts_with("NPE")
    }
}

pub struct Diario {
    caminho: PathBuf,
    /// Fica aberto o jogo todo: reabrir a cada leitura faria o antivírus examinar o
    /// arquivo inteiro de novo, várias vezes por segundo.
    arquivo: Option<File>,
    conferido: Instant,
    pos: u64,
    resto: Vec<u8>,
    hora: f64,
    dentro: bool,
    reconhecido: bool,
    atual: Option<Atual>,
    /// O jogo anuncia o agente um instante antes do mapa.
    ultimo_agente: Option<(f64, String)>,
}

impl Diario {
    pub fn novo() -> Self {
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
        let padrao = base.join("VALORANT").join("Saved").join("Logs").join("ShooterGame.log");
        // Nos testes automáticos, um diário simulado.
        Self::em(std::env::var_os("VALRECORD_DIARIO").map(PathBuf::from).unwrap_or(padrao))
    }
    fn em(caminho: PathBuf) -> Self {
        Self { caminho, arquivo: None, conferido: Instant::now(), pos: 0, resto: vec![], hora: 0.0, dentro: false, reconhecido: false, atual: None, ultimo_agente: None }
    }

    /// O jogo fechou: solta o arquivo e esquece a partida.
    pub fn soltar(&mut self) {
        *self = Self::em(std::mem::take(&mut self.caminho));
    }

    /// Lê o que o jogo escreveu desde a última vez.
    pub fn atualizar(&mut self) {
        // De tempos em tempos, confere se o jogo não começou um diário novo.
        if self.conferido.elapsed().as_secs() >= 3 {
            self.conferido = Instant::now();
            if std::fs::metadata(&self.caminho).is_ok_and(|m| m.len() < self.pos) {
                self.soltar();
            }
        }
        if self.arquivo.is_none() {
            self.arquivo = File::open(&self.caminho).ok();
        }
        let Some(f) = &mut self.arquivo else { return };
        let mut b = std::mem::take(&mut self.resto);
        let antes = b.len();
        let _ = f.read_to_end(&mut b);
        self.pos += (b.len() - antes) as u64;
        let fim = b.iter().rposition(|&x| x == b'\n').map_or(0, |i| i + 1);
        for l in b[..fim].split(|&x| x == b'\n') {
            self.linha(l);
        }
        self.resto = b[fim..].to_vec();
    }

    /// O diário existe e está no formato que este leitor conhece.
    pub fn confiavel(&self) -> bool {
        self.reconhecido
    }
    /// Partida valendo agora (o estande de treino não conta).
    pub fn em_partida(&self) -> bool {
        self.dentro && self.atual.as_ref().is_some_and(|a| a.fim.is_none() && !a.treino())
    }
    pub fn atual(&self) -> Option<&Atual> {
        self.atual.as_ref()
    }

    fn linha(&mut self, l: &[u8]) {
        // [2026.12.24-02.43.07:747][ 72]Categoria: texto
        if l.first() != Some(&b'[') {
            if let Some(a) = &mut self.atual {
                if let Some(v) = numero(l, b"Avg.Frametime (ms): ") {
                    a.ms_do_round = v;
                } else if let Some(n) = numero(l, b"Total Frames: ") {
                    a.quadros += n;
                    a.ms += n * std::mem::take(&mut a.ms_do_round);
                }
            }
            return;
        }
        let Some(p) = l.iter().take(48).position(|&x| x == b']').and_then(|i| Some(i + 2 + l.get(i + 2..)?.iter().take(12).position(|&x| x == b']')?)) else {
            return;
        };
        let texto = &l[p + 1..];
        if !texto.starts_with(b"Log") {
            return;
        }
        let interessa: &[&[u8]] = &[b"LogGameFlow", b"LogMapLoad", b"LogShooterGameState", b"LogPlayerController", b"LogRiotGamesApi", b"LogTextChat"];
        if !interessa.iter().any(|c| texto.starts_with(c)) {
            return;
        }
        if let Some(h) = hora(l) {
            self.hora = h;
        }
        let t = String::from_utf8_lossy(texto);
        if t.starts_with("LogGameFlow") {
            if let Some((_, para)) = t.split_once("Transitioning from ").and_then(|(_, r)| r.split_once(" to ")) {
                self.reconhecido = true;
                self.dentro = para.trim() == "InGame";
            }
        } else if t.starts_with("LogMapLoad") {
            if let Some((_, modo)) = t.split_once("game=/Game/GameModes/").filter(|_| t.contains("[Map Ready: TRUE | Changed: TRUE]")) {
                let agente = self.ultimo_agente.take().filter(|(h, _)| self.hora - h < 60.0);
                self.atual = Some(Atual {
                    agentes: agente.map(|(_, a)| (a, 1)).into_iter().collect(),
                    mapa: entre(&t, "[Map Name: ", " ").to_string(),
                    modo: modo.split('/').next().unwrap_or("").to_string(),
                    rounds: vec![self.hora],
                    ..Default::default()
                });
            }
        } else if let Some((_, r)) = t.split_once("AcknowledgePossession('") {
            if let Some((nome, _)) = r.split_once("_PC_C").filter(|(n, _)| !n.contains('\'')) {
                let nome = nome.trim_end_matches("_PostDeath").to_string();
                if let Some(a) = &mut self.atual {
                    *a.agentes.entry(nome.clone()).or_default() += 1;
                }
                self.ultimo_agente = Some((self.hora, nome));
            }
        } else if let Some(a) = &mut self.atual {
            if t.contains("OnRoundEnded for round '") {
                a.rounds.push(self.hora);
            } else if let Some((_, r)) = t.split_once("Match Ended:") {
                a.fim = Some(self.hora);
                a.vencedor = match entre(r, "Winning Team: '", "'") {
                    "Blue" => Some(0),
                    "Red" => Some(1),
                    _ => None,
                };
            } else if t.contains("-blue@ares-coregame") {
                a.times[0] += 1;
            } else if t.contains("-red@ares-coregame") {
                a.times[1] += 1;
            }
        }
    }
}

fn entre<'a>(t: &'a str, de: &str, ate: &str) -> &'a str {
    t.split_once(de).and_then(|(_, r)| r.split_once(ate)).map_or("", |(m, _)| m)
}
fn numero(l: &[u8], depois_de: &[u8]) -> Option<f64> {
    let i = l.windows(depois_de.len()).position(|w| w == depois_de)?;
    std::str::from_utf8(&l[i + depois_de.len()..]).ok()?.trim().parse().ok()
}
/// "[2026.12.24-02.43.07:747]", em UTC, para segundos Unix.
fn hora(l: &[u8]) -> Option<f64> {
    let t = std::str::from_utf8(l.get(1..24)?).ok()?;
    let d = chrono::NaiveDateTime::parse_from_str(&t[..19], "%Y.%m.%d-%H.%M.%S").ok()?;
    Some(d.and_utc().timestamp() as f64 + t[20..].parse::<f64>().ok()? / 1000.0)
}

/// Nome interno -> nome no jogo. O que não estiver aqui aparece com o nome interno.
fn traduzir(tabela: &[(&str, &str)], n: &str) -> String {
    tabela.iter().find(|(a, _)| *a == n).map_or(n, |(_, b)| b).to_string()
}
const MAPAS: &[(&str, &str)] = &[
    ("Bonsai", "Split"),
    ("Canyon", "Fracture"),
    ("Duality", "Bind"),
    ("Foxtrot", "Breeze"),
    ("Infinity", "Abyss"),
    ("Jam", "Lotus"),
    ("Juliett", "Sunset"),
    ("Pitt", "Pearl"),
    ("Plummet", "Summit"),
    ("Port", "Icebox"),
    ("Rook", "Corrode"),
    ("Triad", "Haven"),
    ("HURM_Alley", "District"),
    ("HURM_Bowl", "Kasbah"),
    ("HURM_Helix", "Drift"),
    ("HURM_HighTide", "Glitch"),
    ("HURM_Yard", "Piazza"),
];
const AGENTES: &[(&str, &str)] = &[
    ("AggroBot", "Gekko"),
    ("BountyHunter", "Fade"),
    ("Cable", "Deadlock"),
    ("Cashew", "Tejo"),
    ("Clay", "Raze"),
    ("Deadeye", "Chamber"),
    ("Grenadier", "KAYO"),
    ("Guide", "Skye"),
    ("Gumshoe", "Cypher"),
    ("Hunter", "Sova"),
    ("Mage", "Harbor"),
    ("Nox", "Vyse"),
    ("Pandemic", "Viper"),
    ("Paprika", "Hush"),
    ("Pine", "Veto"),
    ("Rift", "Astra"),
    ("Sarge", "Brimstone"),
    ("Sequoia", "Iso"),
    ("Smonk", "Clove"),
    ("Sprinter", "Neon"),
    ("Stealth", "Yoru"),
    ("Terra", "Waylay"),
    ("Thorne", "Sage"),
    ("Vampire", "Reyna"),
    ("Wraith", "Omen"),
    ("Wushu", "Jett"),
];
const MODOS: &[(&str, &str)] = &[
    ("Deathmatch", "Mata-mata"),
    ("GunGame", "Disparada"),
    ("HURM", "Mata-mata em equipe"),
    ("OneForAll", "Replicação"),
    ("QuickBomb", "Disputa da Spike"),
    ("ShootingRange", "Treino"),
    ("Swiftplay_EndOfRoundCredits", "Frenético"),
    ("SwiftPlay", "Frenético"),
];

#[cfg(test)]
mod testes {
    use super::*;
    use std::io::Write;

    const MAPA: &str = "LogMapLoadModel: Update: [Map Name: Jam | Changed: FALSE] [Map Ready: TRUE | Changed: TRUE] [URL: 1.1.1.1/Game/Maps/Jam/Jam?game=/Game/GameModes/Bomb/BombGameMode.BombGameMode_C#cs16]";
    fn l(h: &str, t: &str) -> String {
        format!("[2026.12.24-{h}][ 72]{t}\r\n")
    }
    fn arquivo(nome: &str) -> (PathBuf, std::fs::File) {
        let p = std::env::temp_dir().join(nome);
        let mut f = std::fs::File::create(&p).unwrap();
        writeln!(f, "Log file open, 12/23/26 23:33:36 {}\r", "x".repeat(80)).unwrap();
        (p, f)
    }

    #[test]
    fn acompanha_uma_partida_inteira() {
        let (p, mut f) = arquivo("valrecord-diario-1.log");
        let mut d = Diario::em(p);
        let mut por = |f: &mut std::fs::File, t: String| {
            f.write_all(t.as_bytes()).unwrap();
            d.atualizar();
            (d.em_partida(), d.atual().cloned())
        };
        assert!(!por(&mut f, l("02.33.53:309", "LogGameFlowStateManager: [PlatformTime: 1.0] Transitioning from TransitionToMainMenu to MainMenu")).0);
        por(&mut f, l("02.41.32:209", "LogPlayerController: Warning: [77476] AcknowledgePossession('Stealth_PC_C_2147323231')"));
        // O agente já vale desde o primeiro round.
        assert_eq!(por(&mut f, l("02.41.32:577", MAPA)).1.unwrap().agente(), Some("Yoru".into()));
        assert!(por(&mut f, l("02.41.32:577", "LogGameFlowStateManager: [PlatformTime: 2.0] Transitioning from TransitionToInGame to InGame")).0);
        por(&mut f, l("02.41.40:000", "LogRiotGamesApiClient: Warning: chat: muc 0000-red@ares-coregame.br1.pvp.net removed from join queue"));
        por(&mut f, "[2026.12.24-02.43.07:747][ 72]LogClientPerRoundTelemetryComponent: End\r\n\t\tAvg.Frametime (ms): 4.0\r\n\t\tTotal Frames: 1000\r\n".into());
        por(&mut f, l("02.43.07:747", "LogShooterGameState: Warning: AShooterGameState::OnRoundEnded for round '0'"));
        por(&mut f, l("02.43.07:902", "LogPlayerController: Warning: [77476] AcknowledgePossession('Stealth_PC_C_2147323231')"));
        // Uma linha que chega pela metade espera o resto.
        let fim = l("03.19.18:000", "LogShooterGameState: Match Ended: Completion State: 'Completed'. Winning Team: 'Red' (Defender)");
        assert!(por(&mut f, fim[..70].into()).0);
        let (dentro, a) = por(&mut f, fim[70..].into());
        let a = a.unwrap();
        assert!(!dentro);
        assert_eq!((a.mapa(), a.agente(), a.modo(), a.venceu()), ("Lotus".into(), Some("Yoru".into()), None, Some(true)));
        assert_eq!((a.rounds.len(), a.fps()), (2, Some(250.0)));
        assert!((a.fim.unwrap() - a.rounds[0] - 2265.423).abs() < 1e-3);
    }

    #[test]
    fn treino_nao_conta_e_jogo_reaberto_recomeca() {
        let (p, mut f) = arquivo("valrecord-diario-2.log");
        let mut d = Diario::em(p.clone());
        f.write_all(l("02.35.21:715", &MAPA.replace("Jam", "RangeV2").replace("Bomb/", "ShootingRange/")).as_bytes()).unwrap();
        f.write_all(l("02.35.21:715", "LogGameFlowStateManager: [PlatformTime: 1.0] Transitioning from TransitionToInGame to InGame").as_bytes()).unwrap();
        d.atualizar();
        assert!(d.confiavel() && !d.em_partida());
        // O jogo renomeia o diário antigo e começa outro no lugar.
        std::fs::rename(&p, p.with_extension("antigo")).unwrap();
        std::fs::write(&p, "Log file open, 12/24/26 10:00:00\r\n").unwrap();
        d.conferido -= std::time::Duration::from_secs(3);
        d.atualizar();
        assert!(!d.confiavel() && d.atual().is_none());
        assert!(d.pos > 0);
    }

    #[test]
    fn sem_time_nao_inventa_o_resultado() {
        let a = Atual { vencedor: Some(1), ..Default::default() };
        assert_eq!(a.venceu(), None);
        assert_eq!(Atual { times: [3, 0], ..a.clone() }.venceu(), Some(false));
        assert_eq!(Atual { times: [1, 9], ..a }.venceu(), Some(true));
    }

    /// Confere com logs de verdade: `VALRECORD_LOGS=pasta cargo test logs_reais -- --nocapture`.
    #[test]
    fn logs_reais() {
        let Some(pasta) = std::env::var_os("VALRECORD_LOGS") else { return };
        let mut v: Vec<_> = std::fs::read_dir(pasta).unwrap().flatten().map(|e| e.path()).collect();
        v.sort();
        for p in v {
            let t = std::time::Instant::now();
            let b = std::fs::read(&p).unwrap();
            let mut d = Diario::em(p.clone());
            let mut antes = false;
            for l in b.split(|&x| x == b'\n') {
                d.linha(l);
                let agora = d.em_partida();
                if antes && !agora {
                    let a = d.atual().unwrap();
                    let fim = a.fim.unwrap_or(d.hora);
                    println!("{} {} {:?} {:?} rounds {} fps {:.1} min {:.1}", chrono::DateTime::from_timestamp(a.rounds[0] as i64, 0).unwrap().format("%d/%m %H:%M:%S"), a.mapa(), a.agente().unwrap_or_default(), a.venceu(), a.rounds.len(), a.fps().unwrap_or(0.0), (fim - a.rounds[0]) / 60.0);
                }
                antes = agora;
            }
            println!("# {} MB em {:?}", b.len() >> 20, t.elapsed());
        }
    }
}
