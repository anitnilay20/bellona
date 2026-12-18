//! Writing imported cookies into the web engine's cookie store.
//!
//! wry's own `set_cookie` blocks the main thread (it spins the run loop for each
//! cookie), which would freeze the UI for large imports. Here every cookie is handed to
//! WebKit's `WKHTTPCookieStore` at once and the completions are counted asynchronously.
//! All tabs share the default website data store, so imported cookies apply to every
//! tab, open or new.

use browser_core::import::ImportedCookie;
use futures::channel::oneshot;

/// Stores the cookies. Resolves with how many WebKit accepted. Must run on the main thread.
#[cfg(target_os = "macos")]
pub fn import(cookies: Vec<ImportedCookie>) -> oneshot::Receiver<Result<usize, String>> {
    use std::{cell::RefCell, rc::Rc};

    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_web_kit::WKWebsiteDataStore;

    let (tx, rx) = oneshot::channel();
    let Some(mtm) = MainThreadMarker::new() else {
        let _ = tx.send(Err("cookies must be imported on the main thread".into()));
        return rx;
    };

    let ns_cookies: Vec<_> = cookies.iter().filter_map(ns_cookie).collect();
    let total = ns_cookies.len();
    if total == 0 {
        let _ = tx.send(Ok(0));
        return rx;
    }

    struct Progress {
        remaining: usize,
        tx: Option<oneshot::Sender<Result<usize, String>>>,
    }
    let progress = Rc::new(RefCell::new(Progress {
        remaining: total,
        tx: Some(tx),
    }));
    let store = unsafe { WKWebsiteDataStore::defaultDataStore(mtm).httpCookieStore() };
    for cookie in ns_cookies {
        let progress = progress.clone();
        let done = RcBlock::new(move || {
            let mut p = progress.borrow_mut();
            p.remaining -= 1;
            if p.remaining == 0
                && let Some(tx) = p.tx.take()
            {
                let _ = tx.send(Ok(total));
            }
        });
        unsafe { store.setCookie_completionHandler(&cookie, Some(&done)) };
    }
    rx
}

/// Builds an `NSHTTPCookie` the way wry does, or `None` if Foundation rejects it.
#[cfg(target_os = "macos")]
fn ns_cookie(c: &ImportedCookie) -> Option<objc2::rc::Retained<objc2_foundation::NSHTTPCookie>> {
    use objc2::runtime::AnyObject;
    use objc2_foundation::{
        NSDate, NSHTTPCookie, NSHTTPCookieDomain, NSHTTPCookieExpires, NSHTTPCookieName,
        NSHTTPCookiePath, NSHTTPCookiePropertyKey, NSHTTPCookieSecure, NSHTTPCookieValue,
        NSHTTPCookieVersion, NSMutableDictionary, NSString, ns_string,
    };

    if c.name.is_empty() || c.domain.is_empty() {
        return None;
    }
    let name = NSString::from_str(&c.name);
    let value = NSString::from_str(&c.value);
    let path = NSString::from_str(if c.path.is_empty() { "/" } else { &c.path });
    let domain = NSString::from_str(&c.domain);
    let properties: objc2::rc::Retained<NSMutableDictionary<NSHTTPCookiePropertyKey, AnyObject>> = unsafe {
        NSMutableDictionary::from_slices(
            &[
                NSHTTPCookieName,
                NSHTTPCookieValue,
                NSHTTPCookiePath,
                NSHTTPCookieDomain,
            ],
            &[&*name, &*value, &*path, &*domain],
        )
    };
    let expires = NSDate::dateWithTimeIntervalSince1970(c.expires);
    unsafe {
        properties.insert(NSHTTPCookieExpires, &*expires);
        properties.insert(NSHTTPCookieVersion, ns_string!("0"));
        if c.secure {
            properties.insert(NSHTTPCookieSecure, ns_string!("TRUE"));
        }
    }
    if c.http_only {
        // Foundation has no public key constant for this; WebKit reads "HttpOnly".
        properties.insert(ns_string!("HttpOnly"), ns_string!("TRUE"));
    }
    unsafe { NSHTTPCookie::cookieWithProperties(&properties) }
}

#[cfg(not(target_os = "macos"))]
pub fn import(_cookies: Vec<ImportedCookie>) -> oneshot::Receiver<Result<usize, String>> {
    let (tx, rx) = oneshot::channel();
    let _ = tx.send(Err("cookie import is only supported on macOS".into()));
    rx
}
