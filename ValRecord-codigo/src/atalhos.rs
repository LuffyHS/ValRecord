//! Atalhos globais pelo Windows (RegisterHotKey): um marca o momento, o outro grava ou para.
//! Não lê o teclado nem toca no jogo; o Windows só avisa quando a combinação é usada.
use crate::app::App;
use std::sync::Arc;

pub const MARCAR: &str = "Alt+B";
pub const GRAVAR: &str = "Alt+F7";

const ALT: u32 = 1;
const CTRL: u32 = 2;
const SHIFT: u32 = 4;

/// Uma combinação, com os números que o Windows usa para as teclas.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Combinacao {
    mods: u32,
    tecla: u32,
}

/// Lê "Ctrl+Alt+F7". Só aceita o que não atrapalha o uso normal do teclado.
fn ler(texto: &str) -> Option<Combinacao> {
    let mut partes: Vec<&str> = texto.split('+').collect();
    let nome = partes.pop()?;
    let mut mods = 0;
    for m in partes {
        let m = match m {
            "Alt" => ALT,
            "Ctrl" => CTRL,
            "Shift" => SHIFT,
            _ => return None,
        };
        if mods & m != 0 {
            return None;
        }
        mods |= m;
    }
    let funcao = nome.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=24).contains(n));
    let tecla = match (nome.as_bytes(), funcao) {
        (_, Some(12)) => return None, // o Windows reserva o F12
        (_, Some(n)) => 0x70 + n - 1,
        ([c @ (b'A'..=b'Z' | b'0'..=b'9')], _) => *c as u32,
        _ => match nome {
            "PageUp" => 0x21,
            "PageDown" => 0x22,
            "End" => 0x23,
            "Home" => 0x24,
            "Insert" => 0x2D,
            "Delete" => 0x2E,
            _ => return None,
        },
    };
    // Uma letra sozinha, ou só com Shift, deixaria de funcionar em todos os programas.
    let livre = mods & (ALT | CTRL) != 0 || funcao.is_some();
    // Fechar a janela e o Ctrl+Alt+Del são do Windows.
    let do_windows = (mods == ALT && funcao == Some(4)) || (mods & (ALT | CTRL) == ALT | CTRL && nome == "Delete");
    (livre && !do_windows).then_some(Combinacao { mods, tecla })
}
pub fn valido(texto: &str) -> bool {
    ler(texto).is_some()
}

/// Troca os dois atalhos na hora. Se um dos que mudaram não puder ser usado, ficam os de antes.
pub fn trocar(antes: [&str; 2], novos: [&str; 2]) -> Result<(), String> {
    if let Some(n) = novos.iter().find(|n| !valido(n)) {
        return Err(format!("{n} não serve como atalho. Use Ctrl ou Alt com outra tecla, ou uma tecla F."));
    }
    if ler(novos[0]) == ler(novos[1]) {
        return Err("Os dois atalhos não podem ser iguais.".into());
    }
    if antes == novos {
        return Ok(());
    }
    pedir(antes, novos)
}

#[cfg(windows)]
mod janela {
    use super::*;
    use std::sync::atomic::Ordering::SeqCst;
    use std::sync::mpsc::{channel, Sender};
    use std::sync::Mutex;
    use std::time::Duration;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    struct Troca {
        antes: [String; 2],
        novos: [String; 2],
        resposta: Sender<Result<(), String>>,
    }
    /// O Windows só aceita mexer num atalho pela thread que o registrou.
    static DONA: Mutex<Option<(u32, Sender<Troca>)>> = Mutex::new(None);

    /// Verdadeiro se o Windows aceitou. `n` é 0 (marcar) ou 1 (gravar).
    fn registrar(n: usize, texto: &str) -> bool {
        let nulo = std::ptr::null_mut();
        unsafe {
            UnregisterHotKey(nulo, n as i32 + 1);
            ler(texto).is_some_and(|c| RegisterHotKey(nulo, n as i32 + 1, c.mods | MOD_NOREPEAT, c.tecla) != 0)
        }
    }
    fn soltar() {
        for n in [1, 2] {
            unsafe { UnregisterHotKey(std::ptr::null_mut(), n) };
        }
    }
    fn aplicar(antes: &[String; 2], novos: &[String; 2]) -> Result<(), String> {
        soltar(); // os dois saem antes: assim dá para trocar um pelo outro
        let deu = [registrar(0, &novos[0]), registrar(1, &novos[1])];
        // Um que já não funcionava e não mudou não impede a troca do outro.
        let Some(n) = (0..2).find(|&n| !deu[n] && antes[n] != novos[n]) else { return Ok(()) };
        soltar();
        registrar(0, &antes[0]);
        registrar(1, &antes[1]);
        Err(format!("Outro programa já usa {}. Escolha outra combinação.", novos[n]))
    }

    pub fn pedir(antes: [&str; 2], novos: [&str; 2]) -> Result<(), String> {
        let (tx, rx) = channel();
        {
            let dona = DONA.lock().unwrap_or_else(|e| e.into_inner());
            let Some((id, fila)) = dona.as_ref() else { return Ok(()) }; // ainda abrindo: valem ao começar
            let t = Troca { antes: antes.map(String::from), novos: novos.map(String::from), resposta: tx };
            if fila.send(t).is_err() || unsafe { PostThreadMessageW(*id, WM_APP, 0, 0) } == 0 {
                return Err("Não consegui trocar o atalho. Abra o ValRecord de novo.".into());
            }
        }
        rx.recv_timeout(Duration::from_secs(3)).unwrap_or_else(|_| Err("O Windows não respondeu. Tente de novo.".into()))
    }

