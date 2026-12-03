fn main() {
    println!("cargo:rerun-if-changed=../icons/windows/archtype.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../icons/windows/archtype.ico");
        res.set("ProductName", "ArchType 拼音输入法");
        res.set("FileDescription", "ArchType 中文输入法");
        res.set("CompanyName", "ArchType");
        if let Err(e) = res.compile() {
            panic!("编译 Windows 图标与版本资源失败: {e}");
        }
    }
}
