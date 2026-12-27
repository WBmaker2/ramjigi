fn main() {
    println!("cargo:rerun-if-changed=assets");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/app.ico")
        .set_manifest_file("assets/app.manifest")
        .set_language(0x0412)
        .set("ProductName", "램지기")
        .set("FileDescription", "램지기 - 메모리 최적화");
    r.compile().expect("리소스 컴파일 실패");
}
