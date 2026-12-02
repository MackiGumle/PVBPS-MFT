//! Embeds the Windows version resource and icon into mft-tree.exe.

fn main() {
    println!("cargo:rerun-if-changed=assets/snowglobe.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/snowglobe.ico")
            .set("ProductName", "mft-tree")
            .set("FileDescription", "NTFS file tree scanner with a swarm over the treemap")
            .set("OriginalFilename", "mft-tree.exe")
            .set("LegalCopyright", "PVBPS student project");
        res.compile().expect("embedding the Windows resource");
    }
}
