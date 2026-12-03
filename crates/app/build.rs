fn main() {
    slint_build::compile("ui/app.slint").expect("Oberfläche");
    #[cfg(windows)]
    {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/icon.ico").set("ProductName", "Soundboard").set("FileDescription", "Soundboard");
        r.compile().expect("Programmsymbol");
    }
}
