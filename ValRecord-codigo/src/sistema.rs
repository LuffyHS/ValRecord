//! Integração com o Windows: janela do app, Explorer, inicialização e processos.
use crate::config::dados;
use crate::registro;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Deixa tudo que o app abrir preso à vida dele, e solto da pasta dele.
pub fn preparar() {
    // Quem é aberto pelo app herda a pasta atual dele e a mantém em uso. Com a pasta
    // do ValRecord, o Edge impedia que ela fosse apagada até o PC ser reiniciado.
    let _ = std::env::set_current_dir(dados());
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::JobObjects::*;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        // Quando o ValRecord sai, mesmo travado, o Windows encerra o ffmpeg e a janela.
        let grupo = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        let mut i: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        i.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        let tam = std::mem::size_of_val(&i) as u32;
        SetInformationJobObject(grupo, JobObjectExtendedLimitInformation, (&i as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), tam);
        if AssignProcessToJobObject(grupo, GetCurrentProcess()) != 0 {
            GRUPO.store(grupo as isize, std::sync::atomic::Ordering::SeqCst);
        }
        // `grupo` fica aberto de propósito até o processo acabar.
    }
}
#[cfg(windows)]
static GRUPO: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Encerra o app e tudo que ele abriu, de uma vez só.
pub fn sair() -> ! {
    #[cfg(windows)]
    unsafe {
        let g = GRUPO.load(std::sync::atomic::Ordering::SeqCst);
        if g != 0 {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(g as _, 0);
        }
    }
    std::process::exit(0)
}

/// O Explorer não pertence ao app: o que ele abrir continua aberto depois.
fn explorer() -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new("explorer");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const FORA_DO_GRUPO: u32 = 0x0100_0000;
        c.creation_flags(FORA_DO_GRUPO);
    }
    c
}

/// O navegador que mostra a janela do app.
static JANELA: Mutex<Option<Child>> = Mutex::new(None);

/// Um navegador, no modo normal ou no seguro (perfil limpo e sem usar a placa de vídeo).
struct Jeito {
    exe: PathBuf,
    seguro: bool,
}
/// Quantos jeitos já falharam desde que o app abriu.
static FALHOS: AtomicUsize = AtomicUsize::new(0);

/// Os jeitos de mostrar a janela, do melhor para o mais básico.
fn jeitos() -> impl Iterator<Item = Jeito> {
    [
        ("ProgramFiles(x86)", r"Microsoft\Edge\Application\msedge.exe"),
        ("ProgramFiles", r"Microsoft\Edge\Application\msedge.exe"),
        ("ProgramFiles", r"Google\Chrome\Application\chrome.exe"),
        ("ProgramFiles(x86)", r"Google\Chrome\Application\chrome.exe"),
        ("LOCALAPPDATA", r"Google\Chrome\Application\chrome.exe"),
        ("ProgramFiles", r"BraveSoftware\Brave-Browser\Application\brave.exe"),
    ]
    .into_iter()
    .filter_map(|(var, exe)| Some(Path::new(&std::env::var_os(var)?).join(exe)))
    .filter(|p| p.exists())
    .flat_map(|exe| [false, true].map(|seguro| Jeito { exe: exe.clone(), seguro }))
}

