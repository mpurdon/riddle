//! Native notifications with click-to-open (ARCHITECTURE.md, Notifications).
//!
//! On macOS 26 `tauri-plugin-notification` reports success and shows
//! nothing, so notifications went through `osascript`: visible, but a click
//! did nothing and the banner said "Script Editor". This module posts real
//! `UNUserNotificationCenter` notifications through the `objc2` bindings
//! Tauri already builds (no Swift, no Xcode step), with a delegate that
//! hands the `riddle://…` link in the notification's `userInfo` back to
//! Rust, which shows the main window and moves the hash router to the page.
//!
//! `UNUserNotificationCenter` only exists for a bundled app with a bundle
//! identifier; asked for one from a bare binary it throws. `tauri dev` is a
//! bare binary, so `install` reads `NSBundle.mainBundle.bundleIdentifier`
//! first and, when there is none, says so once at debug level and leaves
//! `system::notify` on the `osascript` path. The daily build
//! (`scripts/daily-build.sh`) is where the native path runs.
//!
//! The pure parts (link → route, the fallback rule, the script that
//! navigates) are plain functions with tests; nothing here posts a
//! notification under test.

use riddle_core::{parse_message_link, FindId};
use riddle_observability::{rdebug, rwarn, Category};
use tauri::{AppHandle, Manager};

/// The link a Find notification carries: `riddle://find/<findId>`.
pub fn find_link(id: &FindId) -> String {
    format!("riddle://find/{id}")
}

/// The webview's hash route for a notification link, or `None` for a link
/// nobody knows how to open (the window is shown as it was). The routes are
/// the ones `apps/desktop/src/app/routes.tsx` declares.
pub fn route_for_link(link: &str) -> Option<String> {
    let link = link.trim();
    if let Some((dig, message)) = parse_message_link(link) {
        return Some(format!("/inbox/{dig}/{message}"));
    }
    let path = link.split_whitespace().next()?;
    let segment = |prefix: &str| {
        path.strip_prefix(prefix)
            .filter(|id| !id.is_empty() && !id.contains('/'))
    };
    if let Some(id) = segment("riddle://find/") {
        return Some(format!("/finds/{id}"));
    }
    if let Some(id) = segment("riddle://director/") {
        return Some(format!("/director/{id}"));
    }
    None
}

/// The JavaScript that moves the hash router to `route`. The route is a JSON
/// string literal, so an id with a quote in it cannot break out of it.
pub fn navigate_script(route: &str) -> String {
    let target = serde_json::to_string(&format!("#{route}")).unwrap_or_else(|_| "\"#/\"".into());
    format!("window.location.hash = {target};")
}

/// The notification thread a link belongs to, so macOS stacks Finds under
/// Finds and briefs under briefs.
pub fn thread_for_link(link: Option<&str>) -> &'static str {
    match link {
        Some(l) if l.starts_with("riddle://find/") => "finds",
        Some(l) if l.starts_with("riddle://message/") => "messages",
        Some(_) => "riddle",
        None => "brief",
    }
}

/// Whether the native centre may be used: only a process that runs from a
/// bundle with an identifier has one. A bare `tauri dev` binary has none.
pub fn native_available(bundle_id: Option<&str>) -> bool {
    bundle_id.is_some_and(|id| !id.trim().is_empty())
}

/// What a click does: show the main window, then move it to the link's page
/// when the link names one.
pub fn open_link(handle: &AppHandle, link: Option<&str>) {
    crate::presence::show_main(handle);
    let Some(route) = link.and_then(route_for_link) else {
        rdebug!(Category::Ui, "notification opened; no route");
        return;
    };
    if let Some(w) = handle.get_webview_window("main") {
        if let Err(e) = w.eval(navigate_script(&route)) {
            rwarn!(Category::Ui, "notification route not opened: {e}");
        }
    }
}

/// Decide once whether the native centre is usable, install the click
/// delegate and ask for permission. Call from `setup`, on the main thread.
/// On a platform without the helper, or a build without a bundle id, this
/// is a no-op and `post` always returns `false`.
pub fn install(handle: &AppHandle) {
    #[cfg(target_os = "macos")]
    native::install(handle.clone());
    #[cfg(not(target_os = "macos"))]
    let _ = handle;
}

