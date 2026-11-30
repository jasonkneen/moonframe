//! The app in front, through AppKit, Accessibility and a posted ⌘C.

#![allow(
    unsafe_code,
    reason = "Accessibility and CoreFoundation calls the bindings mark unsafe; each says why it is sound"
)]

use {
    super::{Copied, telling, vouched},
    moonframe_core::{FrontApp, FrontSelection},
    objc2::{
        msg_send,
        rc::Retained,
        runtime::{AnyObject, ProtocolObject},
    },
    objc2_app_kit::{
        NSPasteboard, NSPasteboardItem, NSPasteboardTypeHTML, NSPasteboardTypeRTF,
        NSPasteboardTypeString, NSPasteboardWriting, NSWorkspace,
    },
    objc2_application_services::{
        AXError, AXIsProcessTrusted, AXIsProcessTrustedWithOptions, AXUIElement,
        kAXTrustedCheckOptionPrompt,
    },
    objc2_core_foundation::{
        CFArray, CFBoolean, CFDictionary, CFRetained, CFString, CFType, CFURL, Type as _,
    },
    objc2_core_graphics::{CGEvent, CGEventFlags},
    objc2_foundation::{NSArray, NSData, NSDictionary, NSString},
    std::{
        collections::VecDeque,
        ptr::{self, NonNull},
        thread,
        time::{Duration, Instant},
    },
};

/// The virtual key of C, which ⌘C is.
const KEY_C: u16 = 8;
/// How long an app has to copy once asked.
const COPY_WAIT: Duration = Duration::from_millis(600);
/// The most Accessibility elements looked through for a page's address.
const MAX_ELEMENTS: usize = 2000;

pub(super) fn trusted(prompt: bool) -> bool {
    // SAFETY: Accessibility's own key, read once.
    let key: &CFString = unsafe { kAXTrustedCheckOptionPrompt };
    let options =
        CFDictionary::<CFString, CFBoolean>::from_slices(&[key], &[CFBoolean::new(prompt)]);
    // SAFETY: a dictionary of the option Accessibility documents.
    unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) }
}

pub(super) fn read() -> Result<FrontSelection, String> {
    // SAFETY: a plain query.
    if !unsafe { AXIsProcessTrusted() } {
        return Err(
            "this app may not read other apps: turn it on in System Settings, \
                    Privacy & Security, Accessibility (app:accessibility asks)"
                .into(),
        );
    }
    let front = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .ok_or("no app is in front")?;
    let pid = front.processIdentifier();
    let still_in_front = || {
        if front_pid() == Some(pid) {
            Ok(())
        } else {
            Err("another app came in front while its selection was read".to_owned())
        }
    };
    if u32::try_from(pid).is_ok_and(|pid| pid == std::process::id()) {
        return Err("this app is in front: its own selection is app:text's".into());
    }
    let app = FrontApp {
        name: front
            .localizedName()
            .map(|name| name.to_string())
            .unwrap_or_default(),
        bundle: front.bundleIdentifier().map(|bundle| bundle.to_string()),
        pid: pid.into(),
    };
    // SAFETY: the element of a running app's pid.
    let element = unsafe { AXUIElement::new_application(pid) };
    let window = attribute(&element, "AXFocusedWindow").and_then(element_of);
    let title = window.as_deref().and_then(|window| text(window, "AXTitle"));
    let url = window.as_deref().and_then(address);
    // Chromium and Electron apps tell their selection only to a reader that
    // asks for it; the others say no.
    // SAFETY: an attribute set on the element of a running app's pid.
    let _ = unsafe {
        element.set_attribute_value(
            &CFString::from_static_str("AXManualAccessibility"),
            CFBoolean::new(true),
        )
    };
    // What Accessibility says is selected, when the app tells: the copy must
    // hold it, and it stands in for a copy that does not come.
    let selected_now = || {
        attribute(&element, "AXFocusedUIElement")
            .and_then(element_of)
            .and_then(|focused| text(&focused, "AXSelectedText"))
            .filter(|selected| !selected.trim().is_empty())
    };
    let copied = copy(pid, app.bundle.as_deref(), selected_now(), &selected_now)?;
    // What was read must be the app named, not one the user switched to.
    still_in_front()?;
    let (copied, via) = match copied {
        Some(copied) if !copied.is_empty() => (copied, Some("copy")),
        _ => {
            let selected = selected_now();
            let via = selected.as_ref().map(|_| "accessibility");
            (
                Copied {
                    text: selected,
                    ..Copied::default()
                },
                via,
            )
        },
    };
    Ok(FrontSelection {
        app,
        title,
        url,
        text: copied.text,
        html: copied.html,
        rtf: copied.rtf,
        via,
    })
}

