//! Direct clients receive a PCM WAV segment. Ignore late replies after navigation or stop.
use super::*;
use crate::platform::audio as native;
use base64::{Engine, engine::general_purpose::STANDARD};

thread_local! {
    pub(crate) static REQUEST: std::cell::Cell<u64> = const {std::cell::Cell::new(0)};
}
pub fn stop(ui: &Chat) -> u64 {
    let next = REQUEST.get().wrapping_add(1);
    REQUEST.set(next);
    native::stop();
    ui.set_playing("".into());
    next
}
pub fn receive(ui: &Chat, v: &Value) {
    let id = REQUEST.get();
    if v["request"].as_u64() != Some(id) {
        return;
    }
    let result = v["data"]
        .as_str()
        .and_then(|s| STANDARD.decode(s).ok())
        .filter(|b| valid(b));
    ui.set_playing(
        if let Some(b) = result {
            if native::play(b, id).is_err() {
                "本机无法播放原音"
            } else {
                "正在回听原音"
            }
        } else {
            "无法播放，请检查服务端音频组件"
        }
        .into(),
    );
}
fn valid(b: &[u8]) -> bool {
    b.len() > 44
        && b.len().is_multiple_of(2)
        && u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize == b.len() - 8
        && &b[..4] == b"RIFF"
        && &b[8..16] == b"WAVEfmt "
        && b[16..36]
            == [
                16, 0, 0, 0, 1, 0, 1, 0, 128, 62, 0, 0, 0, 125, 0, 0, 2, 0, 16, 0,
            ]
        && &b[36..40] == b"data"
        && u32::from_le_bytes(b[40..44].try_into().unwrap()) as usize == b.len() - 44
}
#[test]
fn rejects_truncated_or_mislabeled_audio() {
    let mut data=b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data\x02\0\0\0\0\0".to_vec();
    assert!(valid(&data));
    data[20] = 3;
    assert!(!valid(&data));
    assert!(!valid(&data[..10]));
}
