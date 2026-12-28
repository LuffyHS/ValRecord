//! Ícone ao lado do relógio (área de ícones ocultos) e o menu dele.
use crate::app::App;
use std::sync::Arc;

#[cfg(not(windows))]
mod win {
    use super::*;
    pub fn mostrar(_: Arc<App>) {}
    pub fn remover() {}
    pub fn balao(_: Option<String>, _: &str, _: &str) {}
}
pub use win::{mostrar, remover};

/// Abre a janela do app, ou a traz para a frente.
pub fn abrir(app: &Arc<App>) {
    let a = app.clone();
    crate::sistema::abrir_janela(&crate::servidor::endereco(), move || fechou(&a));
}

/// O usuário fechou a janela: o app segue na bandeja, a não ser que ele prefira encerrar.
fn fechou(app: &Arc<App>) {
    let c = app.config();
    if c.fechar_encerra && app.segundos_gravando().is_none() {
        app.encerrar();
    }
    if !c.avisou_bandeja {
        let _ = app.mudar_config(&serde_json::json!({ "avisou_bandeja": true }));
        win::balao(None, "O ValRecord continua aqui", "Ele grava suas partidas sozinho. Para fechar de vez, clique com o botão direito neste ícone e em Encerrar.");
    }
}

/// Aviso ao lado do relógio. Clicar nele abre o vídeo.
pub fn avisar(video: String, titulo: &str, texto: &str) {
    win::balao(Some(video), titulo, texto);
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering::SeqCst};
    use std::sync::{Mutex, OnceLock};
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const AVISO: u32 = WM_APP + 1;
    const BALAO: u32 = WM_APP + 2;
    const CLICOU_NO_BALAO: u32 = WM_USER + 5;
    const ABRIR: usize = 1;
    const GRAVAR: usize = 2;
    const CLIPES: usize = 3;
    const SAIR: usize = 4;

    struct Estado {
        app: Arc<App>,
        normal: isize,
        gravando: isize,
    }
    static ESTADO: OnceLock<Estado> = OnceLock::new();
    static JANELA: AtomicIsize = AtomicIsize::new(0);
    /// Título e texto do próximo balão, e o vídeo que ele abre.
    static TEXTO: Mutex<Option<(String, String)>> = Mutex::new(None);
    static VIDEO: Mutex<Option<String>> = Mutex::new(None);
    static BARRA_CRIADA: AtomicU32 = AtomicU32::new(0);
    /// Minutos gravados no último desenho, -1 parado, -2 ainda sem ícone.
    static DESENHO: AtomicIsize = AtomicIsize::new(-2);

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    fn icone(png: &[u8]) -> isize {
        unsafe { CreateIconFromResourceEx(png.as_ptr(), png.len() as u32, 1, 0x0003_0000, 32, 32, 0) as isize }
    }
    fn base(h: HWND) -> NOTIFYICONDATAW {
        let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = h;
        d.uID = 1;
        d
    }

    fn copiar(para: &mut [u16], texto: &str) {
        let cabe = para.len() - 1;
        for (a, b) in para.iter_mut().zip(texto.encode_utf16().take(cabe).chain([0])) {
            *a = b;
        }
    }

    pub fn balao(video: Option<String>, titulo: &str, texto: &str) {
        *VIDEO.lock().unwrap() = video;
        *TEXTO.lock().unwrap() = Some((titulo.into(), texto.into()));
        unsafe { PostMessageW(JANELA.load(SeqCst) as HWND, BALAO, 0, 0) };
    }
    fn mostrar_balao(h: HWND) {
        let (Some(e), Some((titulo, texto))) = (ESTADO.get(), TEXTO.lock().unwrap().take()) else { return };
        let mut d = base(h);
        d.uFlags = NIF_INFO;
        copiar(&mut d.szInfoTitle, &titulo);
        copiar(&mut d.szInfo, &texto);
        // Sem som: você pode estar em outra partida.
        d.dwInfoFlags = NIIF_USER | NIIF_NOSOUND;
        d.hBalloonIcon = e.normal as HICON;
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    /// Cria ou atualiza o ícone, só quando algo mudou.
    fn desenhar(h: HWND) {
        let Some(e) = ESTADO.get() else { return };
        let seg = e.app.segundos_gravando();
        let agora = seg.map_or(-1, |s| (s / 60) as isize);
        let antes = DESENHO.load(SeqCst);
        if agora == antes {
            return;
        }
        let mut d = base(h);
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = AVISO;
        d.hIcon = if seg.is_some() { e.gravando } else { e.normal } as HICON;
        let dica = match seg {
            Some(0..=59) => "ValRecord: gravando".into(),
            Some(s) => format!("ValRecord: gravando há {} min", s / 60),
            None => "ValRecord: esperando o jogo".into(),
        };
        copiar(&mut d.szTip, &dica);
        let ok = unsafe { Shell_NotifyIconW(if antes == -2 { NIM_ADD } else { NIM_MODIFY }, &d) };
        // Logo após ligar o PC a barra pode não existir ainda: tenta de novo no próximo segundo.
        DESENHO.store(if ok != 0 { agora } else { -2 }, SeqCst);
    }

    pub fn remover() {
        let h = JANELA.load(SeqCst);
        if h != 0 {
            unsafe { Shell_NotifyIconW(NIM_DELETE, &base(h as HWND)) };
        }
    }

    fn menu(h: HWND) {
        let Some(e) = ESTADO.get() else { return };
        let grava = if e.app.segundos_gravando().is_some() { "Parar gravação" } else { "Gravar agora" };
        unsafe {
            let m = CreatePopupMenu();
            AppendMenuW(m, MF_STRING, ABRIR, w("Abrir o ValRecord").as_ptr());
            AppendMenuW(m, MF_STRING, GRAVAR, w(grava).as_ptr());
            AppendMenuW(m, MF_STRING, CLIPES, w("Pasta dos vídeos").as_ptr());
            AppendMenuW(m, MF_SEPARATOR, 0, null());
            AppendMenuW(m, MF_STRING, SAIR, w("Encerrar").as_ptr());
            SetMenuDefaultItem(m, ABRIR as u32, 0);
            let mut p: POINT = std::mem::zeroed();
            GetCursorPos(&mut p);
            // Sem isto o menu não fecha ao clicar fora.
            SetForegroundWindow(h);
            TrackPopupMenu(m, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, p.x, p.y, 0, h, null());
            PostMessageW(h, WM_NULL, 0, 0);
            DestroyMenu(m);
        }
    }

    fn acao(id: usize) {
        let Some(e) = ESTADO.get() else { return };
        match id {
            ABRIR => abrir(&e.app),
            GRAVAR if e.app.segundos_gravando().is_some() => e.app.parar.store(true, SeqCst),
            GRAVAR => {
                e.app.limpar_erro();
                e.app.iniciar.store(true, SeqCst);
            }
            CLIPES => crate::sistema::abrir_pasta(&e.app.config().destaques_dir()),
            SAIR => {
                std::thread::spawn(|| ESTADO.get().unwrap().app.encerrar());
            }
            _ => {}
        }
    }

    unsafe extern "system" fn eventos(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match m {
            AVISO => match lp as u32 {
                WM_LBUTTONUP => acao(ABRIR),
                WM_RBUTTONUP => menu(h),
                CLICOU_NO_BALAO => {
                    if let Some(e) = ESTADO.get() {
                        *e.app.mostrar.lock().unwrap() = VIDEO.lock().unwrap().take();
                    }
                    acao(ABRIR);
                }
                _ => {}
            },
            BALAO => mostrar_balao(h),
            WM_COMMAND => acao(wp & 0xffff),
            WM_TIMER => desenhar(h),
            // O Explorer reiniciou e perdeu os ícones.
            _ if m != 0 && m == BARRA_CRIADA.load(SeqCst) => {
                DESENHO.store(-2, SeqCst);
                desenhar(h);
            }
            _ => return DefWindowProcW(h, m, wp, lp),
        }
        0
    }

    pub fn mostrar(app: Arc<App>) {
        std::thread::spawn(move || unsafe {
            let _ = ESTADO.set(Estado {
                app,
                normal: icone(include_bytes!("../icones/normal.png")),
                gravando: icone(include_bytes!("../icones/gravando.png")),
            });
            BARRA_CRIADA.store(RegisterWindowMessageW(w("TaskbarCreated").as_ptr()), SeqCst);
            let nome = w("ValRecordBandeja");
            let inst = GetModuleHandleW(null());
            let mut c: WNDCLASSW = std::mem::zeroed();
            c.lpfnWndProc = Some(eventos);
            c.hInstance = inst;
            c.lpszClassName = nome.as_ptr();
            RegisterClassW(&c);
            // Janela comum, nunca exibida: só ela recebe o aviso de reinício do Explorer.
            let h = CreateWindowExW(0, nome.as_ptr(), nome.as_ptr(), 0, 0, 0, 0, 0, null_mut(), null_mut(), inst, null());
            if h.is_null() {
                return;
            }
            JANELA.store(h as isize, SeqCst);
            desenhar(h);
            SetTimer(h, 1, 1000, None);
            let mut m: MSG = std::mem::zeroed();
            while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        });
    }
}