/// The pid of the app in front.
fn front_pid() -> Option<i32> {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|front| front.processIdentifier())
}

/// Asks the app `pid` to copy (⌘C, sent to it alone), reads what it put on
/// the pasteboard, and puts back what was there. `None` when it copied
/// nothing in time, or what came is not its copy, which is left as it is:
/// more than one write, one marked secret or passing (a password
/// manager's), one marked as another app's (`org.nspasteboard.source`), or
/// one nothing vouches for as the app's (see [`vouched`]: macOS names no
/// pasteboard's writer). Only another app's marked write is left in place:
/// after any other the clipboard is put back.
fn copy(
    pid: i32,
    bundle: Option<&str>,
    before: Option<String>,
    now: &dyn Fn() -> Option<String>,
) -> Result<Option<Copied>, String> {
    let pasteboard = NSPasteboard::generalPasteboard();
    let saved = save(&pasteboard);
    let before_count = pasteboard.changeCount();
    press_copy(pid)?;
    let started = Instant::now();
    while pasteboard.changeCount() == before_count && started.elapsed() < COPY_WAIT {
        thread::sleep(Duration::from_millis(20));
    }
    // A copy is one write: a second is someone else's, and theirs to keep.
    let source = pasteboard
        .stringForType(&NSString::from_str("org.nspasteboard.source"))
        .map(|source| source.to_string());
    if pasteboard.changeCount() != before_count + 1
        || marked(&pasteboard)
        || source
            .as_deref()
            .is_some_and(|source| bundle.is_some_and(|bundle| bundle != source))
    {
        return Ok(None);
    }
    // SAFETY: AppKit's own pasteboard type names.
    let (string, html, rtf) = unsafe {
        (
            NSPasteboardTypeString,
            NSPasteboardTypeHTML,
            NSPasteboardTypeRTF,
        )
    };
    let copied = Copied {
        text: pasteboard
            .stringForType(string)
            .map(|text| text.to_string()),
        html: pasteboard
            .stringForType(html)
            .map(|html| html.to_string())
            .or_else(|| web_archive(&pasteboard)),
        rtf: pasteboard
            .dataForType(rtf)
            .map(|rtf| String::from_utf8_lossy(&rtf.to_vec()).into_owned()),
    };
    let own_mark = source.is_some() && source.as_deref() == bundle;
    // May ask Accessibility again, which takes a moment.
    let ours = vouched(copied.text.as_deref(), own_mark, before.as_deref(), now);
    // Another write while it was read or vouched for: what was read may be
    // a mix, and the newer write is someone else's to keep. Checked last,
    // right before the clipboard is put back.
    if pasteboard.changeCount() != before_count + 1 {
        return Ok(None);
    }
    restore(&pasteboard, saved);
    Ok(ours.then_some(copied))
}

/// Whether what is on the pasteboard says it is secret, passing or made
/// by a tool (nspasteboard.org's markers): never read, never replaced.
fn marked(pasteboard: &NSPasteboard) -> bool {
    pasteboard.types().is_some_and(|types| {
        types.iter().any(|kind| {
            matches!(
                kind.to_string().as_str(),
                "org.nspasteboard.ConcealedType"
                    | "org.nspasteboard.TransientType"
                    | "org.nspasteboard.AutoGeneratedType"
                    | "com.agilebits.onepassword"
            )
        })
    })
}

/// ⌘C, down and up, to the app `pid` alone: one the user switches to
/// meanwhile is not asked.
fn press_copy(pid: i32) -> Result<(), String> {
    for down in [true, false] {
        let event =
            CGEvent::new_keyboard_event(None, KEY_C, down).ok_or("cannot make the key press")?;
        // Only ⌘: not the modifiers of a shortcut still held.
        CGEvent::set_flags(Some(&event), CGEventFlags::MaskCommand);
        CGEvent::post_to_pid(pid, Some(&event));
    }
    Ok(())
}

/// Every item on the pasteboard, each type's data.
type Saved = Vec<Vec<(Retained<NSString>, Retained<NSData>)>>;

