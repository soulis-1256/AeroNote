fn main() {
    println!("cargo:rerun-if-changed=icons/aeronote.ico");

    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("icons/aeronote.ico");
        res.set("ProductName", "AeroNote");
        res.set(
            "FileDescription",
            "Fast local-first Markdown notes with LAN sync and Private Vault",
        );
        if let Err(err) = res.compile() {
            println!("cargo:warning=failed to embed Windows resource icon: {err}");
        }
    }
}
