//! What agent tools need from the web view: running scripts that can `await` and
//! return values, and capturing the page as an image.
//!
//! On macOS this calls WebKit directly (`callAsyncJavaScript`, `takeSnapshot`): wry's
//! script callback can't wait for promises and panics on results it can't encode.

/// The agent page helpers (see `scripts/agent.js`).
pub const AGENT_JS: &str = include_str!("scripts/agent.js");

/// Where a script runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum World {
    /// With the page's own scripts (for `evaluate`).
    Page,
    /// An isolated world that shares only the DOM with the page.
    Agent,
}

/// Runs `body` as the body of an async function with `args` as string parameters.
/// `done` gets the returned string, or the exception message.
#[cfg(target_os = "macos")]
pub fn call(
    webview: &wry::WebView,
    body: &str,
    args: &[(&str, &str)],
    world: World,
    done: impl FnOnce(Result<String, String>) + 'static,
) {
    use std::cell::Cell;

    use block2::RcBlock;
    use objc2::{MainThreadMarker, rc::Retained, runtime::AnyObject};
    use objc2_foundation::{NSDictionary, NSError, NSNumber, NSString};
    use objc2_web_kit::WKContentWorld;
    use wry::WebViewExtMacOS as _;

    let Some(mtm) = MainThreadMarker::new() else {
        done(Err("not on the main thread".into()));
        return;
    };
    let view = webview.webview();
    // A named world lives only while someone holds it, and its globals (the element refs)
    // with it, so keep ours for the life of the app.
    thread_local! {
        static AGENT_WORLD: std::cell::OnceCell<Retained<WKContentWorld>> = const { std::cell::OnceCell::new() };
    }
    let world = match world {
        World::Page => unsafe { WKContentWorld::pageWorld(mtm) },
        World::Agent => AGENT_WORLD.with(|w| {
            w.get_or_init(|| unsafe {
                WKContentWorld::worldWithName(&NSString::from_str("gpui-browser-agent"), mtm)
            })
            .clone()
        }),
    };
    let keys: Vec<Retained<NSString>> = args.iter().map(|(k, _)| NSString::from_str(k)).collect();
    let values: Vec<Retained<NSString>> = args.iter().map(|(_, v)| NSString::from_str(v)).collect();
    let key_refs: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
    let value_refs: Vec<&AnyObject> = values.iter().map(|v| v.as_ref()).collect();
    let arguments = NSDictionary::<NSString, AnyObject>::from_slices(&key_refs, &value_refs);

    let done = Cell::new(Some(done));
    let handler = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
        let Some(done) = done.take() else { return };
        if let Some(error) = unsafe { error.as_ref() } {
            let mut message = error.localizedDescription().to_string();
            let info = error.userInfo();
            if let Some(detail) =
                info.objectForKey(&NSString::from_str("WKJavaScriptExceptionMessage"))
                && let Ok(detail) = detail.downcast::<NSString>()
            {
                message = detail.to_string();
            }
            done(Err(message));
            return;
        }
        let Some(value) = (unsafe { value.as_ref() }) else {
            done(Ok("null".into()));
            return;
        };
        if let Some(text) = value.downcast_ref::<NSString>() {
            done(Ok(text.to_string()));
        } else if let Some(number) = value.downcast_ref::<NSNumber>() {
            done(Ok(number.stringValue().to_string()));
        } else {
            done(Ok("(a value that could not be read)".into()));
        }
    });
    unsafe {
        view.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
            &NSString::from_str(body),
            Some(&arguments),
            None,
            &world,
            Some(&handler),
        );
    }
}

#[cfg(not(target_os = "macos"))]
pub fn call(
    _webview: &wry::WebView,
    _body: &str,
    _args: &[(&str, &str)],
    _world: World,
    done: impl FnOnce(Result<String, String>) + 'static,
) {
    done(Err("Agent tools need macOS for now".into()));
}

