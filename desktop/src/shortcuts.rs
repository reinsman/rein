use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags as Flags};
use std::{collections::HashMap, ptr::NonNull, sync::Mutex};
use tauri::{Manager, State, WebviewWindow};

const COMMANDS: [&str; 9] = [
    "search",
    "sidebar",
    "back",
    "forward",
    "settings",
    "shortcuts",
    "requirement",
    "spec",
    "focus",
];

#[derive(Default)]
pub struct Bindings(Mutex<HashMap<String, &'static str>>);

#[tauri::command]
pub fn sync_shortcuts(state: State<Bindings>, bindings: HashMap<String, String>) {
    let mut next = HashMap::new();
    for id in COMMANDS {
        if let Some(value) = bindings.get(id).filter(|v| v.starts_with("Mod+")) {
            next.insert(value.to_ascii_uppercase(), id);
        }
    }
    *state.0.lock().unwrap() = next;
}

fn chord(key: &str, flags: Flags) -> Option<String> {
    if !flags.contains(Flags::Command) || flags.intersects(Flags::Control | Flags::Function) {
        return None;
    }
    let key = key.to_ascii_uppercase();
    if key.len() != 1 || !"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789/\\,.;[]-=".contains(&key) {
        return None;
    }
    let mut value = String::from("MOD+");
    if flags.contains(Flags::Option) {
        value.push_str("ALT+");
    }
    if flags.contains(Flags::Shift) {
        value.push_str("SHIFT+");
    } else if !flags.contains(Flags::Option) && "ACVXYZQWRTNHMP".contains(&key) {
        return None;
    }
    value.push_str(&key);
    Some(value)
}

// A local monitor runs before WKWebView and AppKit menu equivalents. Consume only
// matched events so the page never receives both a native action and a keydown.
pub fn install(window: &WebviewWindow) -> anyhow::Result<()> {
    let main = MainThreadMarker::new().ok_or_else(|| anyhow::anyhow!("Not on main thread"))?;
    let target = window.ns_window()?;
    let window = window.clone();
    let handler = RcBlock::new(move |raw: NonNull<NSEvent>| {
        // SAFETY: AppKit supplies a live key-down event for the duration of the callback.
        let event = unsafe { raw.as_ref() };
        let flags = event.modifierFlags();
        if !flags.contains(Flags::Command)
            || !event
                .window(main)
                .is_some_and(|w| std::ptr::eq(&*w as *const _ as *const std::ffi::c_void, target))
        {
            return raw.as_ptr();
        }
        let Some(key) = event.charactersIgnoringModifiers() else {
            return raw.as_ptr();
        };
        let key = key.to_string();
        let Some(value) = chord(&key, flags) else {
            return raw.as_ptr();
        };
        let id = window
            .state::<Bindings>()
            .0
            .lock()
            .unwrap()
            .get(&value)
            .copied();
        let Some(id) = id else { return raw.as_ptr() };
        if event.isARepeat()
            || window
                .eval(format!(
                    "window.dispatchEvent(new CustomEvent('rein:shortcut', {{detail:'{id}'}}))"
                ))
                .is_ok()
        {
            std::ptr::null_mut()
        } else {
            raw.as_ptr()
        }
    });
    // SAFETY: the block returns only the supplied event or null. AppKit copies
    // the block and keeps this one application-local monitor until process exit.
    unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler)
    }
    .ok_or_else(|| anyhow::anyhow!("Cannot register workspace shortcuts"))?;
    Ok(())
}

#[test]
fn command_chords_ignore_case_but_require_the_right_modifiers() {
    let cmd = Flags::Command;
    for key in ["k", "\\", "[", "]", ",", "/", "l"] {
        assert_eq!(
            chord(key, cmd),
            Some(format!("MOD+{}", key.to_ascii_uppercase()))
        );
    }
    for key in ["c", "C", "s", "S"] {
        let expected = Some(format!("MOD+SHIFT+{}", key.to_ascii_uppercase()));
        assert_eq!(chord(key, cmd | Flags::Shift), expected);
        assert_eq!(chord(key, cmd | Flags::Shift | Flags::CapsLock), expected);
        assert_ne!(chord(key, cmd), expected);
    }
    assert_eq!(chord("c", cmd), None);
    assert_eq!(chord("K", Flags::Shift), None);
    assert_eq!(chord("K", cmd | Flags::Control), None);
}
