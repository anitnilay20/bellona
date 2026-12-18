//! WebKit content blocking: compiles rule sets with `WKContentRuleListStore` and
//! attaches them to web views. WebKit caches compiled lists on disk by identifier, so
//! after the first launch an unchanged list loads without recompiling.

use browser_core::adblock::RuleSet;

#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::RefCell;

    use block2::RcBlock;
    use futures::channel::oneshot;
    use objc2::{MainThreadMarker, rc::Retained};
    use objc2_foundation::{NSArray, NSError, NSString};
    use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore};
    use wry::WebViewExtMacOS as _;

    use super::RuleSet;

    pub type CompiledList = Retained<WKContentRuleList>;

    fn store() -> Result<Retained<WKContentRuleListStore>, String> {
        let mtm = MainThreadMarker::new().ok_or("content blocking must run on the main thread")?;
        unsafe { WKContentRuleListStore::defaultStore(mtm) }
            .ok_or_else(|| "WebKit has no content rule list store".into())
    }

    type Reply = Result<Option<CompiledList>, String>;
    type ReplyBlock = RcBlock<dyn Fn(*mut WKContentRuleList, *mut NSError)>;

    /// Wraps a WebKit `(WKContentRuleList?, NSError?)` completion handler in a future.
    fn reply_block() -> (ReplyBlock, oneshot::Receiver<Reply>) {
        let (tx, rx) = oneshot::channel();
        let tx = RefCell::new(Some(tx));
        let block = RcBlock::new(move |list: *mut WKContentRuleList, error: *mut NSError| {
            let reply = match unsafe { Retained::retain(list) } {
                Some(list) => Ok(Some(list)),
                None => match unsafe { Retained::retain(error) } {
                    Some(error) => Err(error.localizedDescription().to_string()),
                    None => Ok(None),
                },
            };
            if let Some(tx) = tx.borrow_mut().take() {
                let _ = tx.send(reply);
            }
        });
        (block, rx)
    }

    async fn look_up(identifier: &str) -> Option<CompiledList> {
        let store = store().ok()?;
        let (block, rx) = reply_block();
        unsafe {
            store.lookUpContentRuleListForIdentifier_completionHandler(
                Some(&NSString::from_str(identifier)),
                Some(&block),
            )
        };
        rx.await.ok()?.ok().flatten()
    }

    async fn compile_json(identifier: &str, json: &str) -> Result<CompiledList, String> {
        let store = store()?;
        let (block, rx) = reply_block();
        unsafe {
            store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                Some(&NSString::from_str(identifier)),
                Some(&NSString::from_str(json)),
                Some(&block),
            )
        };
        rx.await
            .map_err(|_| "WebKit dropped the request".to_string())?
            .and_then(|l| l.ok_or_else(|| "WebKit returned no list".into()))
    }

    /// Returns the compiled list and whether element hiding had to be dropped.
    pub async fn compile(set: &RuleSet) -> Result<(CompiledList, bool), String> {
        let fallback_id = format!("{}-net", set.identifier);
        if let Some(list) = look_up(&set.identifier).await {
            return Ok((list, false));
        }
        if let Some(list) = look_up(&fallback_id).await {
            return Ok((list, true));
        }
        match compile_json(&set.identifier, &set.json).await {
            Ok(list) => Ok((list, false)),
            Err(err) => {
                eprintln!(
                    "{} rules rejected ({err}); retrying without element hiding",
                    set.name
                );
                compile_json(&fallback_id, &set.fallback_json)
                    .await
                    .map(|l| (l, true))
            }
        }
    }

    /// Replaces the content rule lists on a web view.
    pub fn apply(webview: &wry::WebView, lists: &[CompiledList]) {
        let controller = webview.manager();
        unsafe {
            controller.removeAllContentRuleLists();
            for list in lists {
                controller.addContentRuleList(list);
            }
        }
    }

    /// Deletes compiled lists this browser stored earlier that aren't in `keep`.
    pub fn remove_stale(keep: Vec<String>) {
        let Ok(store) = store() else { return };
        let store_for_block = store.clone();
        let block = RcBlock::new(move |ids: *mut NSArray<NSString>| {
            let Some(ids) = (unsafe { Retained::retain(ids) }) else {
                return;
            };
            for id in ids.iter() {
                let id_str = id.to_string();
                let ours = id_str.starts_with(browser_core::adblock::IDENTIFIER_PREFIX);
                let kept = keep
                    .iter()
                    .any(|k| id_str == *k || id_str == format!("{k}-net"));
                if ours && !kept {
                    unsafe {
                        store_for_block.removeContentRuleListForIdentifier_completionHandler(
                            Some(&id),
                            Some(&RcBlock::new(|_: *mut NSError| {})),
                        )
                    };
                }
            }
        });
        unsafe { store.getAvailableContentRuleListIdentifiers(Some(&block)) };
    }
}

#[cfg(not(target_os = "macos"))]
mod other {
    use super::RuleSet;

    pub type CompiledList = ();

    pub async fn compile(_set: &RuleSet) -> Result<(CompiledList, bool), String> {
        Err("content blocking is only implemented for macOS".into())
    }

    pub fn apply(_webview: &wry::WebView, _lists: &[CompiledList]) {}

    pub fn remove_stale(_keep: Vec<String>) {}
}

#[cfg(not(target_os = "macos"))]
pub use other::*;