/// Abre a janela no melhor jeito que ainda não falhou. `None` se não sobrou nenhum: aí ela
/// aparece como uma aba do navegador padrão.
fn lancar(atual: &mut Option<Child>, url: &str) -> Option<u32> {
    for j in jeitos().skip(FALHOS.load(SeqCst)) {
        // Perfil próprio: a janela é um processo só do ValRecord, sem as extensões e abas
        // do seu navegador, e termina de verdade quando é fechada.
        let perfil = dados().join(if j.seguro { "janela-segura" } else { "janela" });
        let primeira = !perfil.exists();
        let _ = std::fs::create_dir_all(&perfil);
        let mut c = Command::new(&j.exe);
        c.current_dir(&perfil).arg(format!("--app={url}")).arg(format!("--user-data-dir={}", perfil.display()));
        c.args(["--no-first-run", "--no-default-browser-check", "--disable-extensions", "--disable-sync", "--disable-background-mode"]);
        c.args(["--disable-background-networking", "--disable-component-update", "--hide-crash-restore-bubble", "--force-dark-mode"]);
        // TpmLatencyMetrics: uma medição que o navegador faz ao abrir. Ela mexe no chip TPM,
        // e em alguns PCs o próprio Windows falha aí e derruba a janela.
        c.args(["--disable-features=TpmLatencyMetrics,msImplicitSignin,Translate", "--autoplay-policy=no-user-gesture-required", "--disk-cache-size=1048576"]);
        if j.seguro {
            c.arg("--disable-gpu");
        }
        if primeira {
            c.arg("--window-size=1400,880"); // depois, o próprio navegador lembra
        }
        let nome = j.exe.file_name().unwrap_or_default().to_string_lossy();
        match c.spawn() {
            Ok(filho) => {
                registro::anotar(&format!("janela: {nome}{}", if j.seguro { ", modo seguro" } else { "" }));
                let pid = filho.id();
                *atual = Some(filho);
                return Some(pid);
            }
            Err(e) => registro::anotar(&format!("a janela não abriu com {nome}: {e}")),
        }
        FALHOS.fetch_add(1, SeqCst);
    }
    registro::anotar("janela: navegador padrão");
    let _ = explorer().arg(url).spawn();
    None
}

/// Abre a janela do app, ou traz para a frente a que já está aberta.
/// `ao_fechar` é chamado quando o usuário fecha a janela.
pub fn abrir_janela(url: &str, ao_fechar: impl FnOnce() + Send + 'static) {
    if std::env::var_os("VALRECORD_SEM_JANELA").is_some() {
        return;
    }
    let mut atual = JANELA.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = atual.as_mut() {
        if let (Ok(None), Some(h)) = (c.try_wait(), janela_de(c.id())) {
            trazer(h);
            return;
        }
    }
    let Some(mut pid) = lancar(&mut atual, url) else { return };
    let url = url.to_string();
    std::thread::spawn(move || loop {
        let abriu = Instant::now();
        match vigiar_janela(pid) {
            Fim::Fechada => return ao_fechar(),
            Fim::Outra => return,
            Fim::Caiu(codigo) => {
                let durou = abriu.elapsed();
                registro::anotar(&format!("a janela caiu sozinha depois de {:.1} s (código {codigo:#010x})", durou.as_secs_f64()));
                // Caiu logo ao abrir: insistir do mesmo jeito daria no mesmo.
                if durou.as_secs() < 60 {
                    FALHOS.fetch_add(1, SeqCst);
                }
                // Reabrir roubaria a tela de quem está jogando: aí ela espera ser chamada.
                if crate::janela::valorant().is_some_and(crate::janela::em_foco) {
                    return;
                }
                let mut atual = JANELA.lock().unwrap_or_else(|e| e.into_inner());
                if atual.is_some() {
                    return; // você já a abriu de novo
                }
                match lancar(&mut atual, &url) {
                    Some(novo) => pid = novo,
                    None => return,
                }
            }
        }
    });
}

enum Fim {
    /// Fechada por quem a usa.
    Fechada,
    /// O navegador travou, com este código do Windows.
    Caiu(u32),
    /// Outra janela tomou o lugar, ou esta nem chegou a aparecer.
    Outra,
}