fn save(pasteboard: &NSPasteboard) -> Saved {
    pasteboard
        .pasteboardItems()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item.types()
                        .iter()
                        .filter_map(|kind| Some((kind.clone(), item.dataForType(&kind)?)))
                        .collect()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Puts `saved` back as the pasteboard's items.
fn restore(pasteboard: &NSPasteboard, saved: Saved) {
    pasteboard.clearContents();
    if saved.is_empty() {
        return;
    }
    let items: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = saved
        .into_iter()
        .map(|types| {
            let item = NSPasteboardItem::new();
            for (kind, data) in types {
                item.setData_forType(&data, &kind);
            }
            ProtocolObject::from_retained(item)
        })
        .collect();
    pasteboard.writeObjects(&NSArray::from_retained_slice(&items));
}

/// The HTML in a Safari web archive on the pasteboard, if there is one.
fn web_archive(pasteboard: &NSPasteboard) -> Option<String> {
    let data = pasteboard.dataForType(&NSString::from_str("com.apple.webarchive"))?;
    // SAFETY: plist reading of data the pasteboard gave, then messages to
    // the objects it holds, each checked for its class first.
    unsafe {
        let plist: Option<Retained<AnyObject>> = msg_send![
            objc2::class!(NSPropertyListSerialization),
            propertyListWithData: &*data,
            options: 0usize,
            format: ptr::null_mut::<usize>(),
            error: ptr::null_mut::<*mut AnyObject>()
        ];
        let plist = plist?;
        let main = value(&plist, "WebMainResource")?;
        let html = value(&main, "WebResourceData")?;
        let is_data: bool = msg_send![&*html, isKindOfClass: objc2::class!(NSData)];
        if !is_data {
            return None;
        }
        let html: &NSData = &*(Retained::as_ptr(&html).cast::<NSData>());
        Some(String::from_utf8_lossy(&html.to_vec()).into_owned())
    }
}

/// `object[key]`, when `object` is a dictionary.
///
/// # Safety
///
/// `object` must be a live Objective-C object.
unsafe fn value(object: &AnyObject, key: &str) -> Option<Retained<AnyObject>> {
    // SAFETY: the class is checked before the message only a dictionary takes.
    unsafe {
        let is_dictionary: bool = msg_send![object, isKindOfClass: objc2::class!(NSDictionary)];
        if !is_dictionary {
            return None;
        }
        let dictionary: &NSDictionary<NSString, AnyObject> =
            &*ptr::from_ref(object).cast::<NSDictionary<NSString, AnyObject>>();
        dictionary.objectForKey(&NSString::from_str(key))
    }
}

/// An element's attribute, if it has one.
fn attribute(element: &AXUIElement, name: &'static str) -> Option<CFRetained<CFType>> {
    let name = CFString::from_static_str(name);
    let mut value: *const CFType = ptr::null();
    // SAFETY: a valid out-pointer; a value given back is retained, ours to
    // release.
    let error = unsafe { element.copy_attribute_value(&name, NonNull::from(&mut value)) };
    if error != AXError::Success {
        return None;
    }
    NonNull::new(value.cast_mut()).map(|value| unsafe { CFRetained::from_raw(value) })
}

fn element_of(value: CFRetained<CFType>) -> Option<CFRetained<AXUIElement>> {
    value.downcast::<AXUIElement>().ok()
}

fn text(element: &AXUIElement, name: &'static str) -> Option<String> {
    attribute(element, name)?
        .downcast::<CFString>()
        .ok()
        .map(|text| text.to_string())
        .filter(|text| !text.is_empty())
}

/// The window's document or page address: the window's `AXDocument`, else
/// the `AXURL` of the web area inside it (Safari, Chrome).
fn address(window: &AXUIElement) -> Option<String> {
    if let Some(document) = text(window, "AXDocument").filter(|url| telling(url)) {
        return Some(document);
    }
    let mut queue = VecDeque::from([window.retain()]);
    let mut seen = 0;
    while let Some(element) = queue.pop_front() {
        seen += 1;
        if seen > MAX_ELEMENTS {
            return None;
        }
        if text(&element, "AXRole").as_deref() == Some("AXWebArea") {
            return attribute(&element, "AXURL")
                .and_then(|url| url.downcast::<CFURL>().ok())
                .map(|url| url.string().to_string())
                .filter(|url| telling(url));
        }
        if let Some(children) = attribute(&element, "AXChildren")
            .and_then(|children| children.downcast::<CFArray>().ok())
        {
            let children: &CFArray<CFType> =
                // SAFETY: an array of Accessibility elements, each a CFType.
                unsafe { children.cast_unchecked() };
            queue.extend(children.iter().filter_map(element_of));
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use {super::*, objc2_foundation::NSMutableDictionary};

    /// A pasteboard of its own, never the user's.
    fn private() -> Retained<NSPasteboard> {
        NSPasteboard::pasteboardWithUniqueName()
    }

    fn put(pasteboard: &NSPasteboard, items: &[&[(&str, &str)]]) {
        pasteboard.clearContents();
        let saved = items
            .iter()
            .map(|types| {
                types
                    .iter()
                    .map(|(kind, data)| {
                        (
                            NSString::from_str(kind),
                            NSData::with_bytes(data.as_bytes()),
                        )
                    })
                    .collect()
            })
            .collect();
        restore(pasteboard, saved);
    }

    fn read_back(pasteboard: &NSPasteboard) -> Vec<Vec<(String, String)>> {
        save(pasteboard)
            .into_iter()
            .map(|types| {
                let mut types: Vec<(String, String)> = types
                    .into_iter()
                    .map(|(kind, data)| {
                        (
                            kind.to_string(),
                            String::from_utf8_lossy(&data.to_vec()).into_owned(),
                        )
                    })
                    .collect();
                types.sort();
                types
            })
            .collect()
    }

    #[test]
    fn the_pasteboard_is_put_back_item_by_item_and_type_by_type() {
        let pasteboard = private();
        put(&pasteboard, &[
            &[
                ("public.utf8-plain-text", "first"),
                ("public.html", "<b>first</b>"),
            ],
            &[("public.utf8-plain-text", "second")],
        ]);
        let saved = save(&pasteboard);
        put(&pasteboard, &[&[("public.utf8-plain-text", "copied")]]);
        restore(&pasteboard, saved);
        assert_eq!(read_back(&pasteboard), [
            vec![
                ("public.html".to_owned(), "<b>first</b>".to_owned()),
                ("public.utf8-plain-text".to_owned(), "first".to_owned()),
            ],
            vec![("public.utf8-plain-text".to_owned(), "second".to_owned())],
        ]);
        // Empty before: empty after.
        restore(&pasteboard, Vec::new());
        assert!(read_back(&pasteboard).is_empty());
    }

    #[test]
    fn a_password_managers_write_is_never_taken_for_a_copy() {
        let pasteboard = private();
        put(&pasteboard, &[&[("public.utf8-plain-text", "words")]]);
        assert!(!marked(&pasteboard));
        put(&pasteboard, &[&[
            ("public.utf8-plain-text", "hunter2"),
            ("org.nspasteboard.ConcealedType", ""),
        ]]);
        assert!(marked(&pasteboard));
    }

    #[test]
    fn a_web_archives_html_is_read() {
        let main = NSMutableDictionary::<NSString, AnyObject>::new();
        let html = NSData::with_bytes(b"<p>Acme <b>briefing</b></p>");
        // SAFETY: plain property-list values.
        let archive = unsafe {
            main.setObject_forKey(
                &html,
                ProtocolObject::from_ref(&*NSString::from_str("WebResourceData")),
            );
            let archive = NSMutableDictionary::<NSString, AnyObject>::new();
            archive.setObject_forKey(
                &main,
                ProtocolObject::from_ref(&*NSString::from_str("WebMainResource")),
            );
            let data: Option<Retained<NSData>> = msg_send![
                objc2::class!(NSPropertyListSerialization),
                dataWithPropertyList: &*archive,
                format: 200usize,
                options: 0usize,
                error: ptr::null_mut::<*mut AnyObject>()
            ];
            data.unwrap()
        };
        let pasteboard = private();
        pasteboard.clearContents();
        let item = NSPasteboardItem::new();
        item.setData_forType(&archive, &NSString::from_str("com.apple.webarchive"));
        pasteboard.writeObjects(&NSArray::from_retained_slice(&[
            ProtocolObject::from_retained(item),
        ]));
        assert_eq!(
            web_archive(&pasteboard).as_deref(),
            Some("<p>Acme <b>briefing</b></p>")
        );
    }
}
