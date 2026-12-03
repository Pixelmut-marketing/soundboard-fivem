fn main() {
    slint_build::compile("ui/app.slint").expect("Oberfläche");
    // Ziel, nicht Baurechner: so bekommt auch der Bau auf dem Mac sein Symbol
    // (MSVC auf dem Mac wird nur geprüft, dort fehlt rc.exe)
    let is = |k: &str, v: &str| std::env::var(k).as_deref() == Ok(v);
    if is("CARGO_CFG_TARGET_OS", "windows") && (cfg!(windows) || is("CARGO_CFG_TARGET_ENV", "gnu")) {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/icon.ico").set("ProductName", "Soundboard").set("FileDescription", "Soundboard");
        r.compile().expect("Programmsymbol");
    }
}