fn vigiar_janela(pid: u32) -> Fim {
    let mut vista = 0;
    let mut sumida = 0;
    loop {
        std::thread::sleep(Duration::from_millis(400));
        let janela = janela_de(pid);
        vista += janela.is_some() as u32;
        sumida = if janela.is_some() { 0 } else { sumida + 1 };
        // Assim que ela aparece, e de novo depois que o navegador terminou de arrumá-la.
        #[cfg(windows)]
        if let (Some(h), 1 | 12) = (janela, vista) {
            crate::identidade::da_janela(h);
        }
        let mut atual = JANELA.lock().unwrap_or_else(|e| e.into_inner());
        let Some(c) = atual.as_mut().filter(|c| c.id() == pid) else { return Fim::Outra };
        let fim = match c.try_wait() {
            Ok(None) => None,
            Ok(Some(s)) => Some(s.code().unwrap_or(-1)),
            Err(_) => Some(0),
        };
        if fim.is_some() || (vista > 0 && sumida >= 3) {
            // O navegador gosta de ficar em segundo plano depois de fechado: aqui, não.
            let _ = c.kill();
            let _ = c.wait();
            *atual = None;
            return match fim {
                Some(codigo) if codigo < 0 => Fim::Caiu(codigo as u32), // 0xC0000005 e parentes
                _ if vista > 0 => Fim::Fechada,
                _ => Fim::Outra,
            };
        }
    }
}

/// Espera a janela terminar sozinha (a interface se fecha ao encerrar).
pub fn esperar_janela() {
    for _ in 0..15 {
        if JANELA.lock().unwrap_or_else(|e| e.into_inner()).as_mut().is_none_or(|c| !matches!(c.try_wait(), Ok(None))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(windows)]
pub fn janela_de(pid: u32) -> Option<isize> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    struct Busca(u32, isize);
    unsafe extern "system" fn cada(h: HWND, l: LPARAM) -> i32 {
        let b = &mut *(l as *mut Busca);
        let mut dono = 0u32;
        GetWindowThreadProcessId(h, &mut dono);
        if dono == b.0 && IsWindowVisible(h) != 0 && GetWindowTextLengthW(h) > 0 {
            b.1 = h as isize;
            return 0;
        }
        1
    }
    let mut b = Busca(pid, 0);
    unsafe { EnumWindows(Some(cada), &mut b as *mut _ as LPARAM) };
    (b.1 != 0).then_some(b.1)
}
#[cfg(windows)]
fn trazer(h: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        if IsIconic(h as _) != 0 {
            ShowWindow(h as _, SW_RESTORE);
        }
        SetForegroundWindow(h as _);
    }
}
#[cfg(not(windows))]
pub fn janela_de(_: u32) -> Option<isize> {
    None
}
#[cfg(not(windows))]
fn trazer(_: isize) {}

/// Deixa o ValRecord que já está aberto trazer a janela dele para a frente.
pub fn ceder_foco() {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX);
    }
}

