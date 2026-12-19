fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=../hub/mark.ico");
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("../hub/mark.ico")
            .set("ProductName", "Personal Agent")
            .set("FileDescription", "Personal Agent 预览")
            .set("OriginalFilename", "PersonalAgent.exe")
            .set("ProductVersion", env!("CARGO_PKG_VERSION"))
            .set("FileVersion", env!("CARGO_PKG_VERSION"));
        resource
            .compile_for(env!("CARGO_PKG_NAME"))
            .expect("build Windows resources");
    }
    // OHOS reports target_os=linux; never select desktop integrations by OS alone.
    println!("cargo:rustc-check-cfg=cfg(pa_mobile)");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android")
        || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("ohos")
    {
        println!("cargo:rustc-cfg=pa_mobile");
    }
}
