//! OS integration: user verification (Touch ID / Mac password) and entitlement detection.

use futures::channel::oneshot;

/// Asks the user to verify with Touch ID, an Apple Watch or their Mac password.
/// Resolves to `Ok(())` once they have, or an error message if they cancel or it fails.
pub fn verify_user(reason: &str) -> oneshot::Receiver<Result<(), String>> {
    let (tx, rx) = oneshot::channel();
    imp::verify_user(reason, tx);
    rx
}

/// Whether this process is signed with the entitlement WebKit needs to offer system
/// passkeys (iCloud Keychain, security keys, phones) to pages.
pub fn has_system_passkey_entitlement() -> bool {
    imp::has_entitlement("com.apple.developer.web-browser.public-key-credential")
}

#[cfg(target_os = "macos")]
mod imp {
    use std::{ffi::c_void, sync::Mutex};

    use block2::RcBlock;
    use core_foundation::{
        base::{CFType, CFTypeRef, TCFType as _},
        boolean::CFBoolean,
        string::{CFString, CFStringRef},
    };
    use futures::channel::oneshot;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSError, NSString};
    use objc2_local_authentication::{LAContext, LAPolicy};

    pub fn verify_user(reason: &str, tx: oneshot::Sender<Result<(), String>>) {
        let tx = Mutex::new(Some(tx));
        let finish = move |result: Result<(), String>| {
            if let Some(tx) = tx.lock().unwrap().take() {
                let _ = tx.send(result);
            }
        };
        unsafe {
            let context = LAContext::new();
            let policy = LAPolicy::DeviceOwnerAuthentication;
            let reason = NSString::from_str(reason);
            // The context must outlive the evaluation, so the reply block keeps it.
            let keep_alive = context.clone();
            let reply = RcBlock::new(move |success: Bool, error: *mut NSError| {
                let _ = &keep_alive;
                if success.as_bool() {
                    finish(Ok(()));
                } else {
                    let message = error
                        .as_ref()
                        .map(|e| e.localizedDescription().to_string())
                        .unwrap_or_else(|| "Verification failed".into());
                    finish(Err(message));
                }
            });
            context.evaluatePolicy_localizedReason_reply(policy, &reason, &reply);
        }
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecTaskCreateFromSelf(allocator: *const c_void) -> *const c_void;
        fn SecTaskCopyValueForEntitlement(
            task: *const c_void,
            entitlement: CFStringRef,
            error: *mut *const c_void,
        ) -> CFTypeRef;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    pub fn has_entitlement(name: &str) -> bool {
        unsafe {
            let task = SecTaskCreateFromSelf(std::ptr::null());
            if task.is_null() {
                return false;
            }
            let key = CFString::new(name);
            let value = SecTaskCopyValueForEntitlement(
                task,
                key.as_concrete_TypeRef(),
                std::ptr::null_mut(),
            );
            CFRelease(task);
            if value.is_null() {
                return false;
            }
            let value = CFType::wrap_under_create_rule(value);
            value.downcast::<CFBoolean>().is_some_and(bool::from)
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use futures::channel::oneshot;

    pub fn verify_user(_reason: &str, tx: oneshot::Sender<Result<(), String>>) {
        let _ = tx.send(Err(
            "User verification is not available on this platform.".into()
        ));
    }

    pub fn has_entitlement(_name: &str) -> bool {
        false
    }
}
