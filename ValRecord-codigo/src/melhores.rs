//! As suas melhores jogadas: as etiquetas 3K, 4K e Ace, e o vídeo que junta as da semana.
use crate::app::{App, Evento, Ficha, Resumo, Video};
use crate::config::dados;
use crate::detector::{self, Tipo};
use crate::{ff, igualar, mp4, registro};
use anyhow::{anyhow, Result};
use chrono::{Datelike, Days, Local, NaiveDate, TimeZone};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// As suas kills num mesmo round, quando são duas ou mais.
#[derive(Clone, Serialize, PartialEq, Debug)]
pub struct Feito {
    pub kills: u32,
    pub round: u32,
    /// Da primeira à última kill, em segundos do vídeo.
    pub t: f64,
    pub ate: f64,
}

/// Mata-mata e Disparada não têm rounds: neles, 3 kills não são um 3K.
pub fn tem_rounds(p: &Resumo) -> bool {
    match p.modo.as_deref() {
        None => true,
        Some("Mata-mata" | "Mata-mata em equipe" | "Disparada" | "Treino") => false,
        // Um modo que o app ainda não conhece: vale se o jogo contou os rounds.
        Some(_) => p.rounds.unwrap_or(0) > 1,
    }
}

pub fn feitos(f: &Ficha) -> Vec<Feito> {
    if f.partida.as_ref().is_some_and(|p| !tem_rounds(p)) {
        return vec![];
    }
    // Num vídeo com várias partidas, o número do round se repete: a origem separa.
    let origem = |t: f64| f.jogadas.iter().position(|j| j.0 <= t && t < j.1).and_then(|i| f.origens.get(i));
    let mut v: Vec<Feito> = Vec::new();
    let mut anterior = None;
    for e in f.eventos.iter().flatten().filter(|e| e.tipo == Tipo::Kill) {
        let Some(round) = e.round else {
            anterior = None;
            continue;
        };
        let chave = Some((round, origem(e.t)));
        match v.last_mut() {
            Some(u) if anterior == chave => {
                u.kills += 1;
                u.ate = e.t;
            }
            _ => v.push(Feito { kills: 1, round, t: e.t, ate: e.t }),
        }
        anterior = chave;
    }
    v.retain(|x| x.kills >= 2);
    v
}

/// Uma jogada que pode virar um clipe separado.
#[derive(Clone, PartialEq, Debug)]
pub struct Clipe {
    pub ini: f64,
    pub fim: f64,
    pub round: Option<u32>,
    pub kills: u32,
    pub marcas: u32,
}

/// As jogadas de um vídeo, uma por round. Se o mesmo round tem duas, coladas uma na outra, elas
/// viram um clipe só: um 4K em duas partes continua sendo um 4K. E se uma jogada passa de um
/// round para outro, ela se divide entre as kills, com `antes` e `depois` segundos de folga.
pub fn clipes(f: &Ficha, antes: f64, depois: f64) -> Vec<Clipe> {
    let com_rounds = f.partida.as_ref().is_none_or(tem_rounds);
    let mut v: Vec<(Clipe, Option<&String>)> = Vec::new();
    for (i, &(ini, fim)) in f.jogadas.iter().enumerate() {
        let aqui: Vec<&Evento> = f.eventos.iter().flatten().filter(|e| ini <= e.t && e.t < fim && matches!(e.tipo, Tipo::Kill | Tipo::Marca)).collect();
        let grupos: Vec<&[&Evento]> = aqui.chunk_by(|a, b| !com_rounds || a.round == b.round).collect();
        for (n, g) in grupos.iter().enumerate() {
            let (primeira, ultima) = (g[0].t, g[g.len() - 1].t);
            let de = if n == 0 { ini } else { (primeira - antes).max((primeira + grupos[n - 1].last().unwrap().t) / 2.0) };
            let ate = grupos.get(n + 1).map_or(fim, |p| (ultima + depois).min((ultima + p[0].t) / 2.0));
            let quantos = |t: Tipo| g.iter().filter(|e| e.tipo == t).count() as u32;
            let (kills, marcas, origem) = (quantos(Tipo::Kill), quantos(Tipo::Marca), f.origens.get(i));
            let round = g[0].round.filter(|_| com_rounds);
            match v.last_mut() {
                Some((u, o)) if round.is_some() && u.round == round && *o == origem && (de - u.fim).abs() < 0.1 => {
                    (u.fim, u.kills, u.marcas) = (ate, u.kills + kills, u.marcas + marcas);
                }
                _ => v.push((Clipe { ini: de, fim: ate, round, kills, marcas }, origem)),
            }
        }
    }
    v.into_iter().map(|c| c.0).collect()
}

