// Download progress. wry reports only start and end, so the list showed "0 B / ?" and the ring spun forever.
// wry's "decide destination" method is wrapped to keep each WKDownload; its NSProgress is read every second.
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{msg_send, sel};
use objc2_foundation::NSString;
use std::cell::RefCell;
use std::sync::OnceLock;

thread_local! {
    // shortcut: keyed by url, two downloads of the same url at once share one entry; key by WKDownload if that matters
    static LIVE: RefCell<Vec<(String, Retained<AnyObject>)>> = const { RefCell::new(vec![]) };
    // paused: url -> (resume data, web view, wry's delegate) to continue into the same file
    static PAUSED: RefCell<Vec<(String, Retained<AnyObject>, Retained<AnyObject>, Retained<AnyObject>)>> = const { RefCell::new(vec![]) };
}
static ORIG: OnceLock<Imp> = OnceLock::new();
type Decide = unsafe extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &AnyObject, &AnyObject, *const AnyObject);

unsafe fn url_of(download: &AnyObject) -> String {
    let req: *mut AnyObject = unsafe { msg_send![download, originalRequest] };
    let Some(req) = (unsafe { req.as_ref() }) else { return String::new() };
    let url: *mut AnyObject = unsafe { msg_send![req, URL] };
    let Some(url) = (unsafe { url.as_ref() }) else { return String::new() };
    let s: *mut NSString = unsafe { msg_send![url, absoluteString] };
    unsafe { s.as_ref() }.map(|s| s.to_string()).unwrap_or_default()
}

// -download:decideDestinationUsingResponse:suggestedFilename:completionHandler:
unsafe extern "C-unwind" fn decide(this: &AnyObject, sel: Sel, download: &AnyObject, resp: &AnyObject, name: &AnyObject, done: *const AnyObject) {
    let url = unsafe { url_of(download) };
    if let Some(d) = unsafe { Retained::retain(download as *const AnyObject as *mut AnyObject) } {
        LIVE.with(|l| l.borrow_mut().push((url, d)));
    }
    let orig: Decide = unsafe { std::mem::transmute(*ORIG.get().unwrap()) };
    unsafe { orig(this, sel, download, resp, name, done) }
}

/// After the first tab exists (wry registers its download delegate class lazily). Runs once.
pub fn install() {
    if ORIG.get().is_some() {
        return;
    }
    // objc2 names it "<module path>::WryDownloadDelegate<wry version>": match the part that doesn't change
    let found = AnyClass::classes().iter().copied().find(|c| c.name().to_str().is_ok_and(|n| n.contains("::WryDownloadDelegate")));
    let Some(cls) = found else { return };
    let s = sel!(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:);
    let m = unsafe { objc2::ffi::class_getInstanceMethod(cls, s) };
    if m.is_null() {
        return eprintln!("downloads: wry's delegate has no decideDestination method, no progress");
    }
    let imp: Imp = unsafe { std::mem::transmute(decide as Decide) };
    if let Some(old) = unsafe { objc2::ffi::method_setImplementation(m as *mut _, imp) } {
        let _ = ORIG.set(old);
    }
}

/// (bytes received, total bytes; total < 0 = unknown)
pub fn progress(url: &str) -> Option<(i64, i64)> {
    LIVE.with(|l| {
        let l = l.borrow();
        let d = &l.iter().find(|x| x.0 == url)?.1;
        let p: *mut AnyObject = unsafe { msg_send![&**d, progress] };
        let p = unsafe { p.as_ref() }?;
        let got: i64 = unsafe { msg_send![p, completedUnitCount] };
        let total: i64 = unsafe { msg_send![p, totalUnitCount] };
        Some((got, total))
    })
}

pub fn finish(url: &str) {
    LIVE.with(|l| {
        let mut l = l.borrow_mut();
        if let Some(i) = l.iter().position(|x| x.0 == url) {
            l.remove(i);
        }
    });
}

/// Stops the download and keeps WebKit's resume data (servers without range support give none: resume then fails).
pub fn pause(url: &str) {
    let Some(d) = LIVE.with(|l| l.borrow().iter().find(|x| x.0 == url).map(|x| x.1.clone())) else { return };
    let wv: *mut AnyObject = unsafe { msg_send![&*d, webView] };
    let delegate: *mut AnyObject = unsafe { msg_send![&*d, delegate] };
    let (Some(wv), Some(delegate)) = (unsafe { Retained::retain(wv) }, unsafe { Retained::retain(delegate) }) else { return cancel(url) };
    let url = url.to_string();
    let done = block2::RcBlock::new(move |data: *mut AnyObject| {
        if let Some(data) = unsafe { Retained::retain(data) } {
            PAUSED.with(|p| p.borrow_mut().push((url.clone(), data, wv.clone(), delegate.clone())));
        }
    });
    let _: () = unsafe { msg_send![&*d, cancel: &*done] };
}

/// false = nothing to resume from (no resume data)
pub fn resume(url: &str) -> bool {
    let Some(i) = PAUSED.with(|p| p.borrow().iter().position(|x| x.0 == url)) else { return false };
    let (url, data, wv, delegate) = PAUSED.with(|p| p.borrow_mut().remove(i));
    let done = block2::RcBlock::new(move |d: *mut AnyObject| {
        if let Some(d) = unsafe { Retained::retain(d) } {
            let _: () = unsafe { msg_send![&*d, setDelegate: &*delegate] }; // wry's delegate reports the end as usual
            LIVE.with(|l| l.borrow_mut().push((url.clone(), d)));
        }
    });
    let _: () = unsafe { msg_send![&*wv, resumeDownloadFromResumeData: &*data, completionHandler: &*done] };
    true
}

pub fn forget(url: &str) {
    PAUSED.with(|p| p.borrow_mut().retain(|x| x.0 != url));
}

pub fn cancel(url: &str) {
    LIVE.with(|l| {
        if let Some((_, d)) = l.borrow().iter().find(|x| x.0 == url) {
            let none: *const AnyObject = std::ptr::null();
            let _: () = unsafe { msg_send![&**d, cancel: none] }; // wry's didFail follows -> DownloadDone(false)
        }
    });
}
