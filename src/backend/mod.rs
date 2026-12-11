/*! Key submission backends.
 *
 * A backend takes care of turning resolved key codes into real input.
 * The Wayland backend drives `zwp_virtual_keyboard_v1`, while the uinput
 * backend writes directly to a Linux `/dev/uinput` virtual keyboard.
 */

use std::ffi::{CStr, CString};
use std::sync::Arc;

use crate::action::Modifier;
use crate::keyboard::KeyCode;
use crate::vkeyboard;

pub mod keymap;
pub mod uinput;
pub mod wayland;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendKind {
    Wayland,
    Uinput,
}

impl BackendKind {
    pub fn from_u32(value: u32) -> Self {
        match value {
            1 => BackendKind::Uinput,
            _ => BackendKind::Wayland,
        }
    }
}

/// A compiled keymap shared between the submission layer and a backend.
///
/// The Wayland backend needs the serialized keymap as an fd, while the
/// uinput backend needs the keymap text to resolve key codes to key symbols.
#[derive(Clone)]
pub struct KeyMap {
    keymap_str: Arc<CString>,
    wayland_fd: Arc<vkeyboard::c::KeyMap>,
}

impl KeyMap {
    pub fn new(keymap_str: &CStr) -> Self {
        Self {
            keymap_str: Arc::new(keymap_str.to_owned()),
            wayland_fd: Arc::new(vkeyboard::c::KeyMap::from_cstr(keymap_str)),
        }
    }

    pub fn as_cstr(&self) -> &CStr {
        &self.keymap_str
    }

    pub fn wayland_fd(&self) -> &vkeyboard::c::KeyMap {
        &self.wayland_fd
    }
}

pub trait KeyBackend {
    /// Submit one or more key codes, applying any required latched modifiers.
    fn submit(&mut self, keys: &[KeyCode], latched: &[Modifier]);
    /// Release one or more previously submitted key codes.
    fn release(&mut self, keys: &[KeyCode]);
    /// Update the latched modifier state.
    fn set_latched(&mut self, latched: &[Modifier]);
    /// Install a fresh set of keymaps.
    fn use_keymap(&mut self, keymaps: &[KeyMap]);
}

pub fn new_backend(
    kind: BackendKind,
    vk: vkeyboard::c::ZwpVirtualKeyboardV1,
) -> Box<dyn KeyBackend> {
    match kind {
        BackendKind::Wayland => Box::new(wayland::WaylandBackend::new(vk)),
        BackendKind::Uinput => Box::new(uinput::UinputBackend::new()),
    }
}