/// A captured page: JPEG bytes and pixel size.
pub struct Snapshot {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Captures what the web view shows, at most `max_width` pixels wide.
#[cfg(target_os = "macos")]
pub fn snapshot(
    webview: &wry::WebView,
    max_width: f64,
    done: impl FnOnce(Result<Snapshot, String>) + 'static,
) {
    use std::cell::Cell;

    use block2::RcBlock;
    use objc2::{MainThreadMarker, class, msg_send, rc::Retained, runtime::AnyObject};
    use objc2_app_kit::NSImage;
    use objc2_foundation::{NSData, NSDictionary, NSError, NSNumber, NSRect, NSString};
    use objc2_web_kit::WKSnapshotConfiguration;
    use wry::WebViewExtMacOS as _;

    let Some(mtm) = MainThreadMarker::new() else {
        done(Err("not on the main thread".into()));
        return;
    };
    let view = webview.webview();
    let bounds: NSRect = unsafe { msg_send![&*view, bounds] };
    let window: Option<Retained<AnyObject>> = unsafe { msg_send![&*view, window] };
    let scale: f64 = window
        .map(|w| unsafe { msg_send![&*w, backingScaleFactor] })
        .unwrap_or(2.0);
    if bounds.size.width < 1. || bounds.size.height < 1. {
        done(Err("the tab is not on screen (a background tab, or a window that has not drawn it yet). Use select_tab first, or read_page for its content".into()));
        return;
    }
    let config = unsafe { WKSnapshotConfiguration::new(mtm) };
    let width_points = bounds.size.width.min(max_width / scale.max(1.));
    unsafe {
        config.setSnapshotWidth(Some(&NSNumber::new_f64(width_points)));
        config.setAfterScreenUpdates(true);
    }

    let done = Cell::new(Some(done));
    let handler = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
        let Some(done) = done.take() else { return };
        if let Some(error) = unsafe { error.as_ref() } {
            done(Err(error.localizedDescription().to_string()));
            return;
        }
        let Some(image) = (unsafe { image.as_ref() }) else {
            done(Err("WebKit returned no image".into()));
            return;
        };
        let encoded = unsafe {
            let tiff: Option<Retained<NSData>> = msg_send![image, TIFFRepresentation];
            let rep: Option<Retained<AnyObject>> =
                tiff.and_then(|tiff| msg_send![class!(NSBitmapImageRep), imageRepWithData: &*tiff]);
            rep.and_then(|rep| {
                let key = NSString::from_str("NSImageCompressionFactor");
                let quality = NSNumber::new_f64(0.8);
                let properties =
                    NSDictionary::<NSString, AnyObject>::from_slices(&[&*key], &[quality.as_ref()]);
                // NSBitmapImageFileTypeJPEG
                let data: Option<Retained<NSData>> =
                    msg_send![&*rep, representationUsingType: 3usize, properties: &*properties];
                let width: isize = msg_send![&*rep, pixelsWide];
                let height: isize = msg_send![&*rep, pixelsHigh];
                data.map(|d| Snapshot {
                    jpeg: d.to_vec(),
                    width: width as u32,
                    height: height as u32,
                })
            })
        };
        done(encoded.ok_or_else(|| "Could not encode the snapshot".to_string()));
    });
    unsafe { view.takeSnapshotWithConfiguration_completionHandler(Some(&config), &handler) };
}

#[cfg(not(target_os = "macos"))]
pub fn snapshot(
    _webview: &wry::WebView,
    _max_width: f64,
    done: impl FnOnce(Result<Snapshot, String>) + 'static,
) {
    done(Err("Screenshots need macOS for now".into()));
}

/// Wraps an agent's script so the result always comes back as JSON text.
///
/// As an expression, the script's value is returned (`document.title`); otherwise it
/// runs as a function body that may `return`. Callers try the expression form first
/// when the script has no `return`, and fall back on a syntax error. (No `eval`: strict
/// Content-Security-Policy pages forbid it.)
pub fn evaluate_body(script: &str, as_expression: bool) -> String {
    let inner = if as_expression {
        format!("return (\n{}\n);", script.trim().trim_end_matches(';'))
    } else {
        script.to_string()
    };
    format!(
        "const __value = await (async () => {{\n{inner}\n}})();\n\
         if (__value === undefined) return 'undefined';\n\
         try {{ return JSON.stringify(__value, (k, v) => v instanceof Node ? `<${{v.nodeName.toLowerCase()}}>` : v) ?? String(__value); }}\n\
         catch (e) {{ return String(__value); }}"
    )
}

/// Whether to try `script` as an expression first.
pub fn looks_like_expression(script: &str) -> bool {
    !script.contains("return")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluate_wraps_expressions_and_bodies() {
        assert!(looks_like_expression("document.title"));
        assert!(evaluate_body("document.title;", true).contains("return (\ndocument.title\n);"));
        assert!(!looks_like_expression("const a = 1;\nreturn a + 1;"));
        assert!(evaluate_body("const a = 1;\nreturn a + 1;", false).contains("return a + 1;"));
    }
}
