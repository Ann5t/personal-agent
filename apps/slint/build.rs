fn main() {
    // OHOS reports target_os=linux; never select desktop integrations by OS alone.
    println!("cargo:rustc-check-cfg=cfg(pa_mobile)");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android")
        || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("ohos")
    {
        println!("cargo:rustc-cfg=pa_mobile");
    }
}
