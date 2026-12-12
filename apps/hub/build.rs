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