/// Aqui a jogada é mais enxuta que nos destaques: só o que importa em volta das kills.
const ANTES_S: f64 = 8.0;
const DEPOIS_S: f64 = 4.0;

/// Uma jogada para o vídeo da semana.
#[derive(Clone, Debug, Default)]
struct Jogada {
    /// A partida e o round: a mesma em qualquer arquivo que saiu dessa partida.
    chave: String,
    round: u32,
    kills: u32,
    /// Da primeira à última kill.
    durou: f64,
    video: String,
    /// Os pedaços do vídeo de origem onde ela está.
    partes: Vec<(f64, f64)>,
    origem: String,
}

/// O que uma partida tem de só seu, igual em todos os vídeos que saem dela.
fn identidade(v: &Video) -> String {
    let Some(p) = &v.ficha.partida else { return v.id.clone() };
    let onde = [&p.agente, &p.mapa, &p.modo].into_iter().flatten().map(String::as_str).collect::<Vec<_>>().join(" ");
    match p.inicio {
        Some(i) => format!("{onde}, {i}"),
        None => format!("{onde}, {}-{}-{}, {} rounds, {:.3} fps", p.kills, p.mortes, p.assists, p.rounds.unwrap_or(0), p.fps.unwrap_or(0.0)),
    }
}

/// Os pedaços do vídeo que mostram essas kills, sem passar do corte que já existe nele.
fn partes(kills: &[f64], jogadas: &[(f64, f64)], duracao: f64) -> Vec<(f64, f64)> {
    let inteiro = [(0.0, duracao)];
    let cortes = if jogadas.is_empty() { &inteiro[..] } else { jogadas };
    let mut v = Vec::new();
    for (de, ate) in cortes {
        let aqui: Vec<f64> = kills.iter().copied().filter(|k| de <= k && k < ate).collect();
        v.extend(detector::trechos(&aqui, ANTES_S, DEPOIS_S, *ate).into_iter().map(|t| (t.0.max(*de), t.1)));
    }
    v
}

/// O que cada partida põe no vídeo da semana: as jogadas de `minimo` kills em diante. Com 3, se
/// não teve nenhuma, a dupla mais rápida. Não depende das outras partidas: o que entrou não sai.
fn da_partida(v: Vec<Jogada>, minimo: u32) -> Vec<Jogada> {
    let boas: Vec<Jogada> = v.iter().filter(|j| j.kills >= minimo).cloned().collect();
    if boas.is_empty() && minimo == 3 {
        return v.into_iter().min_by(|a, b| a.durou.total_cmp(&b.durou)).into_iter().collect();
    }
    boas
}

/// Essa jogada já está no vídeo? Os da 0.8 não guardavam a chave: a origem e o round dizem.
fn tem(f: &Ficha, j: &Jogada) -> bool {
    let kill = |a: f64, b: f64| f.eventos.iter().flatten().any(|e| e.tipo == Tipo::Kill && a <= e.t && e.t < b && e.round == Some(j.round));
    f.chaves.contains(&j.chave) || f.jogadas.iter().zip(&f.origens).any(|(&(a, b), o)| *o == j.origem && kill(a, b))
}

/// A semana (de segunda a domingo) de um instante: a segunda-feira, e o começo e o fim em
/// segundos Unix.
fn semana_de(unix: u64) -> (NaiveDate, u64, u64) {
    let dia = Local.timestamp_opt(unix as i64, 0).single().unwrap_or_else(Local::now).date_naive();
    let segunda = dia - Days::new(dia.weekday().num_days_from_monday() as u64);
    let comeca = |d: NaiveDate| Local.from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap()).earliest().map_or(0, |t| t.timestamp().max(0) as u64);
    (segunda, comeca(segunda), comeca(segunda + Days::new(7)))
}

impl App {
    /// De onde uma jogada saiu, para um vídeo que mistura partidas.
    pub(crate) fn origem(&self, id: &str, data: u64) -> String {
        let p = self.ficha(id).partida.unwrap_or_default();
        let quem = [p.agente, p.mapa].into_iter().flatten().collect::<Vec<_>>().join(" em ");
        let quando = Local.timestamp_opt(data as i64, 0).single().map_or(String::new(), |t| t.format("%d/%m %Hh%M").to_string());
        [quem, quando].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")
    }

