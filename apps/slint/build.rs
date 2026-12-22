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
    println!("cargo:rustc-check-cfg=cfg(pa_linux_face)");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("ohos")
    {
        println!("cargo:rerun-if-env-changed=READING_FONT");
        // A source build may use the system fonts. Preview packaging separately
        // checks for exactly one copy of the pinned font in the desktop binary.
        if let Some(path) = std::env::var_os("READING_FONT") {
            let path = std::fs::canonicalize(path).expect("READING_FONT must be a readable font");
            println!("cargo:rerun-if-changed={}", path.display());
            println!("cargo:rustc-env=PA_LINUX_FACE={}", path.display());
            println!("cargo:rustc-cfg=pa_linux_face");
        }
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android")
        || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("ohos")
    {
        println!("cargo:rustc-cfg=pa_mobile");
    }
}
