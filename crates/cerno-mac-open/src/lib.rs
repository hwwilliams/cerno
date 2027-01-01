//! Takes the folders and photos the Mac asks Cerno to open (D-160, D-176). One dropped on the Dock
//! icon, opened with Cerno from the Finder, or given to `open -a Cerno` comes in an Open Documents
//! Apple Event.
//! AppKit would pass that event on to the app delegate's `application:openURLs:` and
//! `application:openFiles:`. winit's delegate has neither method, and winit stops when the
//! delegate isn't its own. So this crate takes the event itself, with a handler that it installs as
//! the app finishes launching. AppKit installs its own handlers before then, and Apple's guide gives
//! that moment for replacing one.
//!
//!
//! It also makes Cerno the default app when the user asks for that in Settings (D-176).
//!
//! The crate is empty on other systems.
#![cfg(target_os = "macos")]

use std::path::PathBuf;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::NSApplicationWillFinishLaunchingNotification;
use objc2_core_foundation::CFString;
// See `make_default`.
#[allow(deprecated)]
use objc2_core_services::{
    LSRolesMask, LSSetDefaultRoleHandlerForContentType, kAEOpenDocuments, kCoreEventClass,
    keyDirectObject,
};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSDictionary, NSNotification,
    NSNotificationCenter, NSString, NSUserDefaults,
};

/// Calls `on_open` with the paths of each Open Documents event, in the order the system gives
/// them. They are folders and photos, and `open -a Cerno` sends other files too.
///
/// Call it on the main thread before the window's event loop starts, so that an event sent with
/// Cerno's launch reaches `on_open` too. On any other thread it does nothing.
pub fn listen(on_open: impl Fn(Vec<PathBuf>) + 'static) {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    // AppKit would otherwise send the command line's arguments as files to open too, though Cerno
    // reads its command line itself (D-77). Registered defaults aren't saved.
    let key = NSString::from_str("NSTreatUnknownArgumentsAsOpen");
    let no = NSString::from_str("NO");
    let defaults = NSDictionary::<NSString, AnyObject>::from_slices(&[&*key], &[no.as_ref()]);
    // SAFETY: the dictionary holds what the defaults hold, a string for each key.
    unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&defaults) };
    let opener = Opener::new(main, Box::new(on_open));
    let center = NSNotificationCenter::defaultCenter();
    // SAFETY: `opener` has the method that the selector names, and it takes the notification. The
    // name is AppKit's own constant. `opener` is never freed (below), so the center can always reach
    // it.
    unsafe {
        center.addObserver_selector_name_object(
            &opener,
            sel!(willFinishLaunching:),
            Some(NSApplicationWillFinishLaunchingNotification),
            None,
        );
    }
    // Neither the notification center nor the event manager keeps it alive, and both may call it
    // until Cerno quits.
    std::mem::forget(opener);
}

/// Makes the app with the identifier `bundle` the default viewer of each type in `types`. The error
/// is the system's code for the first type it refused.
///
/// `NSWorkspace` has a newer call, which needs macOS 12. Cerno runs on macOS 11.
#[allow(deprecated)]
pub fn make_default(bundle: &str, types: &[&str]) -> Result<(), i32> {
    let bundle = CFString::from_str(bundle);
    for name in types {
        let name = CFString::from_str(name);
        // SAFETY: both strings live until the call returns, and it keeps neither of them.
        let code =
            unsafe { LSSetDefaultRoleHandlerForContentType(&name, LSRolesMask::Viewer, &bundle) };
        if code != 0 {
            return Err(code);
        }
    }
    Ok(())
}

/// What the handler calls with the paths of an event.
type OnOpen = Box<dyn Fn(Vec<PathBuf>)>;

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and `Opener` doesn't implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CernoOpener"]
    #[ivars = OnOpen]
    struct Opener;

    impl Opener {
        /// Puts the handler for Open Documents in place of AppKit's, once AppKit has installed its
        /// own.
        #[unsafe(method(willFinishLaunching:))]
        fn will_finish_launching(&self, _notification: &NSNotification) {
            let events = NSAppleEventManager::sharedAppleEventManager();
            let handler: &AnyObject = self.as_ref();
            // SAFETY: `self` has the method that the selector names, and it takes the event and the
            // reply that the event manager passes. It's never freed (see `listen`).
            unsafe {
                events.setEventHandler_andSelector_forEventClass_andEventID(
                    handler,
                    sel!(openDocuments:withReply:),
                    kCoreEventClass,
                    kAEOpenDocuments,
                );
            }
        }

        #[unsafe(method(openDocuments:withReply:))]
        fn open_documents(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            (self.ivars())(paths(event));
        }
    }
);

impl Opener {
    fn new(main: MainThreadMarker, on_open: OnOpen) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(on_open);
        // SAFETY: NSObject's `init` takes no arguments and gives back the object it was sent to.
        unsafe { msg_send![super(this), init] }
    }
}

/// The paths in an Open Documents event. Its direct object is a list of file URLs, or one URL.
fn paths(event: &NSAppleEventDescriptor) -> Vec<PathBuf> {
    let Some(items) = event.paramDescriptorForKeyword(keyDirectObject) else {
        return Vec::new();
    };
    let path = |item: Retained<NSAppleEventDescriptor>| item.fileURLValue()?.to_file_path();
    match items.numberOfItems() {
        // Not a list.
        ..1 => path(items).into_iter().collect(),
        count => (1..=count)
            .filter_map(|i| items.descriptorAtIndex(i))
            .filter_map(path)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    // See `make_default`.
    #[allow(deprecated)]
    use objc2_core_services::{
        AEReturnID, AETransactionID, kAnyTransactionID, kAutoGenerateReturnID,
    };
    use objc2_foundation::NSURL;

    use super::*;

    /// An Open Documents event as the Finder sends it, with `direct` as its direct object.
    fn event(direct: &NSAppleEventDescriptor) -> Retained<NSAppleEventDescriptor> {
        let event =
            NSAppleEventDescriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
                kCoreEventClass,
                kAEOpenDocuments,
                None,
                kAutoGenerateReturnID as AEReturnID,
                kAnyTransactionID as AETransactionID,
            );
        event.setParamDescriptor_forKeyword(direct, keyDirectObject);
        event
    }

    fn file(path: &str) -> Retained<NSAppleEventDescriptor> {
        NSAppleEventDescriptor::descriptorWithFileURL(&NSURL::from_file_path(path).unwrap())
    }

    #[test]
    fn an_event_gives_its_paths_in_order() {
        let list = NSAppleEventDescriptor::listDescriptor();
        // 0 puts each at the end.
        list.insertDescriptor_atIndex(&file("/Users/me/Wedding 2026-06"), 0);
        list.insertDescriptor_atIndex(&file("/Users/me/a.jpg"), 0);
        let both = [
            PathBuf::from("/Users/me/Wedding 2026-06"),
            PathBuf::from("/Users/me/a.jpg"),
        ];
        assert_eq!(paths(&event(&list)), both);
        // One folder may come without a list round it.
        let one = file("/Users/me/Wedding 2026-06");
        assert_eq!(paths(&event(&one)), both[..1]);
        // An empty list opens nothing.
        let empty = NSAppleEventDescriptor::listDescriptor();
        assert!(paths(&event(&empty)).is_empty());
    }
}
