//! Atalhos globais pelo Windows (RegisterHotKey): Alt+B marca, Alt+F7 grava ou para.
//! Não lê o teclado nem toca no jogo; o Windows só avisa quando a combinação é usada.
use crate::app::App;
use std::sync::Arc;

#[cfg(windows)]
pub fn ouvir(app: Arc<App>) {
    use std::sync::atomic::Ordering::SeqCst;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    std::thread::spawn(move || unsafe {
        let nulo = std::ptr::null_mut();
        let b = RegisterHotKey(nulo, 1, MOD_ALT | MOD_NOREPEAT, b'B' as u32);
        let f7 = RegisterHotKey(nulo, 2, MOD_ALT | MOD_NOREPEAT, VK_F7 as u32);
        if b == 0 || f7 == 0 {
            app.info("Outro programa já usa Alt+B ou Alt+F7 (o Insights, por exemplo). A gravação automática funciona do mesmo jeito; para usar os atalhos, feche-o e reabra o ValRecord.");
        }
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, nulo, 0, 0) > 0 {
            if m.message != WM_HOTKEY {
                continue;
            }
            match m.wParam {
                1 => {
                    app.marcar();
                }
                _ if app.segundos_gravando().is_some() => app.parar.store(true, SeqCst),
                _ => app.iniciar.store(true, SeqCst),
            }
        }
    });
}

#[cfg(not(windows))]
pub fn ouvir(_: Arc<App>) {}