    /// As jogadas de uma semana, das mais antigas para as mais novas.
    fn jogadas_da_semana(&self, de: u64, ate: u64, minimo: u32) -> Vec<Jogada> {
        let mut videos = self.videos();
        videos.retain(|v| !v.lixeira && matches!(v.tipo, "destaque" | "partida"));
        videos.sort_by_key(|v| (v.tipo != "destaque", v.data));
        // Cada partida, a data dela e as jogadas. Os destaques e a partida inteira dão as mesmas:
        // vale a primeira, a não ser que falte kill nela.
        let mut partidas: Vec<(String, u64, Vec<Jogada>)> = Vec::new();
        for v in &videos {
            let quem = identidade(v);
            let i = partidas.iter().position(|p| p.0 == quem).unwrap_or_else(|| {
                partidas.push((quem.clone(), v.data, Vec::new()));
                partidas.len() - 1
            });
            let (_, data, jogadas) = &mut partidas[i];
            *data = v.data.min(*data);
            for f in feitos(&v.ficha) {
                let da_vez = |e: &&Evento| e.tipo == Tipo::Kill && e.round == Some(f.round) && f.t <= e.t && e.t <= f.ate;
                let kills: Vec<f64> = v.ficha.eventos.iter().flatten().filter(da_vez).map(|e| e.t).collect();
                let nova = Jogada {
                    chave: format!("{quem}, round {}", f.round),
                    round: f.round,
                    kills: f.kills,
                    durou: f.ate - f.t,
                    video: v.id.clone(),
                    partes: partes(&kills, &v.ficha.jogadas, v.duracao),
                    origem: String::new(),
                };
                match jogadas.iter_mut().find(|j| j.round == f.round) {
                    Some(j) if j.kills >= nova.kills => {}
                    Some(j) => *j = nova,
                    None => jogadas.push(nova),
                }
            }
        }
        partidas.retain(|p| (de..ate).contains(&p.1));
        partidas.sort_by_key(|p| p.1);
        let mut todas = Vec::new();
        for (_, data, mut v) in partidas {
            v.sort_by_key(|j| j.round);
            todas.extend(da_partida(v, minimo).into_iter().map(|j| Jogada { origem: self.origem(&j.video, data), ..j }));
        }
        todas
    }

    /// Atualiza o vídeo da semana de `quando`. É sempre o mesmo arquivo: as jogadas novas entram
    /// no fim, e o que já está nele não sai, nem que o vídeo daquela partida tenha sido apagado.
    pub fn melhores_da_semana(&self, quando: u64) -> Result<()> {
        let c = self.config();
        if !c.semana {
            return Ok(());
        }
        let (segunda, de, ate) = semana_de(quando);
        let nome = format!("Melhores da semana - {} a {}.mp4", segunda.format("%d-%m"), (segunda + Days::new(6)).format("%d-%m-%Y"));
        let destino = c.melhores_dir().join(&nome);
        let id = self.id_do_caminho(&destino);
        let antiga = self.ficha(&id);
        // Se o app foi derrubado no meio de uma troca, a ficha não bate com o vídeo: refaz do zero.
        let existe = mp4::duracao(&destino).zip(antiga.jogadas.last()).is_some_and(|(d, j)| (d - j.1).abs() < 1.0);
        let todas = self.jogadas_da_semana(de, ate, c.semana_kills);
        // Tudo o que já entrou. Se você apagar o vídeo, ele só volta quando houver jogada nova.
        let memoria = dados().join("semana.txt");
        let ja = std::fs::read_to_string(&memoria).unwrap_or_default();
        let esquecidas: Vec<&str> = todas.iter().map(|j| j.chave.as_str()).filter(|k| !ja.lines().any(|l| l == *k)).collect();
        if !existe && esquecidas.is_empty() {
            return Ok(());
        }
        let novas: Vec<&Jogada> = todas.iter().filter(|j| !(existe && tem(&antiga, j))).collect();
        if !novas.is_empty() {
            if !self.tarefa("Atualizando as melhores da semana", || self.acrescentar(&destino, existe.then_some(&antiga), &novas))? {
                return Ok(());
            }
            // Uma versão mais curta dele que estivesse na lixeira não faz mais falta.
            let _ = std::fs::remove_file(c.lixeira_dir().join("Melhores").join(&nome));
            registro::anotar(&format!("melhores da semana: {} jogadas novas{}", novas.len(), if existe { "" } else { ", vídeo novo" }));
        }
        if !esquecidas.is_empty() {
            let linhas: Vec<&str> = ja.lines().chain(esquecidas).collect();
            let _ = std::fs::write(memoria, linhas[linhas.len().saturating_sub(1000)..].join("\n"));
        }
        let mut f = self.ficha(&id);
        let faltam: Vec<String> = todas.iter().map(|j| j.chave.clone()).filter(|k| !f.chaves.contains(k)).collect();
        if !faltam.is_empty() {
            f.chaves.extend(faltam);
            self.salvar_ficha(&id, &f)?;
        }
        Ok(())
    }

