pub(crate) mod runner;
use crate::{App, Running, runtime};
use anyhow::{Context, Result};
use jni::{
    JNIEnv,
    objects::{JByteArray, JClass, JString},
    sys::jstring,
};
use std::{path::Path, ptr, sync::Mutex};
use zeroize::Zeroizing;

static LOCAL: Mutex<Option<(tokio::runtime::Runtime, Running)>> = Mutex::new(None);

fn launch(dir: &str, key: &[u8]) -> Result<String> {
    let mut state = LOCAL
        .lock()
        .map_err(|_| anyhow::anyhow!("无法启动本机工作区"))?;
    if let Some((_, app)) = state.as_ref() {
        return Ok(app.url.clone());
    }
    let engine = runtime()?;
    let key: [u8; 32] = key.try_into().context("本机密钥异常")?;
    let app = engine.block_on(App::open(Path::new(dir), Some(key))?.start(0))?;
    let url = app.url.clone();
    *state = Some((engine, app));
    Ok(url)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_ann5t_personalagent_MainActivity_startLocal(
    mut env: JNIEnv,
    _class: JClass,
    dir: JString,
    secret: JByteArray,
) -> jstring {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<jstring> {
        runner::init(&mut env)?;
        let path: String = env.get_string(&dir)?.into();
        let key = Zeroizing::new(env.convert_byte_array(&secret)?);
        let url = launch(&path, &key)?;
        Ok(env.new_string(url)?.into_raw())
    }));
    match res {
        Ok(Ok(value)) => value,
        _ => {
            let _ = env.throw_new(
                "java/lang/IllegalStateException",
                "暂时无法打开本机数据，请检查存储空间和应用版本。",
            );
            ptr::null_mut()
        }
    }
}
