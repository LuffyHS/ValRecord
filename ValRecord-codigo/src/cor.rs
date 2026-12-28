//! Nível do Digital Vibrance, de 0 (neutro, 50% no painel) a 1 (100%).
//! O driver multiplica a saturação por 1 + nível.

use std::sync::{Arc, Mutex};

const MAXIMO: f64 = 63.0;

/// Nível atual na placa NVIDIA: o maior entre os monitores. Só lê, nunca altera.
#[cfg(windows)]
pub fn nivel_da_placa() -> Option<f64> {
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

    type Consulta = unsafe extern "C" fn(u32) -> *const c_void;
    type Iniciar = unsafe extern "C" fn() -> i32;
    type Listar = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
    type Ler = unsafe extern "C" fn(*mut c_void, u32, *mut Info) -> i32;
    #[repr(C)]
    struct Info {
        versao: u32,
        atual: u32,
        minimo: u32,
        maximo: u32,
    }
    static API: OnceLock<Option<(Listar, Ler)>> = OnceLock::new();

    let (listar, ler) = (*API.get_or_init(|| unsafe {
        let nome: Vec<u16> = "nvapi64.dll\0".encode_utf16().collect();
        let dll = LoadLibraryExW(nome.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if dll.is_null() {
            return None;
        }
        let q: Consulta = std::mem::transmute(GetProcAddress(dll, c"nvapi_QueryInterface".as_ptr().cast())?);
        let f = |id| Some(q(id)).filter(|p| !p.is_null());
        let iniciar: Iniciar = std::mem::transmute(f(0x0150_E828)?);
        let listar: Listar = std::mem::transmute(f(0x9ABD_D40D)?);
        let ler: Ler = std::mem::transmute(f(0x4085_DE45)?);
        (iniciar() == 0).then_some((listar, ler))
    }))?;

    let mut maior = None;
    for i in 0..16 {
        let mut tela = std::ptr::null_mut();
        if unsafe { listar(i, &mut tela) } != 0 {
            break;
        }
        let mut d = Info { versao: 0x1_0010, atual: 0, minimo: 0, maximo: 0 };
        if unsafe { ler(tela, 0, &mut d) } == 0 && d.maximo > 0 && d.atual <= d.maximo {
            let n = d.atual as f64 / d.maximo as f64;
            maior = Some(maior.map_or(n, |m: f64| m.max(n)));
        }
    }
    maior
}

#[cfg(not(windows))]
pub fn nivel_da_placa() -> Option<f64> {
    None
}

/// Nível configurado para o Valorant no vibranceGUI.
pub fn nivel_do_vibrance_gui() -> Option<f64> {
    let base = std::env::var_os("APPDATA")?;
    let p = std::path::Path::new(&base).join("vibranceGUI").join("applicationData.xml");
    do_xml(&std::fs::read_to_string(p).ok()?)
}

fn do_xml(xml: &str) -> Option<f64> {
    let bloco = xml
        .split("<ApplicationSetting>")
        .find(|b| b.contains("VALORANT-Win64-Shipping"))?;
    let n: f64 = bloco.split("<IngameLevel>").nth(1)?.split('<').next()?.trim().parse().ok()?;
    (0.0..=MAXIMO).contains(&n).then_some(n / MAXIMO)
}

/// A cor da gravação em andamento. Ela pode mudar no meio, e quem lê o vídeo precisa saber
/// qual valia em cada instante.
#[derive(Clone)]
pub struct Linha(Arc<Mutex<Vec<(f64, f64)>>>);

impl Linha {
    pub fn nova(saturacao: f64) -> Self {
        Self(Arc::new(Mutex::new(vec![(0.0, saturacao)])))
    }
    pub fn mudar(&self, t: f64, saturacao: f64) {
        self.0.lock().unwrap().push((t, saturacao));
    }
    pub fn ultima(&self) -> f64 {
        self.em(f64::MAX)
    }
    pub fn em(&self, t: f64) -> f64 {
        let v = self.0.lock().unwrap();
        v.iter().rev().find(|c| c.0 <= t).unwrap_or(&v[0]).1
    }
    /// A que valeu por mais tempo.
    pub fn principal(&self, durou: f64) -> f64 {
        let v = self.0.lock().unwrap();
        let ate = |i: usize| v.get(i + 1).map_or(durou, |c| c.0);
        let tempo = |s: f64| (0..v.len()).filter(|&i| v[i].1 == s).map(|i| ate(i) - v[i].0).sum::<f64>();
        v.iter().map(|c| c.1).max_by(|a, b| tempo(*a).total_cmp(&tempo(*b))).unwrap_or(1.0)
    }
}

/// Um número na memória, que a captura relê a cada quadro: a saturação que ela aplica.
#[cfg(windows)]
pub struct Canal {
    mapa: windows_sys::Win32::Foundation::HANDLE,
    valor: windows_sys::Win32::System::Memory::MEMORY_MAPPED_VIEW_ADDRESS,
    pub nome: String,
}
#[cfg(windows)]
impl Canal {
    pub fn novo(saturacao: f64) -> Option<Self> {
        use windows_sys::Win32::{Foundation::*, System::Memory::*};
        let nome = format!("ValRecord-cor-{}", std::process::id());
        let w: Vec<u16> = nome.encode_utf16().chain([0]).collect();
        unsafe {
            let mapa = CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, 0, 4, w.as_ptr());
            if mapa.is_null() {
                return None;
            }
            let valor = MapViewOfFile(mapa, FILE_MAP_WRITE, 0, 0, 4);
            if valor.Value.is_null() {
                CloseHandle(mapa);
                return None;
            }
            let c = Self { mapa, valor, nome };
            c.mudar(saturacao);
            Some(c)
        }
    }
    pub fn mudar(&self, saturacao: f64) {
        unsafe { self.valor.Value.cast::<f32>().write_volatile(saturacao as f32) }
    }
}
#[cfg(windows)]
impl Drop for Canal {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Memory::UnmapViewOfFile(self.valor);
            windows_sys::Win32::Foundation::CloseHandle(self.mapa);
        }
    }
}
/// Nos testes, quem muda de cor é o vídeo que faz o papel do jogo.
#[cfg(not(windows))]
pub struct Canal {
    pub nome: String,
}
#[cfg(not(windows))]
impl Canal {
    pub fn novo(_: f64) -> Option<Self> {
        Some(Self { nome: "teste".into() })
    }
    pub fn mudar(&self, _: f64) {}
}

