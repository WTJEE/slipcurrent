fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/icon.ico").set("ProductName", "Slipcurrent").set("FileDescription", "Slipcurrent");
        r.compile().expect("icon resource");
    }
}
