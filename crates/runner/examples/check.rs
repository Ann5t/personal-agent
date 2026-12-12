//! Explicit offline runner check for a machine with the required OS facilities.
use agent_runner::{Outcome, probe, run};
fn main() -> anyhow::Result<()> {
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--python-container") {
        match agent_runner::helper() {
            Ok(code) => std::process::exit(code),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(125)
            }
        }
    }
    let check = run(
        "import os,sysconfig;print(sysconfig.get_platform(),sorted(os.environ.keys()))",
        |_| true,
    )?;
    println!("{:?} {}", check.outcome, check.output);
    println!("{}", probe()?);
    let sum = run(
        "import statistics;print(statistics.mean([62, 71, 85, 90]))",
        |_| true,
    )?;
    assert_eq!(sum.outcome, Outcome::Complete);
    assert_eq!(sum.output, "77");
    let error = run("raise ValueError('bad input')", |_| true)?;
    assert_eq!(error.outcome, Outcome::Failed);
    assert!(error.output.contains("bad input"));
    let stopped = run("import time;print('ready');time.sleep(5)", |v| {
        !v.contains("ready")
    })?;
    assert_eq!(stopped.outcome, Outcome::Stopped);
    let capped = run("print('x'*200000)", |_| true)?;
    assert_eq!(capped.outcome, Outcome::TooMuchOutput);
    assert!(run(" ", |_| true).is_err());
    println!("PASS: isolation, calculation, script error, stop, output and input limits");
    Ok(())
}
