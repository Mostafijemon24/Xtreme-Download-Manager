//! Platform helpers: capture the app's own web view to a PNG (used by `--screenshot`).

use std::path::PathBuf;

#[cfg(target_os = "macos")]
pub fn capture_webview<R: tauri::Runtime>(win: &tauri::WebviewWindow<R>, out: PathBuf, done: std::sync::mpsc::Sender<Result<(), String>>) {
    let res = win.with_webview(move |wv| {
        use block2::RcBlock;
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
        use objc2_foundation::{NSDictionary, NSError};
        use objc2_web_kit::{WKSnapshotConfiguration, WKWebView};
        let ptr = wv.inner() as *const WKWebView;
        if ptr.is_null() {
            let _ = done.send(Err("no web view".into()));
            return;
        }
        let Some(mtm) = MainThreadMarker::new() else {
            let _ = done.send(Err("not on the main thread".into()));
            return;
        };
        let webview: &WKWebView = unsafe { &*ptr };
        let cfg = unsafe { WKSnapshotConfiguration::new(mtm) };
        unsafe { cfg.setAfterScreenUpdates(true) };
        let done2 = done.clone();
        let out2 = out.clone();
        let block = RcBlock::new(move |image: *mut NSImage, _err: *mut NSError| {
            let r = (|| -> Result<(), String> {
                let image = unsafe { image.as_ref() }.ok_or("snapshot returned no image")?;
                let tiff = image.TIFFRepresentation().ok_or("no TIFF data")?;
                let rep = NSBitmapImageRep::imageRepWithData(&tiff).ok_or("no bitmap")?;
                let props = NSDictionary::new();
                let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }.ok_or("PNG encoding failed")?;
                std::fs::write(&out2, png.to_vec()).map_err(|e| e.to_string())?;
                Ok(())
            })();
            let _ = done2.send(r);
        });
        unsafe { webview.takeSnapshotWithConfiguration_completionHandler(Some(&cfg), &block) };
    });
    if let Err(e) = res {
        let _ = done_err(e.to_string());
    }
    fn done_err(_e: String) {}
}

#[cfg(not(target_os = "macos"))]
pub fn capture_webview<R: tauri::Runtime>(_win: &tauri::WebviewWindow<R>, _out: PathBuf, done: std::sync::mpsc::Sender<Result<(), String>>) {
    let _ = done.send(Err("Window capture for --screenshot is implemented for macOS in this version.".into()));
}
