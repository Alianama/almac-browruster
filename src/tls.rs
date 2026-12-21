// Certificate errors. wry's navigation delegate has neither a failed-load nor a server-trust callback, so a site with a
// self-signed / expired certificate (router, NAS, https://<ip>:8443) loaded forever with no error.
// Both methods are added to wry's delegate class: a failed load comes back as Ev::LoadFailed, and a certificate the
// user chose to trust (by its SHA-256 fingerprint, never by host alone) is accepted.
use crate::app::Ev;
use block2::Block;
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{msg_send, sel};
use objc2_foundation::{NSError, NSString};
use std::ffi::c_void;
use std::sync::Mutex;
use tao::event_loop::EventLoopProxy;

type CF = *const c_void;
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecTrustCopyCertificateChain(trust: CF) -> CF; // macOS 12+, +1
    fn SecCertificateCopyData(cert: CF) -> CF; // +1
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFArrayGetCount(a: CF) -> isize;
    fn CFArrayGetValueAtIndex(a: CF, i: isize) -> CF;
    fn CFDataGetBytePtr(d: CF) -> *const u8;
    fn CFDataGetLength(d: CF) -> isize;
    fn CFRelease(p: CF);
}

static PROXY: Mutex<Option<EventLoopProxy<Ev>>> = Mutex::new(None);
static TRUSTED: Mutex<Vec<(String, String)>> = Mutex::new(vec![]); // (host, leaf fingerprint) the user proceeded to

pub fn trust(host: &str, fp: &str) {
    let mut t = TRUSTED.lock().unwrap();
    t.retain(|(h, _)| h != host);
    t.push((host.into(), fp.into()));
}
pub fn overridden(host: &str) -> bool {
    TRUSTED.lock().unwrap().iter().any(|(h, _)| h == host)
}

/// SHA-256 of the leaf certificate in a CFArray of SecCertificate
unsafe fn leaf_fp(chain: CF) -> Option<String> {
    use sha2::Digest;
    if chain.is_null() || unsafe { CFArrayGetCount(chain) } < 1 {
        return None;
    }
    let data = unsafe { SecCertificateCopyData(CFArrayGetValueAtIndex(chain, 0)) };
    if data.is_null() {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(CFDataGetBytePtr(data), CFDataGetLength(data) as usize) };
    let fp = format!("{:x}", sha2::Sha256::digest(bytes));
    unsafe { CFRelease(data) };
    Some(fp)
}

// -webView:didReceiveAuthenticationChallenge:completionHandler:
unsafe extern "C-unwind" fn challenge(_this: &AnyObject, _sel: Sel, _wv: &AnyObject, ch: &AnyObject, done: &Block<dyn Fn(isize, *mut AnyObject)>) {
    const USE: isize = 0;
    const DEFAULT: isize = 1;
    let space: &AnyObject = unsafe { msg_send![ch, protectionSpace] };
    let method: &NSString = unsafe { msg_send![space, authenticationMethod] };
    if method.to_string() == "NSURLAuthenticationMethodServerTrust" {
        let host: &NSString = unsafe { msg_send![space, host] };
        let host = host.to_string();
        let want = TRUSTED.lock().unwrap().iter().find(|(h, _)| *h == host).map(|t| t.1.clone());
        if let Some(want) = want {
            let trust: CF = unsafe { msg_send![space, serverTrust] };
            let chain = unsafe { SecTrustCopyCertificateChain(trust) };
            let fp = unsafe { leaf_fp(chain) };
            if !chain.is_null() {
                unsafe { CFRelease(chain) };
            }
            if fp.as_deref() == Some(want.as_str()) {
                let cls = AnyClass::get(c"NSURLCredential").unwrap();
                let cred: *mut AnyObject = unsafe { msg_send![cls, credentialForTrust: trust] };
                return done.call((USE, cred));
            }
        }
    }
    done.call((DEFAULT, std::ptr::null_mut()))
}

// -webView:didFailProvisionalNavigation:withError: (main frame could not load: DNS, refused, TLS...)
unsafe extern "C-unwind" fn failed(_this: &AnyObject, _sel: Sel, wv: &AnyObject, _nav: *mut AnyObject, err: &NSError) {
    // -999 = replaced by another navigation; WebKitErrorDomain covers downloads and policy changes
    if err.domain().to_string() != "NSURLErrorDomain" || err.code() == -999 {
        return;
    }
    let info: *mut AnyObject = unsafe { msg_send![err, userInfo] };
    let get = |k: &str| -> *mut AnyObject { if info.is_null() { std::ptr::null_mut() } else { unsafe { msg_send![info, objectForKey: &*NSString::from_str(k)] } } };
    let url_obj = get("NSErrorFailingURLKey");
    let url = if url_obj.is_null() { get("NSErrorFailingURLStringKey") } else { unsafe { msg_send![url_obj, absoluteString] } };
    let url = unsafe { url.cast::<NSString>().as_ref() }.map(|s| s.to_string()).unwrap_or_default();
    let fp = unsafe { leaf_fp(get("NSErrorPeerCertificateChainKey") as CF) };
    let text = err.localizedDescription().to_string();
    if let Some(p) = PROXY.lock().unwrap().as_ref() {
        let _ = p.send_event(Ev::LoadFailed(wv as *const AnyObject as usize, url, err.code() as i64, text, fp));
    }
}

/// Call before any tab exists: WebKit reads which delegate methods exist when a web view gets its delegate.
pub fn install(proxy: EventLoopProxy<Ev>, any_view: &wry::WebView, remembered: &serde_json::Value) {
    use wry::WebViewExtMacOS;
    *PROXY.lock().unwrap() = Some(proxy);
    for (h, fp) in remembered.as_object().into_iter().flatten() {
        if let Some(fp) = fp.as_str() {
            trust(h, fp);
        }
    }
    let delegate: *mut AnyObject = unsafe { msg_send![&*any_view.webview(), navigationDelegate] };
    let Some(delegate) = (unsafe { delegate.as_ref() }) else { return eprintln!("tls: web view has no navigation delegate") };
    let cls = delegate.class() as *const AnyClass as *mut AnyClass;
    let imp: objc2::runtime::Imp = unsafe { std::mem::transmute(challenge as unsafe extern "C-unwind" fn(_, _, _, _, _)) };
    unsafe { objc2::ffi::class_addMethod(cls, sel!(webView:didReceiveAuthenticationChallenge:completionHandler:), imp, c"v@:@@@?".as_ptr()) };
    let imp: objc2::runtime::Imp = unsafe { std::mem::transmute(failed as unsafe extern "C-unwind" fn(_, _, _, _, _)) };
    unsafe { objc2::ffi::class_addMethod(cls, sel!(webView:didFailProvisionalNavigation:withError:), imp, c"v@:@@@".as_ptr()) };
}
