//! Acha a janela do Valorant sem abrir o processo do jogo:
//! só a lista pública de processos e de janelas do Windows.
#[cfg(windows)]
pub fn pids_de(nome: &str) -> Vec<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;

    let alvo: Vec<u16> = nome.encode_utf16().collect();
    let mut pids = Vec::new();
    unsafe {
        let s = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if s == INVALID_HANDLE_VALUE {
            return pids;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(s, &mut e);
        while ok != 0 {
            if e.szExeFile.starts_with(&alvo) {
                pids.push(e.th32ProcessID);
            }
            ok = Process32NextW(s, &mut e);
        }
        CloseHandle(s);
    }
    pids
}
#[cfg(windows)]
fn pid_de(nome: &str) -> Option<u32> {
    pids_de(nome).first().copied()
}

#[cfg(windows)]
pub fn aberto(exe: &str) -> bool {
    pid_de(exe).is_some()
}

#[cfg(windows)]
pub fn em_foco(h: isize) -> bool {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() as isize == h }
}

/// O processo dono da janela (0 é a janela dos testes).
#[cfg(windows)]
pub fn processo(h: isize) -> Option<u32> {
    let mut id = 0u32;
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(h as _, &mut id) };
    (h != 0 && id != 0).then_some(id)
}

/// O tamanho de dentro da janela em pontos de verdade, sem o zoom que o Windows aplica.
#[cfg(windows)]
pub fn tamanho(h: isize) -> Option<(u32, u32)> {
    use windows_sys::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
    unsafe {
        let antes = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut r = std::mem::zeroed();
        let ok = windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(h as _, &mut r);
        SetThreadDpiAwarenessContext(antes);
        (ok != 0 && r.right > 0 && r.bottom > 0).then_some((r.right as u32, r.bottom as u32))
    }
}
#[cfg(not(windows))]
pub fn tamanho(_: isize) -> Option<(u32, u32)> {
    None
}

/// A janela ainda existe? E está na tela, sem ter sido minimizada? (0 só nos testes.)
#[cfg(windows)]
pub fn existe(h: isize) -> bool {
    h == 0 || unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(h as _) != 0 }
}
#[cfg(windows)]
pub fn na_tela(h: isize) -> bool {
    h == 0 || existe(h) && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(h as _) == 0 }
}

#[cfg(windows)]
pub fn valorant() -> Option<isize> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let pid = pid_de("VALORANT-Win64-Shipping.exe")?;
    struct Busca {
        pid: u32,
        achada: isize,
    }
    unsafe extern "system" fn cada(h: HWND, l: LPARAM) -> i32 {
        let b = &mut *(l as *mut Busca);
        let mut dono = 0u32;
        GetWindowThreadProcessId(h, &mut dono);
        if dono == b.pid && IsWindowVisible(h) != 0 && IsIconic(h) == 0 {
            b.achada = h as isize;
            return 0;
        }
        1
    }
    let mut b = Busca { pid, achada: 0 };
    unsafe { EnumWindows(Some(cada), &mut b as *mut _ as LPARAM) };
    (b.achada != 0).then_some(b.achada)
}

#[cfg(not(windows))]
pub fn processo(_: isize) -> Option<u32> {
    None
}
#[cfg(not(windows))]
pub fn existe(_: isize) -> bool {
    true
}
#[cfg(not(windows))]
pub fn na_tela(_: isize) -> bool {
    true
}
#[cfg(not(windows))]
pub fn aberto(_: &str) -> bool {
    true
}
#[cfg(not(windows))]
pub fn em_foco(_: isize) -> bool {
    true
}
#[cfg(not(windows))]
pub fn valorant() -> Option<isize> {
    None
}
