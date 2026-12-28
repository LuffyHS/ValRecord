//! O resultado de cada partida, para as estatísticas por mapa e agente. Fica fora das fichas
//! dos vídeos: apagar um vídeo não apaga a partida dos números.
use crate::app::{App, Resumo};
use crate::config::{dados, salvar_json};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Historico {
    /// As partidas de antes deste arquivo existir já vieram das fichas dos vídeos.
    importou: bool,
    partidas: Vec<Resumo>,
}

static UM: Mutex<()> = Mutex::new(());

fn ler() -> Historico {
    std::fs::read(dados().join("partidas.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Uma gravação que caiu e voltou conta a mesma partida em pedaços: eles se somam.
fn somar(v: &mut Vec<Resumo>, r: &Resumo) {
    // Parou antes de acontecer alguma coisa: não é uma partida.
    if r.inicio.is_none() || (r.kills + r.mortes + r.assists == 0 && r.venceu.is_none()) {
        return;
    }
    match v.iter_mut().find(|x| x.inicio == r.inicio) {
        Some(x) => {
            *x = Resumo {
                kills: x.kills + r.kills,
                mortes: x.mortes + r.mortes,
                assists: x.assists + r.assists,
                venceu: r.venceu.or(x.venceu),
                rounds: r.rounds.max(x.rounds),
                fps: r.fps.or(x.fps),
                agente: r.agente.clone().or(x.agente.take()),
                ..r.clone()
            }
        }
        None => v.push(r.clone()),
    }
}

/// O destaque e a partida inteira contam a mesma história: vale um só. `videos`: (data, resumo),
/// com as partidas inteiras primeiro.
fn das_fichas(videos: Vec<(u64, Resumo)>) -> Vec<Resumo> {
    let (mut v, mut vistos) = (Vec::new(), Vec::<(Option<u64>, u64)>::new());
    for (data, r) in videos {
        if vistos.iter().any(|(i, d)| *i == r.inicio && d.abs_diff(data) < 120) {
            continue;
        }
        vistos.push((r.inicio, data));
        // Até a 0.8 a ficha não dizia quando a partida começou.
        somar(&mut v, &Resumo { inicio: r.inicio.or(Some(data)), ..r });
    }
    v
}

fn com_as_antigas(app: &App) -> Historico {
    let mut h = ler();
    if !h.importou {
        let mut videos: Vec<_> = app.videos().into_iter().filter(|v| matches!(v.tipo, "partida" | "destaque")).collect();
        videos.sort_by_key(|v| v.tipo != "partida");
        let antigas = das_fichas(videos.into_iter().filter_map(|v| Some((v.data, v.ficha.partida?))).collect());
        let novas: Vec<_> = antigas.into_iter().filter(|a| h.partidas.iter().all(|p| p.inicio != a.inicio)).collect();
        h.partidas.extend(novas);
        h.importou = true;
        let _ = salvar_json(&dados().join("partidas.json"), &h);
    }
    h
}

/// Uma partida acabou de ser gravada. As antigas já vieram quando o app abriu.
pub fn anotar(app: &App, r: &Resumo) {
    let _um = UM.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = com_as_antigas(app);
    somar(&mut h.partidas, r);
    if let Err(e) = salvar_json(&dados().join("partidas.json"), &h) {
        crate::registro::anotar(&format!("não consegui guardar as estatísticas: {e}"));
    }
}

pub fn partidas(app: &App) -> Vec<Resumo> {
    let _um = UM.lock().unwrap_or_else(|e| e.into_inner());
    com_as_antigas(app).partidas
}

#[cfg(test)]
mod testes {
    use super::*;

    fn r(inicio: Option<u64>, kills: u32, venceu: Option<bool>) -> Resumo {
        Resumo { inicio, kills, mortes: 1, venceu, mapa: Some("Lotus".into()), ..Default::default() }
    }

    #[test]
    fn uma_partida_em_pedacos_e_uma_so() {
        let mut v = Vec::new();
        somar(&mut v, &r(Some(1000), 3, None));
        somar(&mut v, &r(Some(1000), 9, Some(true)));
        somar(&mut v, &r(Some(5000), 7, Some(false)));
        somar(&mut v, &Resumo { inicio: Some(9000), ..Default::default() });
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].kills, v[0].mortes, v[0].venceu), (12, 2, Some(true)));
    }

    #[test]
    fn destaque_e_partida_inteira_contam_uma_vez() {
        let v = das_fichas(vec![
            (2000, r(Some(1000), 12, Some(true))),
            (2003, r(Some(1000), 12, Some(true))),
            // Caiu e voltou: dois vídeos da mesma partida, longe um do outro.
            (4000, r(Some(3000), 5, None)),
            (5000, r(Some(3000), 4, Some(false))),
            // Fichas antigas, sem a hora do começo.
            (8000, r(None, 6, None)),
            (8010, r(None, 6, None)),
            (9500, r(None, 2, None)),
        ]);
        assert_eq!(v.iter().map(|x| x.kills).collect::<Vec<_>>(), [12, 9, 6, 2]);
    }
}
