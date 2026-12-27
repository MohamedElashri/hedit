//! Keep the Cocoa application menu's Quit action on the regular close path.
use objc2::{sel, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSView};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub fn route_quit_through_window(cc: &eframe::CreationContext<'_>) {
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let Ok(handle) = cc.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    // SAFETY: The borrowed AppKit handle keeps the NSView live. eframe calls
    // its app creator on the main thread after creating the native window.
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    let app = NSApplication::sharedApplication(main_thread);
    let Some((window, menu)) = view.window().zip(
        app.mainMenu()
            .and_then(|menu| menu.itemAtIndex(0))
            .and_then(|item| item.submenu()),
    ) else {
        return;
    };
    for item in menu.itemArray().iter() {
        if item.action() == Some(sel!(terminate:)) {
            // performClose asks Winit for CloseRequested, giving the editor
            // time to finish its checkpoint. The window outlives this menu
            // action and implements the one-argument selector.
            unsafe {
                item.setTarget(Some(&window));
                item.setAction(Some(sel!(performClose:)));
            }
        }
    }
}
