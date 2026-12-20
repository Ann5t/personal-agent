//! Both Slint controls and Parley paragraphs use the same face.
pub fn family() -> &'static str {
    #[cfg(target_env = "ohos")]
    return FAMILY.get().map(String::as_str).unwrap_or("sans-serif");
    #[cfg(target_os = "android")]
    return "Noto Sans SC";
    #[cfg(windows)]
    return "Microsoft YaHei UI";
    #[cfg(not(any(windows, target_env = "ohos", target_os = "android")))]
    return "sans-serif";
}

// Both layout engines refer to one address across all codegen units.
// Inlining include_bytes! at each call site duplicates the CJK font in the APK.
#[cfg(target_os = "android")]
static ANDROID_FACE: &[u8] = include_bytes!(env!("READING_FONT"));

#[cfg_attr(target_os = "android", inline(never))]
pub fn data() -> Option<&'static [u8]> {
    #[cfg(target_env = "ohos")]
    return FONT.get().map(Vec::as_slice);
    #[cfg(target_os = "android")]
    return Some(ANDROID_FACE);
    #[cfg(not(any(target_env = "ohos", target_os = "android")))]
    None
}

#[cfg(target_env = "ohos")]
static FONT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
#[cfg(target_env = "ohos")]
static FAMILY: std::sync::OnceLock<String> = std::sync::OnceLock::new();

#[cfg(target_env = "ohos")]
pub fn prepare() -> Result<(), slint::PlatformError> {
    // Supply the generic mapping before Slint creates its platform. Register
    // the same font with the renderer only once the window exists.
    let mut fonts = fontique::Collection::new(Default::default());
    let bytes = std::fs::read("/system/fonts/HarmonyOS_Sans_SC.ttf")
        .map_err(|_| slint::PlatformError::Other("无法读取鸿蒙中文字体".into()))?;
    let font = FONT.get_or_init(|| bytes);
    let ids = fonts.register_fonts(
        fontique::Blob::new(std::sync::Arc::new(font.as_slice())),
        None,
    );
    let family = ids
        .first()
        .and_then(|(id, _)| fonts.family_name(*id))
        .ok_or_else(|| slint::PlatformError::Other("无法识别鸿蒙字体".into()))?;
    FAMILY.get_or_init(|| family.to_owned());
    for generic in [
        fontique::GenericFamily::SansSerif,
        fontique::GenericFamily::Serif,
        fontique::GenericFamily::Monospace,
    ] {
        fonts.set_generic_families(generic, ids.iter().map(|v| v.0));
    }
    i_slint_core::font_collection::supply(fonts)
}
