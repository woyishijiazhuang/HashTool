fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows" {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/app.ico");
        res.set_manifest_file("assets/app.manifest");
        res.set("FileDescription", "HashTool - 文件哈希计算");
        res.set("ProductName", "HashTool");
        res.set("OriginalFilename", "HashTool.exe");
        res.set("InternalName", "HashTool.exe");
        res.set("Comments", "文件哈希计算：把文件拖到程序图标上即可输出 MD5 / SHA1 / SHA256 / SHA512");
        res.set("FileVersion", "2.0.0.0");
        res.set("ProductVersion", "2.0.0.0");
        res.set_language(0x0804);
        if let Err(e) = res.compile() {
            eprintln!("warning: failed to embed Windows resources: {e}");
        }
        println!("cargo:rerun-if-changed=assets/app.ico");
        println!("cargo:rerun-if-changed=assets/app.manifest");
    }
}
