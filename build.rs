// Menyematkan ikon ke NeunVault.exe di Windows. Kegagalan di sini tidak menghentikan build.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "NEUN Vault");
        res.set("FileDescription", "NEUN Vault - brankas file terenkripsi");
        if let Err(e) = res.compile() {
            println!("cargo:warning=gagal menyematkan ikon exe: {e}");
        }
    }
}
