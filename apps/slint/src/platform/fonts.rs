//! Both Slint controls and Parley paragraphs use the same face.
pub fn family() -> &'static str {
    #[cfg(target_env = "ohos")]
    return FAMILY.get().map(String::as_str).unwrap_or("sans-serif");
    #[cfg(any(target_os = "android", pa_linux_face))]
    return "Noto Sans SC";
    #[cfg(windows)]
    return "Microsoft YaHei UI";
    #[cfg(not(any(windows, target_env = "ohos", target_os = "android", pa_linux_face)))]
    return "sans-serif";
}

// Both layout engines refer to one address across all codegen units.
// Inlining include_bytes! at each call site can duplicate the font in a package.
#[cfg(target_os = "android")]
static BUNDLED_FACE: &[u8] = include_bytes!(env!("READING_FONT"));
#[cfg(pa_linux_face)]
static BUNDLED_FACE: &[u8] = include_bytes!(env!("PA_LINUX_FACE"));

#[cfg_attr(any(target_os = "android", pa_linux_face), inline(never))]
pub fn data() -> Option<&'static [u8]> {
    #[cfg(target_env = "ohos")]
    return FONT.get().map(Vec::as_slice);
    #[cfg(any(target_os = "android", pa_linux_face))]
    return Some(BUNDLED_FACE);
    #[cfg(not(any(target_env = "ohos", target_os = "android", pa_linux_face)))]
    None
}

#[cfg(target_env = "ohos")]
static FONT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
#[cfg(target_env = "ohos")]
static FAMILY: std::sync::OnceLock<String> = std::sync::OnceLock::new();

#[cfg(any(target_env = "ohos", pa_linux_face))]
pub fn prepare() -> Result<(), slint::PlatformError> {
    // Supply the generic mapping before Slint creates its platform. Register
    // the same font with the renderer only once the window exists.
    let mut fonts = fontique::Collection::new(Default::default());
    #[cfg(target_env = "ohos")]
    let bytes = std::fs::read("/system/fonts/HarmonyOS_Sans_SC.ttf")
        .map_err(|_| slint::PlatformError::Other("无法读取鸿蒙中文字体".into()))?;
    #[cfg(target_env = "ohos")]
    let font = FONT.get_or_init(|| bytes).as_slice();
    #[cfg(pa_linux_face)]
    let font = BUNDLED_FACE;
    let ids = fonts.register_fonts(fontique::Blob::new(std::sync::Arc::new(font)), None);
    let family = ids
        .first()
        .and_then(|(id, _)| fonts.family_name(*id))
        .ok_or_else(|| {
            slint::PlatformError::Other("无法识别中文字体，请重新安装客户端。".into())
        })?;
    #[cfg(target_env = "ohos")]
    FAMILY.get_or_init(|| family.to_owned());
    #[cfg(pa_linux_face)]
    if family != self::family() {
        return Err(slint::PlatformError::Other(
            "Expected Noto Sans SC. Please reinstall the client.".into(),
        ));
    }
    for generic in [
        fontique::GenericFamily::SansSerif,
        fontique::GenericFamily::Serif,
        fontique::GenericFamily::Monospace,
    ] {
        fonts.set_generic_families(generic, ids.iter().map(|v| v.0));
    }
    i_slint_core::font_collection::supply(fonts)
}

// A headless window has no desktop backend to install the font. CI also
// supplies the verified face on Windows, where the CJK language pack is optional.
#[cfg(all(test, not(pa_mobile)))]
pub(crate) fn test_face(win: &dyn slint::platform::WindowAdapter) -> &'static str {
    if let Some(bytes) = data() {
        win.renderer().register_font_from_memory(bytes).unwrap();
    } else if let Some(path) = std::env::var_os("READING_FONT") {
        win.renderer()
            .register_font_from_path(path.as_ref())
            .unwrap();
        return "Noto Sans SC";
    }
    family()
}