    /// Refaz o vídeo da semana com as jogadas novas no fim. Sem `antiga`, começa do zero.
    /// Falso se desistiu porque outra partida começou: fica para depois dela.
    fn acrescentar(&self, destino: &Path, antiga: Option<&Ficha>, novas: &[&Jogada]) -> Result<bool> {
        let tmp = dados().join("tmp");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp)?;
        // Os vídeos a emendar: o que já existe e cada pedaço das jogadas novas. De cada pedaço,
        // a jogada e onde ele começa no vídeo de origem.
        let mut videos: Vec<PathBuf> = antiga.iter().map(|_| destino.to_path_buf()).collect();
        let mut de = Vec::new();
        for (n, j) in novas.iter().enumerate() {
            let video = self.arquivo(&j.video)?;
            for (ini, fim) in &j.partes {
                let q = tmp.join(format!("{:03}.mp4", de.len()));
                de.push((n, ff::cortar(&video, *ini, *fim, &q)?));
                videos.push(q);
            }
        }
        let parte = destino.with_extension("parte.mp4");
        let juntar = || -> Result<bool> {
            // Se for preciso converter, converte o que é novo, e não o que já estava pronto.
            let modelo = if antiga.is_some() { 0 } else { videos.len() - 1 };
            let livre = || self.segundos_gravando().is_none();
            let Some(videos) = igualar::igualar(videos, modelo, self.encoder(), self.config().mbps, &livre)? else { return Ok(false) };
            let (prontos, chegando) = videos.split_at(antiga.iter().len());
            let mut onde = prontos.first().map_or(Ok(0.0), |p| ff::duracao(p))?;
            let (mut pedacos, mut origens) = (Vec::new(), Vec::new());
            for (p, (n, ini)) in chegando.iter().zip(&de) {
                let d = ff::duracao(p)?;
                pedacos.push((novas[*n].video.clone(), *ini, ini + d, onde));
                origens.push(novas[*n].origem.clone());
                onde += d;
            }
            std::fs::create_dir_all(destino.parent().unwrap())?;
            ff::montar(&videos, &parte, false)?;
            // A ficha antiga fica como está e ganha o que é novo no fim.
            let id = self.id_do_caminho(destino);
            let (nova, imagens) = self.somar_fichas(&pedacos, Some(origens));
            let mut f = antiga.cloned().unwrap_or_default();
            let favorito = self.ficha(&id).favorito; // você pode ter mudado há um instante
            if antiga.is_none() {
                self.esquecer(&id);
            }
            let mut eventos = f.eventos.unwrap_or_default();
            let n0 = eventos.iter().filter_map(|e| e.img).max().map_or(0, |n| n + 1);
            for (n, b) in imagens.iter().enumerate() {
                self.salvar_imagem(&id, n0 + n, b)?;
            }
            eventos.extend(nova.eventos.into_iter().flatten().map(|e| Evento { img: e.img.map(|n| n + n0), ..e }));
            f.jogadas.extend(nova.jogadas);
            f.origens.extend(nova.origens);
            f = Ficha { eventos: Some(eventos), saturacao: nova.saturacao, partida: None, favorito, ..f };
            mp4::renomear(&parte, destino).map_err(|e| {
                registro::anotar(&format!("melhores da semana: {e:#}"));
                anyhow!("O vídeo das melhores da semana está aberto em outro programa. As jogadas novas entram nele depois da próxima partida.")
            })?;
            self.salvar_ficha(&id, &f)?;
            let _ = std::fs::remove_file(dados().join("miniaturas").join(format!("{id}.jpg"))); // a capa pode ser outra
            Ok(true)
        };
        let r = juntar();
        let _ = std::fs::remove_dir_all(&tmp);
        r.inspect_err(|_| drop(std::fs::remove_file(&parte)))
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn kill(t: f64, round: u32) -> Evento {
        Evento { t, tipo: Tipo::Kill, img: None, round: Some(round) }
    }

