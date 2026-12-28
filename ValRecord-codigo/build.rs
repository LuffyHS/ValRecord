fn main() {
    println!("cargo:rerun-if-changed=icones/app.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("icones/app.ico").set("ProductName", "ValRecord").set("FileDescription", "ValRecord");
        // Sem o compilador de recursos, o app só fica sem ícone no arquivo.
        if let Err(e) = r.compile() {
            println!("cargo:warning=sem ícone no .exe: {e}");
        }
    }
}
