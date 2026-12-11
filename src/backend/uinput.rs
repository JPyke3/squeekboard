/*! Linux uinput key submission backend.
 *
 * Creates a virtual keyboard on `/dev/uinput` and writes batched
 * `struct input_event` arrays with a single `SYN_REPORT` per submit.
 */

use std::collections::HashMap;

use xkbcommon::xkb;

use super::keymap::{self, LiveKeymap};
use super::{KeyBackend, KeyMap};
use crate::action::Modifier;
use crate::keyboard::KeyCode;
use crate::keycodes;

const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const SYN_REPORT: u16 = 0x00;

const BUS_VIRTUAL: u16 = 0x06;

const UI_SET_EVBIT: libc::c_ulong = 0x40045564;
const UI_SET_KEYBIT: libc::c_ulong = 0x40045565;
const UI_DEV_CREATE: libc::c_ulong = 0x5501;

pub struct UinputBackend {
    fd: Option<libc::c_int>,
    context: xkb::Context,
    live: Option<LiveKeymap>,
    /// Per keymap index: xkb key code -> key symbol.
    key_syms: Vec<HashMap<u32, u32>>,
}

fn key_event(code: u16, value: i32) -> libc::input_event {
    libc::input_event {
        time: libc::timeval { tv_sec: 0, tv_usec: 0 },
        type_: EV_KEY,
        code,
        value,
    }
}

fn syn_report() -> libc::input_event {
    libc::input_event {
        time: libc::timeval { tv_sec: 0, tv_usec: 0 },
        type_: EV_SYN,
        code: SYN_REPORT,
        value: 0,
    }
}

fn modifier_keycode(modifier: Modifier) -> u16 {
    match modifier {
        Modifier::Shift => keycodes::KEY_LEFTSHIFT as u16,
        Modifier::Control => keycodes::KEY_LEFTCTRL as u16,
        Modifier::Alt => keycodes::KEY_LEFTALT as u16,
        Modifier::Mod4 => keycodes::KEY_LEFTMETA as u16,
        Modifier::AltGr => keycodes::KEY_RIGHTALT as u16,
    }
}

fn mask_modifiers(mask: u8) -> Vec<Modifier> {
    let mut modifiers = Vec::new();
    if mask & keymap::SHIFT != 0 {
        modifiers.push(Modifier::Shift);
    }
    if mask & keymap::CONTROL != 0 {
        modifiers.push(Modifier::Control);
    }
    if mask & keymap::MOD1 != 0 {
        modifiers.push(Modifier::Alt);
    }
    if mask & keymap::MOD4 != 0 {
        modifiers.push(Modifier::Mod4);
    }
    if mask & keymap::MOD5 != 0 {
        modifiers.push(Modifier::AltGr);
    }
    modifiers
}

fn open_device() -> Option<libc::c_int> {
    for path in ["/dev/uinput\0", "/dev/input/uinput\0"] {
        let fd = unsafe {
            libc::open(
                path.as_ptr() as *const libc::c_char,
                libc::O_WRONLY | libc::O_NONBLOCK,
            )
        };
        if fd >= 0 {
            return Some(fd);
        }
    }
    None
}

fn create_device() -> Option<libc::c_int> {
    let fd = open_device()?;

    unsafe {
        libc::ioctl(fd, UI_SET_EVBIT, EV_KEY as libc::c_ulong);
        libc::ioctl(fd, UI_SET_EVBIT, EV_SYN as libc::c_ulong);
        // EV_KEY 1..248 covers every key code squeekboard can emit.
        for code in 1..=248u32 {
            libc::ioctl(fd, UI_SET_KEYBIT, code as libc::c_ulong);
        }

        let mut dev: libc::uinput_user_dev = std::mem::zeroed();
        let name = b"Squeekboard Virtual Keyboard";
        for (i, &byte) in name.iter().enumerate() {
            dev.name[i] = byte as libc::c_char;
        }
        dev.id.bustype = BUS_VIRTUAL;

        let written = libc::write(
            fd,
            &dev as *const libc::uinput_user_dev as *const libc::c_void,
            std::mem::size_of::<libc::uinput_user_dev>(),
        );
        if written < 0 {
            libc::close(fd);
            return None;
        }

        if libc::ioctl(fd, UI_DEV_CREATE) < 0 {
            libc::close(fd);
            return None;
        }
    }

    Some(fd)
}

impl UinputBackend {
    pub fn new() -> Self {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let live = LiveKeymap::new(&context);
        Self {
            fd: create_device(),
            context,
            live,
            key_syms: Vec::new(),
        }
    }

    fn resolve(&self, key: &KeyCode) -> Option<(u16, u8)> {
        let sym = self.key_syms.get(key.keymap_idx)?.get(&key.code).copied()?;
        self.live.as_ref()?.lookup(sym)
    }

    fn write_events(&self, events: &[libc::input_event]) {
        let Some(fd) = self.fd else { return };
        if events.is_empty() {
            return;
        }
        let bytes = unsafe {
            std::slice::from_raw_parts(
                events.as_ptr() as *const u8,
                std::mem::size_of_val(events),
            )
        };
        unsafe {
            libc::write(fd, bytes.as_ptr() as *const libc::c_void, bytes.len());
        }
    }
}

impl Drop for UinputBackend {
    fn drop(&mut self) {
        if let Some(fd) = self.fd {
            unsafe { libc::close(fd) };
        }
    }
}

impl KeyBackend for UinputBackend {
    fn submit(&mut self, keys: &[KeyCode], latched: &[Modifier]) {
        if self.fd.is_none() {
            return;
        }

        let mut modifiers: Vec<Modifier> = latched.to_vec();
        for key in keys {
            if let Some((_, mask)) = self.resolve(key) {
                for modifier in mask_modifiers(mask) {
                    if !modifiers.contains(&modifier) {
                        modifiers.push(modifier);
                    }
                }
            }
        }
        modifiers.sort_by_key(|modifier| modifier_keycode(*modifier));

        let mut events: Vec<libc::input_event> = Vec::new();
        for modifier in &modifiers {
            events.push(key_event(modifier_keycode(*modifier), 1));
        }
        for key in keys {
            // Fall back to the evdev code embedded in squeekboard key codes
            // when the symbol is absent from the live system keymap.
            let (code, _) = self
                .resolve(key)
                .unwrap_or(((key.code.saturating_sub(8)) as u16, 0));
            events.push(key_event(code, 1));
            events.push(key_event(code, 0));
        }
        for modifier in modifiers.iter().rev() {
            events.push(key_event(modifier_keycode(*modifier), 0));
        }
        events.push(syn_report());

        self.write_events(&events);
    }

    fn release(&mut self, _keys: &[KeyCode]) {
        // submit() emits press+release in one batch, so a matching release
        // has no separate work to do.
    }

    fn set_latched(&mut self, _latched: &[Modifier]) {
        // Latched modifiers are applied transiently inside submit().
    }

    fn use_keymap(&mut self, keymaps: &[KeyMap]) {
        self.key_syms = keymaps
            .iter()
            .map(|keymap| keymap::keycode_syms(&self.context, keymap.as_cstr()))
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default();
    }
}
