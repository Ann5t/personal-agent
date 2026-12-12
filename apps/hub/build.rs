use std::{env, fmt::Write, fs, path::Path};
fn collect(base: &Path, dir: &Path, output: &mut String) {
    let mut children: Vec<_> = fs::read_dir(dir)
        .expect("read UI assets")
        .map(|d| d.unwrap().path())
        .collect();
    children.sort();
    for file in children {
        if file.is_symlink() {
            continue;
        }
        if file.is_dir() {
            collect(base, &file, output);
            continue;
        }
        if !file.is_file() {
            continue;
        }
        let rel = file
            .strip_prefix(base)
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        assert!(!rel.ends_with(".map"), "do not bundle source maps");
        writeln!(output, "{rel:?} => Some(include_bytes!({file:?})),").unwrap();
    }
}
fn main() {
    #[cfg(windows)]
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=mark.ico");
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("mark.ico")
            .set("ProductName", "个人助手")
            .set("FileDescription", "个人助手")
            .set("OriginalFilename", "personal-agent.exe");
        if env::var("TARGET").as_deref() == Ok("aarch64-pc-windows-gnullvm") {
            resource
                .set_windres_path("aarch64-w64-mingw32-windres.exe")
                .set_ar_path("llvm-ar.exe");
        }
        resource
            .compile_for("personal-agent")
            .expect("build Windows resources");
    }
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../client/dist");
    println!("cargo:rerun-if-changed={}", base.display());
    let mut code = String::from("fn asset(path:&str)->Option<&'static [u8]>{ match path {\n");
    if base.join("index.html").is_file() {
        collect(&base, &base, &mut code);
    } else if env::var("PROFILE").unwrap() == "release" {
        panic!("First run npm ci and npm run build in apps/client");
    } else {
        println!(
            "cargo:warning=No UI bundle. Run npm run build in apps/client before starting the app."
        );
    }
    code.push_str("_ => None } }");
    fs::write(
        Path::new(&env::var("OUT_DIR").unwrap()).join("assets.rs"),
        code,
    )
    .unwrap();
}
