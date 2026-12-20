//! The same observations drive selection, capability search and occupancy.
//! Never expose bearer tickets, serial device paths or files from the host.
use super::{Sample, executor::Runtime, routing};
use crate::execution::{available, bench};
use anyhow::Result;
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

fn interpreter() -> Option<&'static str> {
    static PYTHON: OnceLock<Option<Runtime>> = OnceLock::new();
    if !available() {
        return None;
    }
    let runtime = PYTHON.get_or_init(|| Runtime::probe().ok()).as_ref()?;
    runtime.check().ok()?;
    Some(&runtime.python)
}

fn host_version(python: Option<&str>, tools: Value) -> String {
    let data = json!([
        std::env::consts::OS,
        std::env::consts::ARCH,
        env!("CARGO_PKG_VERSION"),
        python,
        tools
    ]);
    Sha256::digest(data.to_string().as_bytes())[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn current(stamp: &str) -> bool {
    stamp == host_version(interpreter(), bench::descriptions(&bench::advertised()))
}

pub(crate) fn host(db: &Connection) -> Result<Value> {
    let python = interpreter();
    let sample = Sample::from(&routing::report());
    let labels = bench::descriptions(&bench::advertised());
    let stamp = host_version(python, labels.clone());
    let running: Option<i64> = db.query_row(
        "SELECT (SELECT c.turn FROM calculations c LEFT JOIN run_routes r ON r.run=c.id
            WHERE c.state='running' AND coalesce(r.device,'')=''
            UNION ALL SELECT t.turn FROM lab_active t LEFT JOIN run_routes r ON r.run=-t.id
            WHERE coalesce(r.device,'')='' LIMIT 1)",
        [],
        |r| r.get(0),
    )?;
    Ok(
        json!({"os":std::env::consts::OS,"arch":std::env::consts::ARCH,"version":env!("CARGO_PKG_VERSION"),
            "python":python,"sandbox":python.is_some(),"capacity":sample.summary(),"slots":1,
            "available":sample.ready() && python.is_some(),"selection":format!("local.{stamp}"),
            "active_turn":running,"adapters":labels,
            "scope":"只读本次计算输入，临时目录可写，不联网。工程工具逐次批准。",
            "prerequisite":if python.is_none() {"计算需要 Linux x86_64 或 ARM64，在该机核对 Python 3、bubblewrap 和 prlimit，或在设置中配对执行端。"}
             else if !sample.ready() {"请释放内存或临时空间。"} else {""}
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn either_a_tool_or_an_interpreter_change_retires_the_local_choice() {
        let snapshot = host_version(Some("3.12"), json!({"avr":"one"}));
        assert_ne!(snapshot, host_version(Some("3.13"), json!({"avr":"one"})));
        assert_ne!(snapshot, host_version(Some("3.12"), json!({"avr":"two"})));
        assert_ne!(snapshot, host_version(None, json!({"avr":"one"})));
        assert!(!current("old"));
    }
}