/// Mensagem simples do Windows, para quando nem a janela do app pode abrir.
pub fn mensagem(texto: &str) {
    #[cfg(windows)]
    caixa(texto, windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONINFORMATION);
    eprintln!("{texto}");
}
/// Uma pergunta de sim ou não. Na dúvida (Esc, fechar), é não.
#[cfg(windows)]
pub fn pergunta(texto: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    caixa(texto, MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES
}
#[cfg(windows)]
fn caixa(texto: &str, estilo: u32) -> i32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe { MessageBoxW(std::ptr::null_mut(), w(texto).as_ptr(), w("ValRecord").as_ptr(), estilo | MB_SETFOREGROUND) }
}
#[cfg(windows)]
fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Outro ValRecord aberto neste PC, de qualquer versão: o processo e o arquivo dele.
#[cfg(windows)]
pub fn outra_copia() -> Option<(u32, PathBuf)> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::*;
    crate::janela::pids_de("ValRecord.exe").into_iter().filter(|p| *p != std::process::id()).find_map(|pid| unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut nome = [0u16; 1024];
        let mut n = nome.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, nome.as_mut_ptr(), &mut n) != 0;
        CloseHandle(h);
        ok.then(|| (pid, std::ffi::OsString::from_wide(&nome[..n as usize]).into()))
    })
}
/// Espera um processo terminar. Falso se ele passou do prazo.
#[cfg(windows)]
pub fn esperar_fim(pid: u32, prazo: Duration) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::*;
    let ate = Instant::now() + prazo;
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return true; // já terminou
        }
        let fim = loop {
            if WaitForSingleObject(h, 50) == WAIT_OBJECT_0 {
                break true;
            }
            if Instant::now() > ate {
                break false;
            }
            desenhar_cartaz();
        };
        CloseHandle(h);
        fim
    }
}
/// Só um processo por vez tem este nome, até soltar o que esta função devolve.
#[cfg(windows)]
pub struct Unico(isize);
#[cfg(windows)]
pub fn sou_o_unico(nome: &str) -> Option<Unico> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    unsafe {
        let h = windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 1, w(nome).as_ptr());
        let ja_existia = !h.is_null() && GetLastError() == ERROR_ALREADY_EXISTS;
        let u = Unico(h as isize);
        (!ja_existia).then_some(u)
    }
}
#[cfg(windows)]
impl Drop for Unico {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0 as _) };
    }
}
/// Um aviso pequeno no meio da tela, para quando nenhuma janela do app está aberta.
#[cfg(windows)]
pub struct Cartaz(isize);
#[cfg(windows)]
impl Drop for Cartaz {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(self.0 as _) };
    }
}
#[cfg(windows)]
pub fn cartaz(texto: &str) -> Cartaz {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Graphics::Gdi::{CreateFontW, UpdateWindow, CLEARTYPE_QUALITY, DEFAULT_CHARSET};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    const NO_MEIO: u32 = 0x1 | 0x200; // SS_CENTER | SS_CENTERIMAGE
    let h = unsafe {
        let (l, a) = (340, 84);
        let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - l) / 2, (GetSystemMetrics(SM_CYSCREEN) - a) / 2);
        let estilo = WS_POPUP | WS_BORDER | WS_VISIBLE | NO_MEIO;
        let h = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w("STATIC").as_ptr(), w(texto).as_ptr(), estilo, x, y, l, a, null_mut(), null_mut(), null_mut(), null());
        let fonte = CreateFontW(-18, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, w("Segoe UI").as_ptr());
        SendMessageW(h, WM_SETFONT, fonte as usize, 1);
        UpdateWindow(h);
        h as isize
    };
    desenhar_cartaz();
    Cartaz(h)
}
#[cfg(windows)]
fn desenhar_cartaz() {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let mut m: MSG = std::mem::zeroed();
        while PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

/// Janela nativa de escolher pasta. `None` se a pessoa cancelar.
#[cfg(windows)]
pub fn escolher_pasta() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
    use windows_sys::Win32::UI::Shell::*;
    // Numa thread própria: esta janela exige um tipo de thread que o servidor não tem.
    std::thread::spawn(|| unsafe {
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let titulo: Vec<u16> = "Escolha a pasta\0".encode_utf16().collect();
        let mut nome = [0u16; 260];
        let mut b: BROWSEINFOW = std::mem::zeroed();
        // Presa à janela do app, para não abrir atrás dela.
        let dona = JANELA.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|c| janela_de(c.id()));
        b.hwndOwner = dona.unwrap_or(0) as _;
        b.pszDisplayName = nome.as_mut_ptr();
        b.lpszTitle = titulo.as_ptr();
        b.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
        let item = SHBrowseForFolderW(&b);
        if item.is_null() {
            return None;
        }
        let mut c = [0u16; 1024];
        let ok = SHGetPathFromIDListEx(item, c.as_mut_ptr(), c.len() as u32, 0);
        CoTaskMemFree(item as _);
        let n = c.iter().position(|&x| x == 0)?;
        (ok != 0 && n > 0).then(|| std::ffi::OsString::from_wide(&c[..n]).into())
    })
    .join()
    .ok()?
}
#[cfg(not(windows))]
pub fn escolher_pasta() -> Option<PathBuf> {
    None
}