    pub fn ouvir(app: Arc<App>) {
        std::thread::spawn(move || unsafe {
            let nulo = std::ptr::null_mut();
            let mut m: MSG = std::mem::zeroed();
            PeekMessageW(&mut m, nulo, WM_USER, WM_USER, PM_NOREMOVE); // cria a fila de mensagens
            let (tx, trocas) = channel();
            let c = {
                // Com a trava, uma troca feita agora espera e vem depois destes.
                let mut dona = DONA.lock().unwrap_or_else(|e| e.into_inner());
                *dona = Some((GetCurrentThreadId(), tx));
                app.config()
            };
            let ocupados: Vec<_> = [c.atalho_marcar, c.atalho_gravar].into_iter().enumerate().filter(|(n, t)| !registrar(*n, t)).map(|(_, t)| t).collect();
            if !ocupados.is_empty() {
                app.info(&format!("Outro programa já usa {} (o Insights, por exemplo). A gravação automática funciona do mesmo jeito. Para usar o atalho, escolha outro em Ajustes, Atalhos.", ocupados.join(" e ")));
            }
            while GetMessageW(&mut m, nulo, 0, 0) > 0 {
                match (m.message, m.wParam) {
                    (WM_APP, _) => {
                        while let Ok(t) = trocas.try_recv() {
                            let _ = t.resposta.send(aplicar(&t.antes, &t.novos));
                        }
                    }
                    (WM_HOTKEY, 1) => {
                        app.marcar();
                    }
                    (WM_HOTKEY, _) if app.segundos_gravando().is_some() => app.parar.store(true, SeqCst),
                    (WM_HOTKEY, _) => app.iniciar.store(true, SeqCst),
                    _ => {}
                }
            }
        });
    }

    #[cfg(test)]
    mod testes {
        use super::*;
        /// Usa combinações improváveis; o Windows as solta quando a thread termina.
        #[test]
        fn ocupado_volta_para_o_anterior() {
            let t = |a: &str, b: &str| [a.to_string(), b.to_string()];
            let velhos = t("Ctrl+Alt+Shift+F20", "Ctrl+Alt+Shift+F21");
            let (pronto_tx, pronto) = channel();
            let (fim, espera) = channel::<()>();
            let outro = std::thread::spawn(move || {
                pronto_tx.send(registrar(0, "Ctrl+Alt+Shift+F22")).unwrap();
                let _ = espera.recv();
                soltar();
            });
            assert!(pronto.recv().unwrap());
            assert!(aplicar(&velhos, &velhos).is_ok());
            let e = aplicar(&velhos, &t("Ctrl+Alt+Shift+F22", "Ctrl+Alt+Shift+F21")).unwrap_err();
            assert!(e.contains("F22"), "{e}");
            // Os de antes continuam registrados por nós: outra thread não consegue usá-los.
            assert!(!std::thread::spawn(|| registrar(0, "Ctrl+Alt+Shift+F20")).join().unwrap());
            // Trocar um pelo outro funciona.
            assert!(aplicar(&velhos, &t("Ctrl+Alt+Shift+F21", "Ctrl+Alt+Shift+F20")).is_ok());
            drop(fim);
            outro.join().unwrap();
            soltar();
        }
    }
}
#[cfg(windows)]
pub use janela::ouvir;
#[cfg(windows)]
use janela::pedir;

#[cfg(not(windows))]
pub fn ouvir(_: Arc<App>) {}
#[cfg(not(windows))]
fn pedir(_: [&str; 2], _: [&str; 2]) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod testes {
    use super::*;
    #[test]
    fn combinacoes() {
        assert_eq!(ler("Alt+B"), Some(Combinacao { mods: ALT, tecla: 0x42 }));
        assert_eq!(ler("Alt+F7"), Some(Combinacao { mods: ALT, tecla: 0x76 }));
        assert_eq!(ler("Shift+Ctrl+9"), ler("Ctrl+Shift+9"));
        for bom in [MARCAR, GRAVAR, "F9", "Shift+F1", "Ctrl+Insert", "Alt+PageUp", "F24"] {
            assert!(valido(bom), "{bom}");
        }
        for ruim in ["", "+", "B", "Shift+B", "Home", "Alt", "Alt+", "Alt+Alt+B", "Alt+F4", "F12", "F0", "F25", "Ctrl+Alt+Delete", "Alt+Tab", "alt+b", "Alt+<b>", "Win+B"] {
            assert!(!valido(ruim), "{ruim}");
        }
    }
    #[test]
    fn troca_recusa_iguais_e_invalidos() {
        assert!(trocar([MARCAR, GRAVAR], ["Alt+F7", GRAVAR]).is_err());
        assert!(trocar([MARCAR, GRAVAR], ["Ctrl+Shift+K", "Shift+Ctrl+K"]).is_err());
        assert!(trocar([MARCAR, GRAVAR], ["B", GRAVAR]).is_err());
        assert!(trocar([MARCAR, GRAVAR], [MARCAR, GRAVAR]).is_ok());
    }
}
