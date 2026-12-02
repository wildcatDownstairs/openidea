//! The installed Xcode's app icon, for the New Project wizard's Xcode Project entry. It is read
//! from the user's own Xcode at runtime (`NSWorkspace.iconForFile`), so no Apple artwork ships;
//! without Xcode, or off macOS, the wizard draws the bundled Simple Icons glyph instead.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Pixel size of the rendered icon: 32 px drawn at 16 pt in the list, sharp on Retina screens.
#[cfg(target_os = "macos")]
const PIXELS: isize = 64;

/// The `.app` bundle a developer directory belongs to (`/Applications/Xcode.app` for
/// `/Applications/Xcode.app/Contents/Developer`); `None` for the Command Line Tools.
pub fn app_of(developer_dir: &Path) -> Option<PathBuf> {
    developer_dir.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf)
}

/// The active Xcode: the one `DEVELOPER_DIR` or `xcode-select -p` names, else
/// `/Applications/Xcode.app` when it exists.
fn active_xcode() -> Option<PathBuf> {
    let developer_dir = ide_core::process::host_var_os("DEVELOPER_DIR").map(PathBuf::from).or_else(|| {
        let out = std::process::Command::new("xcode-select").arg("-p").output().ok()?;
        out.status.success().then(|| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
    });
    developer_dir
        .as_deref()
        .and_then(app_of)
        .or_else(|| Some(PathBuf::from("/Applications/Xcode.app")))
        .filter(|app| app.is_dir())
}

/// The active Xcode's icon as a PNG `data:` URL; `None` without Xcode, off macOS, or with
/// `OPENIDEA_NO_XCODE_ICON` set (to see the fallback). Read when the wizard first asks, then kept
/// for the run and in `cache_dir` across runs (see [`cached_png`]).
pub fn data_url(cache_dir: Option<&Path>) -> Option<String> {
    static ICON: OnceLock<Option<String>> = OnceLock::new();
    ICON.get_or_init(|| {
        if std::env::var_os("OPENIDEA_NO_XCODE_ICON").is_some() {
            return None;
        }
        let app = active_xcode()?;
        let png = match cache_dir {
            Some(dir) => cached_png(dir, &app, render)?,
            None => render(&app)?,
        };
        use base64::Engine as _;
        Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png)))
    })
    .clone()
}

/// What the cached icon of `app` depends on: its path and when its `Info.plist` last changed,
/// which an Xcode update (and with it a new icon) changes.
pub fn cache_key(app: &Path) -> Option<String> {
    let modified = std::fs::metadata(app.join("Contents/Info.plist")).ok()?.modified().ok()?;
    let nanos = modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    let mut hasher = blake3::Hasher::new();
    hasher.update(app.as_os_str().as_encoded_bytes());
    hasher.update(&nanos.to_le_bytes());
    Some(hasher.finalize().to_hex()[..16].to_owned())
}

/// The icon of `app` from `dir` when its [`cache_key`] still matches, else rendered and stored,
/// replacing the icons of other keys.
pub fn cached_png(dir: &Path, app: &Path, render: impl FnOnce(&Path) -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    let Some(key) = cache_key(app) else { return render(app) };
    let file = dir.join(format!("{key}.png"));
    if let Ok(png) = std::fs::read(&file) {
        return Some(png);
    }
    let png = render(app)?;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let written = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&file, &png));
    if let Err(error) = written {
        tracing::warn!(%error, "cannot cache the Xcode icon");
    }
    Some(png)
}

#[cfg(target_os = "macos")]
fn render(app: &Path) -> Option<Vec<u8>> {
    use objc2::AnyThread;
    use objc2_app_kit::{
        NSBitmapImageFileType, NSBitmapImageRep, NSCompositingOperation, NSDeviceRGBColorSpace, NSGraphicsContext,
        NSWorkspace,
    };
    use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

    let icon = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&app.to_string_lossy()));
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            PIXELS,
            PIXELS,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            0,
        )
    }?;
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    let size = PIXELS as f64;
    icon.drawInRect_fromRect_operation_fraction(
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(size, size)),
        NSRect::ZERO,
        NSCompositingOperation::Copy,
        1.0,
    );
    context.flushGraphics();
    NSGraphicsContext::restoreGraphicsState_class();
    let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
    Some(png.to_vec())
}

#[cfg(not(target_os = "macos"))]
fn render(_app: &Path) -> Option<Vec<u8>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_app_of_a_developer_dir() {
        assert_eq!(
            app_of(Path::new("/Applications/Xcode-27.1.app/Contents/Developer")),
            Some(PathBuf::from("/Applications/Xcode-27.1.app"))
        );
        // The Command Line Tools have no app: the wizard falls back to /Applications/Xcode.app, then the glyph.
        assert_eq!(app_of(Path::new("/Library/Developer/CommandLineTools")), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn renders_an_app_icon_as_png() {
        // Any app's icon goes through the same path as Xcode's.
        let png = render(Path::new("/System/Applications/Calculator.app")).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        // IHDR: width and height.
        assert_eq!(&png[16..24], &[0, 0, 0, 64, 0, 0, 0, 64]);
    }

    /// A fake Xcode.app whose `Info.plist` was last changed at `secs`.
    fn fake_app(root: &Path, secs: u64) -> PathBuf {
        let app = root.join("Xcode.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        let plist = std::fs::File::create(app.join("Contents/Info.plist")).unwrap();
        plist.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)).unwrap();
        app
    }

    #[test]
    fn the_cache_key_follows_the_app_and_its_info_plist() {
        let tmp = tempfile::tempdir().unwrap();
        let app = fake_app(tmp.path(), 1_700_000_000);
        let key = cache_key(&app).unwrap();
        assert_eq!(cache_key(&app).unwrap(), key);
        // An update rewrites Info.plist.
        let updated = fake_app(tmp.path(), 1_800_000_000);
        assert_ne!(cache_key(&updated).unwrap(), key);
        // Another Xcode with the same date.
        let other = tmp.path().join("beta");
        std::fs::create_dir_all(&other).unwrap();
        let beta = fake_app(&other, 1_800_000_000);
        assert_ne!(cache_key(&beta), cache_key(&updated));
        assert_eq!(cache_key(&tmp.path().join("Missing.app")), None);
    }

    #[test]
    fn the_cached_icon_is_reused_until_xcode_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let app = fake_app(tmp.path(), 1_700_000_000);
        let renders = std::cell::Cell::new(0);
        let render = |_: &Path| {
            renders.set(renders.get() + 1);
            Some(vec![renders.get() as u8])
        };
        assert_eq!(cached_png(&cache, &app, render), Some(vec![1]));
        assert_eq!(cached_png(&cache, &app, render), Some(vec![1]), "read from the cache");
        assert_eq!(renders.get(), 1);

        fake_app(tmp.path(), 1_800_000_000);
        assert_eq!(cached_png(&cache, &app, render), Some(vec![2]), "rendered again after an update");
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1, "the old icon is gone");
        // Nothing is cached when there is nothing to show.
        let none = cached_png(&tmp.path().join("other"), &app, |_| None);
        assert_eq!(none, None);
    }

    #[test]
    fn no_icon_when_switched_off() {
        // SAFETY: no other test of this binary reads the variable.
        unsafe { std::env::set_var("OPENIDEA_NO_XCODE_ICON", "1") };
        assert_eq!(data_url(None), None);
    }
}
