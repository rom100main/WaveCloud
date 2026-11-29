//! The SoundCloud sign-in page is hosted by WebKit on macOS.
use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{Context, NativeView, Window};
use objc2::{
    class, msg_send,
    rc::{Allocated, Retained},
    runtime::AnyObject,
};
use objc2_foundation::{NSArray, NSHTTPCookie, NSString};
use std::ptr::NonNull;

#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {}

pub struct LoginView {
    pub view: NativeView,
    webview: Retained<AnyObject>,
}

impl LoginView {
    pub fn new<T: 'static>(window: &mut Window, cx: &mut Context<T>) -> Result<Self, String> {
        // WebKit and GPUI native views are created and used on the UI thread.
        unsafe {
            let webview: Allocated<AnyObject> = msg_send![class!(WKWebView), alloc];
            let webview: Retained<AnyObject> = msg_send![webview, init];
            let url_string = NSString::from_str("https://soundcloud.com/signin");
            let url: Retained<AnyObject> = msg_send![class!(NSURL), URLWithString: &*url_string];
            let request: Retained<AnyObject> =
                msg_send![class!(NSURLRequest), requestWithURL: &*url];
            let _: *mut AnyObject = msg_send![&*webview, loadRequest: &*request];
            let view = NativeView::new(NonNull::from(&*webview).cast(), window, cx)
                .map_err(|e| format!("Couldn’t open sign-in: {e}"))?;
            Ok(Self { view, webview })
        }
    }

    pub fn clear_session() {
        // Only cookies belonging to SoundCloud's domains are removed from this app's store.
        unsafe {
            let store: Retained<AnyObject> =
                msg_send![class!(WKWebsiteDataStore), defaultDataStore];
            let cookie_store: Retained<AnyObject> = msg_send![&*store, httpCookieStore];
            let store_for_callback = cookie_store.clone();
            let completion = block2::RcBlock::new(
                move |cookies: NonNull<NSArray<NSHTTPCookie>>| {
                    for cookie in cookies.as_ref().iter() {
                        let domain = cookie.domain().to_string();
                        if domain == "soundcloud.com" || domain.ends_with(".soundcloud.com") {
                            let _: () = msg_send![&*store_for_callback, deleteCookie: &*cookie, completionHandler: std::ptr::null::<AnyObject>()];
                        }
                    }
                },
            );
            let _: () = msg_send![&*cookie_store, getAllCookies: &*completion];
        }
    }

    pub fn scan_cookies(&self, sender: UnboundedSender<String>) {
        // WebKit delivers the completion on the main thread. Only the SoundCloud
        // session cookie is forwarded, and it is never logged or persisted here.
        unsafe {
            let config: Retained<AnyObject> = msg_send![&*self.webview, configuration];
            let store: Retained<AnyObject> = msg_send![&*config, websiteDataStore];
            let cookies: Retained<AnyObject> = msg_send![&*store, httpCookieStore];
            let completion =
                block2::RcBlock::new(move |cookies: NonNull<NSArray<NSHTTPCookie>>| {
                    let cookies = cookies.as_ref();
                    for cookie in cookies.iter() {
                        let domain = cookie.domain().to_string();
                        if cookie.name().to_string() == "oauth_token"
                            && (domain == "soundcloud.com" || domain == ".soundcloud.com")
                        {
                            let _ = sender.unbounded_send(cookie.value().to_string());
                            break;
                        }
                    }
                });
            let _: () = msg_send![&*cookies, getAllCookies: &*completion];
        }
    }
}
