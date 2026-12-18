fn main() {
    let src = std::env::var("OH_ORIG").unwrap();
    let dest = std::env::var("OH_ALIAS").unwrap();
    let args = std::env::args().skip(1).map(|s| {
        s.replace(&src, &dest)
            .replace(&src.replace("\\", "/"), &dest.replace("\\", "/"))
    });
    let args: Vec<_> = args.collect();
    for a in &args {
        if let Some(p) = a.strip_prefix("@") {
            let s = std::fs::read_to_string(p).unwrap();
            std::fs::write(
                p,
                s.replace(&src, &dest)
                    .replace(&src.replace("\\", "\\\\"), &dest.replace("\\", "\\\\")),
            )
            .unwrap();
        }
    }
    let status = std::process::Command::new(std::env::var("OH_CC").unwrap())
        .args(args)
        .status()
        .unwrap();
    std::process::exit(status.code().unwrap_or(1))
}
