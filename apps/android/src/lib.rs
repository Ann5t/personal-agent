#![cfg(target_os = "android")]

#[global_allocator]
static MEMORY: monty_alloc::LimitedAllocator = monty_alloc::LimitedAllocator;

use agent_protocol::runs::{MOBILE_WINDOW, OUTPUT_LIMIT, SCRIPT_LIMIT};
use jni::{
    JNIEnv,
    objects::{JByteArray, JClass},
    sys::jbyteArray,
};
use monty::MontyRun;
use monty_types::{CompileOptions, MontyObject, PrintWriter, ResourceLimits, ResourceTracker};
use std::{ptr, time::Duration};

// This cdylib is never loaded by the app process. The hard allocator limit can
// terminate the isolated service without taking the UI or device link with it.
fn calculate(script: Vec<u8>, input: Option<Vec<u8>>) -> Option<Vec<u8>> {
    if script.len() > SCRIPT_LIMIT || input.as_ref().is_some_and(|v| v.len() > MOBILE_WINDOW) {
        return None;
    }
    monty_alloc::set_hard_limit(Some(48 * 1024 * 1024)).ok()?;
    let limits = ResourceLimits {
        max_feed_duration: Some(Duration::from_secs(19)),
        max_memory: Some(32 * 1024 * 1024),
        max_recursion_depth: 150,
        max_suspensions: 0,
        max_total_sleep: Some(Duration::ZERO),
        ..ResourceLimits::default()
    };
    let (names, values) = match input {
        Some(bytes) => (
            vec!["input_data".to_owned()],
            vec![MontyObject::bytes(bytes)],
        ),
        None => (Vec::new(), Vec::new()),
    };
    let mut output = String::new();
    let source = String::from_utf8(script).ok()?;
    // No OS, file system, import or network callbacks. Only the approved input
    // bytes enter the interpreter. Discard the return value like a Python script.
    let result = MontyRun::new(source, "calculation.py", names, CompileOptions::default())
        .and_then(|mut run| {
            run.run(
                values,
                ResourceTracker::new(limits),
                PrintWriter::CollectString(&mut output, Some(OUTPUT_LIMIT)),
            )
        });
    let mut bytes = vec![u8::from(result.is_err())];
    if let Err(error) = result {
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(&error.to_string());
    }
    bytes.extend(&output.as_bytes()[..output.floor_char_boundary(OUTPUT_LIMIT)]);
    Some(bytes)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_ann5t_personalagent_CalculationService_calculate(
    env: JNIEnv,
    _class: JClass,
    code: JByteArray,
    data: JByteArray,
) -> jbyteArray {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let script = env.convert_byte_array(&code).ok()?;
        let input = if data.is_null() {
            None
        } else {
            Some(env.convert_byte_array(&data).ok()?)
        };
        let result = calculate(script, input)?;
        Some(env.byte_array_from_slice(&result).ok()?.into_raw())
    }))
    .ok()
    .flatten()
    .unwrap_or(ptr::null_mut())
}
