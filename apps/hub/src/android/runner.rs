//! JNI bridge to one non-exported Android isolated service. Never evaluate code
//! in the hub process, in the WebView, or in the application's file system.
use agent_protocol::runs::{MOBILE_RUNTIME, OUTPUT_LIMIT};
use anyhow::{Result, bail, ensure};
use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JByteArray, JObject, JValue},
};
use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

static BRIDGE: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();

pub(super) fn init(env: &mut JNIEnv) -> Result<()> {
    if BRIDGE.get().is_none() {
        let class = env.find_class("io/github/ann5t/personalagent/IsolatedRunner")?;
        let _ = BRIDGE.set((env.get_java_vm()?, env.new_global_ref(class)?));
    }
    Ok(())
}

pub(crate) enum Outcome {
    Complete,
    Failed,
    Stopped,
    TimedOut,
    TooMuchOutput,
}
pub(crate) struct Report {
    pub outcome: Outcome,
    pub output: String,
}

pub(crate) fn probe() -> Result<String> {
    let report = run_with_data("print(sum([1, 2, 3]))", None, |_| true)?;
    ensure!(
        matches!(report.outcome, Outcome::Complete) && report.output.trim() == "6",
        "isolated calculation unavailable"
    );
    Ok(MOBILE_RUNTIME.to_owned())
}

pub(crate) fn run_with_data(
    script: &str,
    data: Option<&[u8]>,
    mut progress: impl FnMut(&str) -> bool,
) -> Result<Report> {
    let (vm, class) = BRIDGE
        .get()
        .ok_or_else(|| anyhow::anyhow!("android runner unavailable"))?;
    let mut env = vm.attach_current_thread()?;
    let result = env.with_local_frame(16, |env| {
        let code = env.byte_array_from_slice(script.as_bytes())?;
        let data = match data {
            Some(bytes) => JObject::from(env.byte_array_from_slice(bytes)?),
            None => JObject::null(),
        };
        let start = Instant::now();
        let call = env
            .call_static_method(
                class,
                "start",
                "([B[B)Lio/github/ann5t/personalagent/IsolatedRunner;",
                &[JValue::Object(&code), JValue::Object(&data)],
            )?
            .l()?;
        ensure!(!call.is_null(), "calculation could not start");
        let result = (|| -> Result<Report> {
            loop {
                if !progress("") {
                    return Ok(Report {
                        outcome: Outcome::Stopped,
                        output: String::new(),
                    });
                }
                if start.elapsed() >= Duration::from_secs(20) {
                    return Ok(Report {
                        outcome: Outcome::TimedOut,
                        output: String::new(),
                    });
                }
                let response = env.call_method(&call, "poll", "()[B", &[])?.l()?;
                if response.is_null() {
                    continue;
                }
                let bytes = env.convert_byte_array(JByteArray::from(response))?;
                ensure!(!bytes.is_empty(), "empty result");
                if bytes.len() > OUTPUT_LIMIT + 1 {
                    return Ok(Report {
                        outcome: Outcome::TooMuchOutput,
                        output: String::new(),
                    });
                }
                let outcome = match bytes[0] {
                    0 => Outcome::Complete,
                    1 => Outcome::Failed,
                    _ => bail!("isolated calculation stopped"),
                };
                return Ok(Report {
                    outcome,
                    output: String::from_utf8(bytes[1..].to_vec())?,
                });
            }
        })();
        if env.exception_check()? {
            env.exception_clear()?;
        }
        env.call_method(&call, "close", "()V", &[])?;
        result
    });
    if env.exception_check()? {
        env.exception_clear()?;
    }
    result
}