/// Espaço livre no disco dessa pasta, em bytes.
#[cfg(windows)]
pub fn espaco_livre(p: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let w: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    let mut livre = 0u64;
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(w.as_ptr(), &mut livre, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(livre)
}
#[cfg(not(windows))]
pub fn espaco_livre(_: &Path) -> Option<u64> {
    Some(320_000_000_000)
}

/// Abre no navegador do usuário, e não na janela do app.
pub fn abrir_site(url: &str) {
    let _ = explorer().arg(url).spawn();
}

/// Pede uma página pelo próprio Windows, com o certificado e o proxy dele: (código, corpo).
#[cfg(windows)]
pub fn baixar_texto(servidor: &str, caminho: &str) -> anyhow::Result<(u32, Vec<u8>)> {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Networking::WinHttp::*;
    struct Fechar(*mut c_void);
    impl Drop for Fechar {
        fn drop(&mut self) {
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
    let abrir = |h: *mut c_void| if h.is_null() { Err(std::io::Error::last_os_error()) } else { Ok(Fechar(h)) };
    let deu = |ok: i32| if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) };
    // Nos testes, um servidor neste mesmo PC faz o papel do GitHub.
    let teste = std::env::var("VALRECORD_GITHUB").ok().and_then(|p| p.parse::<u16>().ok());
    let (servidor, porta, seguro) = match teste {
        Some(p) => ("127.0.0.1", p, 0),
        None => (servidor, 443, WINHTTP_FLAG_SECURE),
    };
    unsafe {
        let s = abrir(WinHttpOpen(w("ValRecord").as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0))?;
        deu(WinHttpSetTimeouts(s.0, 10_000, 10_000, 10_000, 10_000))?;
        let c = abrir(WinHttpConnect(s.0, w(servidor).as_ptr(), porta, 0))?;
        let r = abrir(WinHttpOpenRequest(c.0, w("GET").as_ptr(), w(caminho).as_ptr(), null(), null(), null(), seguro))?;
        deu(WinHttpSendRequest(r.0, null(), 0, null(), 0, 0, 0))?;
        deu(WinHttpReceiveResponse(r.0, null_mut()))?;
        let (mut codigo, mut n) = (0u32, 4u32);
        let qual = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        deu(WinHttpQueryHeaders(r.0, qual, null(), (&raw mut codigo).cast(), &mut n, null_mut()))?;
        let mut corpo = Vec::new();
        let mut parte = [0u8; 16384];
        loop {
            let mut li = 0u32;
            deu(WinHttpReadData(r.0, parte.as_mut_ptr().cast(), parte.len() as u32, &mut li))?;
            if li == 0 {
                return Ok((codigo, corpo));
            }
            corpo.extend_from_slice(&parte[..li as usize]);
            anyhow::ensure!(corpo.len() < 1 << 20, "resposta grande demais");
        }
    }
}
#[cfg(not(windows))]
pub fn baixar_texto(_: &str, _: &str) -> anyhow::Result<(u32, Vec<u8>)> {
    anyhow::bail!("só no Windows")
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn abrir_pasta(p: &Path) {
    let _ = std::fs::create_dir_all(p);
    let _ = explorer().arg(p).spawn();
}

/// Abre a pasta do arquivo, com ele já selecionado, na frente da janela do app.
pub fn mostrar_na_pasta(p: &Path) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        // Quem pede a pasta é o ValRecord, que está em segundo plano. Por isso o Windows a
        // abriria atrás da janela do app, como se nada tivesse acontecido.
        let (antes, frente) = (pastas(), unsafe { GetForegroundWindow() } as isize);
        let nome = p.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned();
        let (arquivo, conhecidas) = (p.to_path_buf(), antes.clone());
        std::thread::spawn(move || {
            let mut pedido = Some(std::thread::spawn(move || selecionar(&arquivo, &conhecidas)));
            let inicio = Instant::now();
            while inicio.elapsed().as_secs() < 12 {
                std::thread::sleep(PASSO);
                let respondeu = pedido.as_ref().is_some_and(|t| t.is_finished());
                let agora = pastas();
                if let Some(p) = nova(&agora, &antes) {
                    return segurar(p, frente);
                }
                // O Explorer já respondeu e nenhuma janela apareceu: a pasta estava aberta.
                if respondeu && pedido.take().is_some_and(|t| t.join().unwrap_or(false)) {
                    if let Some(p) = agora.iter().find(|p| p.1.contains(&nome)) {
                        segurar(p.0, frente);
                    }
                }
            }
        });
    }
    let _ = p;
}

