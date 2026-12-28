//! A janela do app é mostrada por um navegador. Aqui ela ganha a identidade do ValRecord para a
//! barra de tarefas: o nome, o ícone e o programa que abre quando você a fixa lá.
use std::ffi::c_void;
use std::path::Path;
use windows_sys::core::{GUID, HRESULT};
use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::UI::Shell::PropertiesSystem::*;

/// O atalho do menu Iniciar e a janela têm o mesmo nome interno: para o Windows, são um só.
const NOME: &str = "ValRecord";
const LOJA: GUID = GUID::from_u128(0x886d8eeb_8cf2_4446_8d02_cdba1dbdcf99); // IPropertyStore
const GRUPO: GUID = GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3); // System.AppUserModel
const COMANDO: u32 = 2;
const ICONE: u32 = 3;
const TITULO: u32 = 4;
const ID: u32 = 5;

/// As funções de um IPropertyStore, na ordem do Windows.
#[repr(C)]
struct Funcoes {
    _pedir: usize,
    _segurar: usize,
    soltar: unsafe extern "system" fn(*mut c_void) -> u32,
    _quantas: usize,
    _qual: usize,
    _ler: usize,
    escrever: unsafe extern "system" fn(*mut c_void, *const PROPERTYKEY, *const Texto) -> HRESULT,
    salvar: unsafe extern "system" fn(*mut c_void) -> HRESULT,
}
/// Um PROPVARIANT com um texto dentro.
#[repr(C)]
struct Texto {
    tipo: u32,
    _livre: u32,
    texto: *const u16,
    _resto: usize,
}
const VT_LPWSTR: u32 = 31;

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Abre as propriedades com `abrir`, grava os textos e fecha. Falso se o Windows recusar.
fn gravar(abrir: impl FnOnce(*const GUID, *mut *mut c_void) -> HRESULT, textos: &[(u32, String)]) -> bool {
    unsafe {
        let com = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) >= 0;
        let mut loja: *mut c_void = std::ptr::null_mut();
        let mut ok = abrir(&LOJA, &mut loja) >= 0 && !loja.is_null();
        if ok {
            let f = &**(loja as *const *const Funcoes);
            for (qual, texto) in textos {
                let texto = w(texto);
                let v = Texto { tipo: VT_LPWSTR, _livre: 0, texto: texto.as_ptr(), _resto: 0 };
                ok &= (f.escrever)(loja, &PROPERTYKEY { fmtid: GRUPO, pid: *qual }, &v) >= 0;
            }
            ok &= (f.salvar)(loja) >= 0;
            (f.soltar)(loja);
        }
        if com {
            CoUninitialize();
        }
        ok
    }
}

/// Para o Windows, esta janela passa a ser do ValRecord, e não do navegador.
pub fn da_janela(h: isize) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let exe = exe.display();
    // O nome interno por último: é ele que faz a barra de tarefas olhar para os outros.
    let textos = [(COMANDO, format!("\"{exe}\"")), (TITULO, NOME.into()), (ICONE, format!("{exe},0")), (ID, NOME.into())];
    gravar(|iid, loja| unsafe { SHGetPropertyStoreForWindow(h as _, iid, loja) }, &textos)
}

/// O atalho e a janela aberta ficam no mesmo botão da barra de tarefas.
pub fn do_atalho(lnk: &Path) -> bool {
    let caminho = w(&lnk.to_string_lossy());
    gravar(|iid, loja| unsafe { SHGetPropertyStoreFromParsingName(caminho.as_ptr(), std::ptr::null_mut(), GPS_READWRITE, iid, loja) }, &[(ID, NOME.into())])
}