    #[test]
    fn conta_as_kills_de_cada_round() {
        // A partida em Haven de 24/12: o round 2 tem um 3K em dois pedaços do vídeo.
        let ev = vec![kill(10.0, 2), kill(25.0, 2), kill(30.0, 2), kill(45.0, 6), kill(60.0, 8), kill(60.0, 8)];
        let f = Ficha { eventos: Some(ev), jogadas: vec![(0.0, 15.0), (15.0, 35.0), (35.0, 50.0), (50.0, 65.0)], ..Default::default() };
        assert_eq!(feitos(&f), [Feito { kills: 3, round: 2, t: 10.0, ate: 30.0 }, Feito { kills: 2, round: 8, t: 60.0, ate: 60.0 }]);
        // Sem saber o round, não arrisca.
        let sem = Ficha { eventos: Some(vec![Evento { round: None, ..kill(1.0, 1) }, Evento { round: None, ..kill(2.0, 1) }]), ..Default::default() };
        assert!(feitos(&sem).is_empty());
        // Mata-mata tem um round só, com todas as kills da partida.
        let mata = Ficha { partida: Some(Resumo { modo: Some("Mata-mata".into()), ..Default::default() }), ..f.clone() };
        assert!(feitos(&mata).is_empty());
        let novo = |rounds| Resumo { modo: Some("ModoNovo".into()), rounds: Some(rounds), ..Default::default() };
        assert!(tem_rounds(&novo(12)) && !tem_rounds(&novo(1)));
    }

    #[test]
    fn um_4k_em_duas_partes_vira_um_clipe_so() {
        // A partida em Sunset de 26/12: no round 17, duas kills, uma pausa e mais duas.
        let ev = vec![kill(206.0, 12), kill(221.0, 17), kill(225.0, 17), kill(240.0, 17), kill(243.0, 17), kill(258.0, 18), kill(273.0, 18)];
        let f = Ficha { eventos: Some(ev), jogadas: vec![(196.0, 211.0), (211.0, 230.0), (230.0, 248.0), (248.0, 263.0), (263.0, 278.0)], ..Default::default() };
        let clipes = |f: &Ficha| clipes(f, 10.0, 5.0);
        let c: Vec<_> = clipes(&f).into_iter().map(|c| (c.ini, c.fim, c.round, c.kills)).collect();
        assert_eq!(c, [(196.0, 211.0, Some(12), 1), (211.0, 248.0, Some(17), 4), (248.0, 278.0, Some(18), 2)]);
        // Em mata-mata não há rounds, e na partida inteira as jogadas não estão coladas.
        let mata = Ficha { partida: Some(Resumo { modo: Some("Mata-mata".into()), ..Default::default() }), ..f.clone() };
        assert_eq!(clipes(&mata).len(), 5);
        let solta = Ficha { jogadas: vec![(211.0, 230.0), (235.0, 248.0)], ..f };
        assert_eq!(clipes(&solta).iter().map(|c| c.kills).collect::<Vec<_>>(), [2, 2]);
        // Com uma folga enorme nos ajustes, uma jogada só atravessa três rounds.
        let longa = Ficha { jogadas: vec![(150.0, 300.0)], ..solta };
        let c: Vec<_> = clipes(&longa).into_iter().map(|c| (c.ini, c.fim, c.round, c.kills)).collect();
        assert_eq!(c, [(150.0, 211.0, Some(12), 1), (213.5, 248.0, Some(17), 4), (250.5, 300.0, Some(18), 2)]);
    }