#[cfg(test)]
mod testes {
    use super::*;
    #[test]
    fn le_o_nivel_do_valorant() {
        let x = "<A><ApplicationSetting><Name>Outro</Name><IngameLevel>50</IngameLevel></ApplicationSetting>\
                 <ApplicationSetting><Name>VALORANT-Win64-Shipping</Name><IngameLevel>57</IngameLevel></ApplicationSetting></A>";
        assert_eq!(do_xml(x), Some(57.0 / 63.0));
        assert_eq!(do_xml("<A/>"), None);
    }
    #[test]
    fn a_cor_muda_no_meio_da_gravacao() {
        let l = Linha::nova(1.9);
        assert_eq!((l.em(0.0), l.em(500.0), l.ultima(), l.principal(60.0)), (1.9, 1.9, 1.9, 1.9));
        l.mudar(12.0, 1.0); // como em 26/12: a escolha veio 12 s depois do começo
        assert_eq!((l.em(-1.0), l.em(11.9), l.em(12.0), l.em(2000.0), l.ultima()), (1.9, 1.9, 1.0, 1.0, 1.0));
        assert_eq!((l.principal(2273.0), l.principal(20.0)), (1.0, 1.9));
        l.mudar(1500.0, 1.9);
        assert_eq!((l.ultima(), l.principal(2273.0)), (1.9, 1.0));
    }
}