#[cfg(windows)]
const PASSO: Duration = Duration::from_millis(60);
/// Uma janela do Explorer e o título dela.
#[cfg(windows)]
type Pasta = (isize, String);

/// A pasta que abriu, ou que trocou de conteúdo, desde `antes`.
#[cfg(windows)]
fn nova(agora: &[Pasta], antes: &[Pasta]) -> Option<isize> {
    agora.iter().find(|p| !antes.contains(p)).map(|p| p.0)
}

/// Do jeito dos navegadores: se a pasta já está aberta, usa a mesma janela em vez de abrir
/// outra. Diz se o Windows aceitou o pedido.
#[cfg(windows)]
fn selecionar(p: &Path, antes: &[Pasta]) -> bool {
    use std::os::windows::{ffi::OsStrExt, process::CommandExt};
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows_sys::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};
    let w: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let item = ILCreateFromPathW(w.as_ptr());
        if !item.is_null() {
            let r = SHOpenFolderAndSelectItems(item, 0, std::ptr::null(), 0);
            ILFree(item);
            if r >= 0 {
                CoUninitialize();
                return true;
            }
            // Pode ter desistido de esperar um Explorer lento, que ainda vai abrir a pasta.
            for _ in 0..50 {
                if nova(&pastas(), antes).is_some() {
                    break;
                }
                std::thread::sleep(PASSO);
            }
        }
        CoUninitialize();
    }
    if nova(&pastas(), antes).is_none() {
        let _ = explorer().raw_arg(format!("/select,\"{}\"", p.display())).spawn();
    }
    false
}

/// As janelas visíveis, da que está na frente para a que está atrás.
#[cfg(windows)]
fn janelas() -> Vec<isize> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe extern "system" fn cada(h: HWND, l: LPARAM) -> i32 {
        if IsWindowVisible(h) != 0 {
            (*(l as *mut Vec<isize>)).push(h as isize);
        }
        1
    }
    let mut v = Vec::new();
    unsafe { EnumWindows(Some(cada), &mut v as *mut Vec<isize> as LPARAM) };
    v
}

/// As pastas abertas no Explorer.
#[cfg(windows)]
fn pastas() -> Vec<Pasta> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowTextW};
    let mut t = [0u16; 400];
    let mut v = Vec::new();
    for h in janelas() {
        let n = unsafe { GetClassNameW(h as _, t.as_mut_ptr(), t.len() as i32) } as usize;
        if String::from_utf16_lossy(&t[..n]) == "CabinetWClass" {
            let n = unsafe { GetWindowTextW(h as _, t.as_mut_ptr(), t.len() as i32) } as usize;
            v.push((h, String::from_utf16_lossy(&t[..n])));
        }
    }
    v
}

/// Põe a pasta na frente e confere por um segundo: o Explorer ainda se ajeita enquanto carrega.
#[cfg(windows)]
fn segurar(h: isize, frente: isize) {
    let mut vezes = 0;
    for _ in 0..16 {
        let ordem = janelas();
        let lugar = |x| ordem.iter().position(|&j| j == x).unwrap_or(usize::MAX);
        if vezes < 3 && lugar(frente) < lugar(h) {
            // Você já voltou para o jogo: a pasta espera atrás dele.
            if crate::janela::valorant().is_some_and(crate::janela::em_foco) {
                return;
            }
            vezes += 1;
            por_cima(h, frente);
        }
        std::thread::sleep(PASSO);
    }
}

