use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// De onde vem a cor (vibrance) gravada no vídeo.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Cor {
    /// Igual ao monitor: o nível da placa com o jogo em foco ou o do vibranceGUI.
    Monitor,
    Fixa,
    Original,
}

/// O que apagar quando os vídeos passam do limite. Favoritos nunca entram.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Limpeza {
    /// Só partidas inteiras: kills nunca somem sozinhas.
    Partidas,
    Tudo,
    Nada,
}

/// Configuração antiga (até a 0.4), só para converter.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Modo {
    Kills,
    Completa,
    Ambos,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub pasta: PathBuf,
    /// Pastas de outros gravadores (ex.: OBS), só leitura.
    pub pastas_extras: Vec<PathBuf>,
    #[serde(skip_serializing)]
    modo: Option<Modo>,
    /// Um vídeo por partida, com todas as suas kills.
    pub destaques: bool,
    /// Também um arquivo separado para cada jogada.
    pub clipes: bool,
    /// Também a partida do começo ao fim.
    pub inteira: bool,
    pub gravar_sozinho: bool,
    pub iniciar_com_windows: bool,
    /// Avisar na bandeja quando o vídeo da partida ficar pronto.
    pub avisar: bool,
    /// Perguntar ao GitHub, uma vez por dia, se saiu uma versão nova.
    pub avisar_versao: bool,
    /// Fechar a janela encerra o app, em vez de deixá-lo na bandeja.
    pub fechar_encerra: bool,
    /// Já explicou que o app continua na bandeja.
    pub avisou_bandeja: bool,
    pub antes_s: f64,
    pub depois_s: f64,
    /// Vale só para os arquivos por jogada.
    pub minimo_kills: usize,
    pub mbps: u32,
    /// Altura do vídeo: 1080 ou 1440 (esta, só se a janela do jogo tiver tudo isso).
    pub linhas: u32,
    pub fps: u32,
    /// Numa tela que não é 16:9: "barras", "jogo" (do formato do jogo) ou "esticar".
    pub proporcao: String,
    /// Só o que o jogo toca, ou tudo o que toca no PC.
    pub so_som_do_jogo: bool,
    /// De qual microfone gravar a voz. Vazio: nenhum. "padrao": o do Windows.
    pub microfone: String,
    /// 100 = como ela chega.
    pub microfone_volume: u32,
    /// Tirar o ruído da voz: "desligado", "normal" ou "forte".
    pub microfone_ruido: String,
    /// Guardar também o jogo e a voz cada um na sua faixa, para editar.
    pub faixas_separadas: bool,
    pub cor: Cor,
    /// Na escala do painel da NVIDIA: 50 é neutro, 100 é o máximo.
    pub cor_pct: u32,
    /// 0 = sem limite.
    pub limite_gb: u64,
    pub limpeza: Limpeza,
    /// Depois de quantos dias o que está na lixeira some de vez. 0 = nunca sozinho.
    pub lixeira_dias: u64,
    /// Juntar sozinho as melhores jogadas de cada semana.
    pub semana: bool,
    /// Kills no mesmo round para uma jogada entrar nelas. Com 3, uma partida sem nenhuma
    /// entra com a melhor dupla.
    pub semana_kills: u32,
    /// Atalhos que funcionam dentro do jogo, como "Alt+B".
    pub atalho_marcar: String,
    pub atalho_gravar: String,
    /// As cores do app.
    pub tema: String,
    /// Até onde esta configuração já foi atualizada. Sem o campo, é de antes da 1.0.
    #[serde(default)]
    revisao: u32,
}

impl Default for Config {
    fn default() -> Self {
        let casa = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_default();
        Self {
            pasta: PathBuf::from(casa).join("Videos").join("ValRecord"),
            pastas_extras: vec![],
            modo: None,
            destaques: true,
            clipes: true,
            inteira: false,
            gravar_sozinho: true,
            iniciar_com_windows: false,
            avisar: true,
            avisar_versao: true,
            fechar_encerra: false,
            avisou_bandeja: false,
            antes_s: 8.0,
            depois_s: 4.0,
            minimo_kills: 2,
            mbps: 20,
            linhas: 1080,
            fps: 60,
            proporcao: "barras".into(),
            so_som_do_jogo: true,
            microfone: String::new(),
            microfone_volume: 100,
            microfone_ruido: "normal".into(),
            faixas_separadas: false,
            cor: Cor::Monitor,
            cor_pct: 75,
            limite_gb: 50,
            limpeza: Limpeza::Partidas,
            lixeira_dias: 7,
            semana: true,
            semana_kills: 3,
            atalho_marcar: crate::atalhos::MARCAR.into(),
            atalho_gravar: crate::atalhos::GRAVAR.into(),
            tema: "padrao".into(),
            revisao: 1,
        }
    }
}

/// Onde fica a pasta interna do app, sem criá-la.
pub fn base() -> PathBuf {
    let casa = || PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share");
    std::env::var("LOCALAPPDATA").map_or_else(|_| casa(), PathBuf::from).join("ValRecord")
}

/// Pasta interna do app (configuração, fichas dos vídeos, miniaturas, log).
pub fn dados() -> PathBuf {
    let p = base();
    for sub in ["videos", "miniaturas"] {
        let _ = std::fs::create_dir_all(p.join(sub));
    }
    p
}

/// Grava inteiro ou não grava: uma queda no meio não estraga o arquivo antigo.
pub fn salvar_json(p: &std::path::Path, v: &impl Serialize) -> anyhow::Result<()> {
    let tmp = p.with_extension("novo");
    std::fs::write(&tmp, serde_json::to_vec(v)?)?;
    std::fs::rename(tmp, p)?;
    Ok(())
}

