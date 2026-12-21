fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");

    #[cfg(windows)]
    {
        let mut resource = tauri_winres::WindowsResource::new();
        resource.set_icon_with_id("../../assets/icon.ico", "1");
        resource
            .set("ProductName", "WinExplorer+")
            .set("FileDescription", "WinExplorer+ - File Explorer companion")
            .set("CompanyName", "WinExplorer+")
            .set("LegalCopyright", "Copyright (c) 2026 Ivan")
            .set("OriginalFilename", "wxp-desktop.exe")
            .set("InternalName", "wxp-desktop");
        if let Err(error) = resource.compile() {
            panic!("failed to compile Windows resources: {error}");
        }
    }
}
