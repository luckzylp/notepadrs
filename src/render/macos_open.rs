//! macOS document-open handling for Finder's "Open With" menu.
//!
//! `CFBundleDocumentTypes` in `Info.plist` makes NotepadRS appear in Finder's
//! right-click "Open With" submenu, but the chosen files arrive as
//! `application:openURLs:` Apple events rather than command-line arguments.
//! Winit installs its own application delegate, so we attach the missing method to
//! that delegate class at runtime and forward the file paths through an event-loop
//! proxy (which also wakes the event loop when the app is already running).

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::sel;
use objc2_app_kit::NSApplication;
use objc2_foundation::{MainThreadMarker, NSArray, NSURL};
use std::cell::RefCell;
use std::path::PathBuf;
use winit::event_loop::EventLoopProxy;

thread_local! {
    static OPEN_FILE_PROXY: RefCell<Option<EventLoopProxy<Vec<PathBuf>>>> =
        const { RefCell::new(None) };
}

pub(super) fn install(proxy: EventLoopProxy<Vec<PathBuf>>) {
    OPEN_FILE_PROXY.with(|slot| *slot.borrow_mut() = Some(proxy));
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(delegate) = (unsafe { app.delegate() }) else {
        return;
    };
    let obj = unsafe { &*(Retained::as_ptr(&delegate) as *const AnyObject) };
    let class = obj.class();
    let sel = sel!(application:openURLs:);
    if class.instance_method(sel).is_some() {
        return;
    }
    // void application:(NSApplication *)app openURLs:(NSArray<NSURL *> *)urls
    let types = c"v@:@@";
    let imp: objc2::ffi::IMP = Some(unsafe {
        std::mem::transmute::<
            unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
            unsafe extern "C" fn(),
        >(application_open_urls)
    });
    unsafe {
        objc2::ffi::class_addMethod(
            class as *const _ as *mut objc2::ffi::objc_class,
            sel.as_ptr(),
            imp,
            types.as_ptr(),
        );
    }
}

unsafe extern "C" fn application_open_urls(
    _this: *mut AnyObject,
    _cmd: Sel,
    _application: *mut AnyObject,
    urls: *mut AnyObject,
) {
    let Some(urls) = (unsafe { (urls as *const NSArray<NSURL>).as_ref() }) else {
        return;
    };
    let paths: Vec<PathBuf> = urls
        .iter()
        .filter_map(|url| unsafe { url.path() })
        .map(|path| PathBuf::from(path.to_string()))
        .collect();
    if paths.is_empty() {
        return;
    }
    OPEN_FILE_PROXY.with(|slot| {
        if let Some(proxy) = slot.borrow().as_ref() {
            let _ = proxy.send_event(paths);
        }
    });
}