impl Config {
    pub fn ler() -> Self {
        let c = std::fs::read(dados().join("config.json")).ok().and_then(|b| serde_json::from_slice::<Self>(&b).ok());
        c.unwrap_or_default().converter()
    }
    fn converter(mut self) -> Self {
        // Um ajuste editado à mão e errado não pode impedir de trocar o outro.
        if !crate::atalhos::valido(&self.atalho_marcar) || !crate::atalhos::valido(&self.atalho_gravar) {
            (self.atalho_marcar, self.atalho_gravar) = (crate::atalhos::MARCAR.into(), crate::atalhos::GRAVAR.into());
        }
        if let Some(m) = self.modo.take() {
            self.destaques = m != Modo::Completa;
            self.inteira = m != Modo::Kills;
        }
        if self.revisao < 1 {
            // Os clipes por jogada ficaram desligados quando os destaques viraram um vídeo só.
            (self.clipes, self.minimo_kills, self.revisao) = (true, self.minimo_kills.max(2), 1);
        }
        self
    }
    pub fn validar(mut self) -> Self {
        self.antes_s = self.antes_s.clamp(1.0, 60.0);
        self.depois_s = self.depois_s.clamp(1.0, 60.0);
        self.mbps = self.mbps.clamp(5, 80);
        self.linhas = if self.linhas >= 1440 { 1440 } else { 1080 };
        self.fps = if self.fps >= 120 { 120 } else { 60 };
        if !matches!(&self.proporcao[..], "barras" | "jogo" | "esticar") {
            self.proporcao = Self::default().proporcao;
        }
        self.cor_pct = self.cor_pct.clamp(50, 100);
        self.microfone_volume = self.microfone_volume.min(200);
        if !matches!(&self.microfone_ruido[..], "desligado" | "normal" | "forte") {
            self.microfone_ruido = Self::default().microfone_ruido;
        }
        if self.microfone.len() > 300 || self.microfone.chars().any(char::is_control) {
            self.microfone.clear();
        }
        self.minimo_kills = self.minimo_kills.clamp(1, 5);
        self.semana_kills = self.semana_kills.clamp(2, 5);
        self.lixeira_dias = self.lixeira_dias.min(3650);
        if self.tema.is_empty() || self.tema.len() > 24 || !self.tema.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
            self.tema = Self::default().tema; // o nome vai para dentro da página
        }
        // Sem nenhuma opção, a gravação não serviria para nada.
        self.destaques |= !self.clipes && !self.inteira;
        self
    }
    pub fn salvar(&self) -> anyhow::Result<()> {
        salvar_json(&dados().join("config.json"), self)
    }
    pub fn destaques_dir(&self) -> PathBuf {
        self.pasta.join("Destaques")
    }
    pub fn clipes_dir(&self) -> PathBuf {
        self.pasta.join("Clipes")
    }
    pub fn partidas_dir(&self) -> PathBuf {
        self.pasta.join("Partidas")
    }
    pub fn melhores_dir(&self) -> PathBuf {
        self.pasta.join("Melhores")
    }
    pub fn verticais_dir(&self) -> PathBuf {
        self.pasta.join("Verticais")
    }
    pub fn envios_dir(&self) -> PathBuf {
        self.pasta.join("Para enviar")
    }
    pub fn lixeira_dir(&self) -> PathBuf {
        self.pasta.join("Lixeira")
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    #[test]
    fn converte_a_configuracao_da_versao_antiga() {
        let ler = |j: &str| serde_json::from_str::<Config>(j).unwrap().converter();
        let c = ler(r#"{"pasta":"D:\\Vídeos","modo":"kills","antes_s":8.0,"limite_gb":100,"cor_partida":false}"#);
        assert_eq!((c.destaques, c.inteira, c.limite_gb), (true, false, 100));
        let c = ler(r#"{"modo":"ambos"}"#);
        assert!(c.destaques && c.inteira);
        // A opção nova vale daí em diante.
        let j = serde_json::to_string(&Config { inteira: false, ..c }).unwrap();
        assert!(!j.contains("modo") && !ler(&j).inteira);
        assert!(Config { destaques: false, clipes: false, ..Config::default() }.validar().destaques);
    }
    #[test]
    fn a_1_0_religa_os_clipes_uma_vez_so() {
        let ler = |j: &str| serde_json::from_str::<Config>(j).unwrap().converter();
        // A configuração do Felipe na 0.8.1, com um ajuste que não existe mais.
        let c = ler(r#"{"clipes":false,"minimo_kills":2,"antes_s":10.0,"cor":"original","discord_mb":50}"#);
        assert_eq!((c.clipes, c.minimo_kills, c.antes_s, c.cor), (true, 2, 10.0, Cor::Original));
        assert_eq!(ler(r#"{"clipes":false,"minimo_kills":1}"#).minimo_kills, 2);
        // Desligar depois disso continua valendo.
        let c = ler(&serde_json::to_string(&Config { clipes: false, minimo_kills: 1, ..c }).unwrap());
        assert_eq!((c.clipes, c.minimo_kills), (false, 1));
        assert!(Config::default().clipes);
    }
    #[test]
    fn o_tema_nao_leva_nada_estranho_para_a_pagina() {
        let tema = |t: &str| Config { tema: t.into(), ..Config::default() }.validar().tema;
        assert_eq!((tema("por-do-sol"), tema("x\" onload=\"y"), tema("")), ("por-do-sol".into(), "padrao".into(), "padrao".into()));
    }
}