/// Passa a frente da janela `frente` para a `h`.
#[cfg(windows)]
fn por_cima(h: isize, frente: isize) {
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let minha = JANELA.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|c| c.id());
    unsafe {
        // Primeiro à vista: isto vale mesmo que o Windows negue o foco.
        for lugar in [HWND_TOPMOST, HWND_NOTOPMOST] {
            SetWindowPos(h as _, lugar, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        // Só quem está em foco pode passar o foco adiante: aqui, a janela do próprio app.
        let mut dono = 0;
        let (eu, dela) = (GetCurrentThreadId(), GetWindowThreadProcessId(frente as _, &mut dono));
        let junto = minha == Some(dono) && AttachThreadInput(eu, dela, 1) != 0;
        trazer(h);
        if junto {
            AttachThreadInput(eu, dela, 0);
        }
    }
}

#[cfg(windows)]
const RAMO: &str = r"Software\Microsoft\Windows\CurrentVersion";

/// Escreve no registro do Windows, na parte que é só deste usuário.
#[cfg(windows)]
fn registrar(acao: &str, chave: &str, valor: &str, dado: Option<String>) {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new("reg");
    c.creation_flags(0x0800_0000).arg(acao).arg(format!(r"HKCU\{RAMO}\{chave}")).args(["/v", valor, "/f"]);
    if let Some(d) = dado {
        c.arg("/d").raw_arg(format!("\"{}\"", d.replace('"', "\\\"")));
    }
    let _ = c.output();
}

pub fn iniciar_com_windows(sim: bool) {
    #[cfg(windows)]
    {
        let Ok(exe) = std::env::current_exe() else { return };
        registrar(if sim { "add" } else { "delete" }, "Run", "ValRecord", sim.then(|| format!("\"{}\" --fundo", exe.display())));
    }
    let _ = sim;
}

/// O ValRecord que o Windows abre ao ligar.
#[cfg(windows)]
pub fn abre_com_windows() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let mut t = [0u16; 1024];
    let mut n = std::mem::size_of_val(&t) as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, w(&format!(r"{RAMO}\Run")).as_ptr(), w("ValRecord").as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), t.as_mut_ptr().cast(), &mut n) };
    let texto = String::from_utf16_lossy(t.split(|&c| c == 0).next()?);
    (r == 0).then(|| texto.trim_start_matches('"').split('"').next().unwrap_or_default().into())
}

/// Os ValRecord.exe que o Windows lembra de já ter aberto, do último para o primeiro.
#[cfg(windows)]
pub fn ja_abertos() -> Vec<PathBuf> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::*;
    const LEMBRANCAS: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache";
    let mut v = Vec::new();
    unsafe {
        let mut chave = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, w(LEMBRANCAS).as_ptr(), 0, KEY_READ, &mut chave) != ERROR_SUCCESS {
            return v;
        }
        let mut t = [0u16; 1024];
        for i in 0.. {
            let mut n = t.len() as u32;
            match RegEnumValueW(chave, i, t.as_mut_ptr(), &mut n, null(), null_mut(), null_mut(), null_mut()) {
                ERROR_SUCCESS => {}
                ERROR_MORE_DATA => continue, // comprido demais para ser um caminho
                _ => break,
            }
            let nome = String::from_utf16_lossy(&t[..n as usize]);
            if let Some(p) = nome.strip_suffix(".FriendlyAppName").filter(|p| p.to_lowercase().ends_with(r"\valrecord.exe")) {
                v.insert(0, p.into());
            }
        }
        RegCloseKey(chave);
    }
    v
}

/// A versão que aparece nos aplicativos instalados do Windows.
#[cfg(windows)]
pub fn anotar_versao(v: &str) {
    registrar("add", r"Uninstall\ValRecord", "DisplayVersion", Some(v.into()));
}