/// Post through the native centre. `false` means the caller must fall back
/// (not available here, or the centre refused): a missed notification never
/// fails the work that produced it.
pub fn post(title: &str, body: &str, link: Option<&str>) -> bool {
    #[cfg(target_os = "macos")]
    {
        native::post(title, body, link)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (title, body, link);
        false
    }
}

#[cfg(target_os = "macos")]
mod native {
    use super::{native_available, open_link, thread_for_link};
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass};
    use objc2_foundation::{ns_string, NSBundle, NSDictionary, NSError, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
        UNNotificationDismissActionIdentifier, UNNotificationPresentationOptions,
        UNNotificationRequest, UNNotificationResponse, UNUserNotificationCenter,
        UNUserNotificationCenterDelegate,
    };
    use riddle_observability::{rdebug, rwarn, Category};
    use std::panic::AssertUnwindSafe;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use tauri::AppHandle;

    /// Set by `install` when the centre answered; read by every `post`.
    static NATIVE: AtomicBool = AtomicBool::new(false);
    /// Request identifiers: unique per process, never reused, so no
    /// notification replaces an earlier one.
    static SEQ: AtomicU64 = AtomicU64::new(0);

    /// The `userInfo` key that carries the link.
    const LINK_KEY: &str = "link";

    pub struct Ivars {
        on_open: Box<dyn Fn(Option<String>) + Send + Sync>,
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements and Delegate does
        // not implement Drop. The centre calls the delegate on its own queue,
        // so the class is usable from any thread and the ivars are Send + Sync.
        #[unsafe(super(NSObject))]
        #[name = "RiddleNotificationDelegate"]
        #[ivars = Ivars]
        pub struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            /// Show the banner even while Riddle is frontmost: the Find was
            /// judged worth an interruption, and the user may be in another
            /// Space.
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                _notification: &UNNotification,
                completion: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                completion.call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List,));
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(
                &self,
                _center: &UNUserNotificationCenter,
                response: &UNNotificationResponse,
                completion: &block2::DynBlock<dyn Fn()>,
            ) {
                let dismissed = unsafe {
                    response
                        .actionIdentifier()
                        .isEqualToString(UNNotificationDismissActionIdentifier)
                };
                if !dismissed {
                    let link = link_of(response);
                    (self.ivars().on_open)(link);
                }
                completion.call(());
            }
        }
    );

    impl Delegate {
        fn new(on_open: Box<dyn Fn(Option<String>) + Send + Sync>) -> Retained<Self> {
            let this = Self::alloc().set_ivars(Ivars { on_open });
            unsafe { msg_send![super(this), init] }
        }
    }

    /// The link a response's notification carried, if any.
    fn link_of(response: &UNNotificationResponse) -> Option<String> {
        let info = response.notification().request().content().userInfo();
        let key: &AnyObject = ns_string!(LINK_KEY);
        let value = info.objectForKey(key)?;
        let s = value.downcast_ref::<NSString>()?;
        Some(s.to_string())
    }

    fn bundle_id() -> Option<String> {
        NSBundle::mainBundle()
            .bundleIdentifier()
            .map(|s| s.to_string())
    }

    pub fn install(handle: AppHandle) {
        if !native_available(bundle_id().as_deref()) {
            rdebug!(
                Category::Ui,
                "native notifications unavailable: no bundle id (tauri dev); using osascript"
            );
            return;
        }
        let delegate = Delegate::new(Box::new(move |link| {
            rdebug!(Category::Ui, "notification clicked");
            open_link(&handle, link.as_deref());
        }));
        // The centre keeps its delegate weakly; this one lives for the process.
        let delegate_ref: &Delegate = &delegate;
        let installed = objc2::exception::catch(AssertUnwindSafe(|| {
            let center = UNUserNotificationCenter::currentNotificationCenter();
            center.setDelegate(Some(ProtocolObject::from_ref(delegate_ref)));
            let done = RcBlock::new(|granted: Bool, err: *mut NSError| {
                if granted.as_bool() {
                    rdebug!(Category::Ui, "notifications authorised");
                } else if err.is_null() {
                    rdebug!(Category::Ui, "notifications not authorised");
                } else {
                    // SAFETY: a non-null NSError from the completion handler.
                    let code = unsafe { (*err).code() };
                    rdebug!(Category::Ui, "notifications not authorised: error {code}");
                }
            });
            center.requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert
                    | UNAuthorizationOptions::Sound
                    | UNAuthorizationOptions::Badge,
                &done,
            );
        }));
        match installed {
            Ok(()) => {
                std::mem::forget(delegate);
                NATIVE.store(true, Ordering::Release);
                rdebug!(Category::Ui, "native notifications ready");
            }
            Err(_) => rdebug!(
                Category::Ui,
                "native notifications unavailable: centre refused; using osascript"
            ),
        }
    }

    pub fn post(title: &str, body: &str, link: Option<&str>) -> bool {
        if !NATIVE.load(Ordering::Acquire) {
            return false;
        }
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let posted = objc2::exception::catch(AssertUnwindSafe(|| {
            let content = UNMutableNotificationContent::new();
            content.setTitle(&NSString::from_str(title));
            content.setBody(&NSString::from_str(body));
            content.setThreadIdentifier(&NSString::from_str(thread_for_link(link)));
            if let Some(link) = link {
                let value = NSString::from_str(link);
                let info = NSDictionary::from_slices(&[ns_string!(LINK_KEY)], &[&*value]);
                // SAFETY: the dictionary holds NSString keys and values, which
                // are property-list types as userInfo requires.
                unsafe {
                    content.setUserInfo(&Retained::cast_unchecked::<NSDictionary>(info));
                }
            }
            let id = NSString::from_str(&format!("riddle-{seq}"));
            let request =
                UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
            let done = RcBlock::new(move |err: *mut NSError| {
                if !err.is_null() {
                    // SAFETY: a non-null NSError from the completion handler.
                    let code = unsafe { (*err).code() };
                    rwarn!(Category::Ui, "notification {seq} not shown: error {code}");
                }
            });
            UNUserNotificationCenter::currentNotificationCenter()
                .addNotificationRequest_withCompletionHandler(&request, Some(&done));
        }));
        match posted {
            Ok(()) => true,
            Err(_) => {
                rwarn!(Category::Ui, "notification {seq} not shown: centre threw");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_find_link_opens_the_find_page() {
        assert_eq!(
            route_for_link("riddle://find/f_123").as_deref(),
            Some("/finds/f_123")
        );
    }

    #[test]
    fn a_copied_message_link_opens_the_message_with_its_dig() {
        assert_eq!(
            route_for_link("riddle://message/01a0cd10/01a0cd10:19f6 (Brad · Checking In)")
                .as_deref(),
            Some("/inbox/01a0cd10/01a0cd10:19f6")
        );
    }

    #[test]
    fn a_director_link_opens_the_conversation() {
        assert_eq!(
            route_for_link("riddle://director/conv_1 (Director: The Stack)").as_deref(),
            Some("/director/conv_1")
        );
    }

    #[test]
    fn an_unknown_or_empty_link_has_no_route() {
        assert_eq!(route_for_link("riddle://find/"), None);
        assert_eq!(route_for_link("riddle://find/a/b"), None);
        assert_eq!(route_for_link("https://example.com"), None);
        assert_eq!(route_for_link(""), None);
    }

    #[test]
    fn the_navigate_script_quotes_the_route_as_a_string_literal() {
        assert_eq!(
            navigate_script("/finds/f_1"),
            "window.location.hash = \"#/finds/f_1\";"
        );
        let script = navigate_script("/finds/f\"1");
        assert!(script.contains("\\\""), "{script}");
        assert!(script.ends_with(';'));
    }

    #[test]
    fn links_group_into_threads_and_briefs_have_their_own() {
        assert_eq!(thread_for_link(Some("riddle://find/f_1")), "finds");
        assert_eq!(thread_for_link(Some("riddle://message/d/m")), "messages");
        assert_eq!(thread_for_link(Some("riddle://director/c")), "riddle");
        assert_eq!(thread_for_link(None), "brief");
    }

    #[test]
    fn a_bare_binary_without_a_bundle_id_falls_back() {
        assert!(!native_available(None));
        assert!(!native_available(Some("")));
        assert!(!native_available(Some("  ")));
        assert!(native_available(Some("dev.codenaked.riddle")));
    }

    #[test]
    fn a_find_link_round_trips_through_its_route() {
        let id = FindId::from("f_abc");
        let link = find_link(&id);
        assert_eq!(link, "riddle://find/f_abc");
        assert_eq!(route_for_link(&link).as_deref(), Some("/finds/f_abc"));
    }
}