    #[test]
    fn mesmo_round_de_partidas_diferentes_nao_se_mistura() {
        let f = Ficha {
            eventos: Some(vec![kill(8.0, 5), kill(9.0, 5), kill(20.0, 5), kill(21.0, 5), kill(22.0, 5)]),
            jogadas: vec![(0.0, 13.0), (13.0, 26.0)],
            origens: vec!["Yoru em Haven, 24/12 17h55".into(), "Clove em Lotus, 26/12 09h10".into()],
            ..Default::default()
        };
        assert_eq!(feitos(&f).iter().map(|x| x.kills).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(clipes(&f, 8.0, 4.0).iter().map(|x| x.kills).collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn a_jogada_fica_enxuta_e_dentro_do_corte() {
        let cortes = [(0.0, 15.0), (15.0, 35.0)];
        assert_eq!(partes(&[10.0, 25.0, 30.0], &cortes, 35.0), [(2.0, 14.0), (17.0, 34.0)]);
        // Sem cortes (a partida inteira), junta as kills próximas.
        assert_eq!(partes(&[100.0, 105.0, 200.0], &[], 900.0), [(92.0, 109.0), (192.0, 204.0)]);
        assert_eq!(partes(&[3.0], &[(0.0, 5.0)], 5.0), [(0.0, 5.0)]);
    }

    #[test]
    fn cada_partida_poe_as_melhores_dela() {
        let j = |round, kills, durou| Jogada { round, kills, durou, ..Default::default() };
        let rounds = |v: Vec<Jogada>| v.iter().map(|j| j.round).collect::<Vec<_>>();
        // A partida em Sunset de 26/12: dois 4K, um 3K e cinco duplas.
        let sunset = || vec![j(1, 4, 9.0), j(4, 2, 1.0), j(9, 3, 7.0), j(17, 4, 22.0), j(18, 2, 15.0)];
        assert_eq!(rounds(da_partida(sunset(), 3)), [1, 9, 17]);
        assert_eq!(rounds(da_partida(sunset(), 4)), [1, 17]);
        assert_eq!(da_partida(sunset(), 2).len(), 5);
        // Uma partida só com duplas entra com a mais rápida, para o vídeo sempre andar.
        let fraca = || vec![j(2, 2, 6.0), j(5, 2, 0.5), j(8, 2, 3.0)];
        assert_eq!(rounds(da_partida(fraca(), 3)), [5]);
        assert!(da_partida(fraca(), 4).is_empty() && da_partida(vec![], 3).is_empty());
    }

    #[test]
    fn a_mesma_jogada_nao_entra_duas_vezes() {
        let j = |chave: &str, origem: &str, round| Jogada { chave: chave.into(), origem: origem.into(), round, ..Default::default() };
        // Como a 0.8 guardava: só a origem de cada jogada, com a mesma partida em dois pedaços.
        let da_08 = Ficha {
            eventos: Some(vec![kill(8.0, 5), kill(9.0, 5), kill(20.0, 5), kill(33.0, 7)]),
            jogadas: vec![(0.0, 13.0), (13.0, 26.0), (26.0, 40.0)],
            origens: vec!["Yoru em Haven, 24/12 17h55".into(), "Hush em Sunset, 26/12 13h09".into(), "Hush em Sunset, 26/12 13h09".into()],
            ..Default::default()
        };
        assert!(tem(&da_08, &j("a", "Yoru em Haven, 24/12 17h55", 5)) && tem(&da_08, &j("b", "Hush em Sunset, 26/12 13h09", 7)));
        assert!(!tem(&da_08, &j("a", "Yoru em Haven, 24/12 17h55", 7)) && !tem(&da_08, &j("c", "Clove em Lotus, 26/12 15h00", 5)));
        // Daí em diante vale a chave, mesmo que a data do arquivo mude.
        let nova = Ficha { chaves: vec!["a".into()], ..Default::default() };
        assert!(tem(&nova, &j("a", "", 5)) && !tem(&nova, &j("b", "", 5)));
    }

    #[test]
    fn a_semana_vai_de_segunda_a_domingo() {
        let em = |a, m, d, h| Local.with_ymd_and_hms(a, m, d, h, 30, 0).unwrap().timestamp() as u64;
        let (segunda, de, ate) = semana_de(em(2026, 12, 26, 8));
        assert_eq!(segunda, NaiveDate::from_ymd_opt(2026, 12, 21).unwrap());
        assert!((de..ate).contains(&em(2026, 12, 21, 0)) && (de..ate).contains(&em(2026, 12, 27, 23)));
        assert!(!(de..ate).contains(&em(2026, 12, 20, 23)) && !(de..ate).contains(&em(2026, 12, 28, 0)));
    }
}
