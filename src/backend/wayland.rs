/*! Wayland `zwp_virtual_keyboard_v1` submission backend. */

use super::{KeyBackend, KeyMap};
use crate::action::Modifier;
use crate::keyboard::{KeyCode, Modifiers, PressType};
use crate::submission::Timestamp;
use crate::vkeyboard::{self, VirtualKeyboard};

pub struct WaylandBackend {
    virtual_keyboard: VirtualKeyboard,
    keymaps: Vec<KeyMap>,
    keymap_idx: Option<usize>,
    latched: Vec<Modifier>,
    /// Single-key presses that have not been released yet.
    pressed: Vec<KeyCode>,
}

fn mods_bits(latched: &[Modifier]) -> Modifiers {
    latched.iter().fold(Modifiers::empty(), |bits, modifier| {
        bits | match modifier {
            Modifier::Shift => Modifiers::SHIFT,
            Modifier::Control => Modifiers::CONTROL,
            Modifier::Alt => Modifiers::MOD1,
            Modifier::Mod4 => Modifiers::MOD4,
            Modifier::AltGr => Modifiers::MOD5,
        }
    })
}

impl WaylandBackend {
    pub fn new(vk: vkeyboard::c::ZwpVirtualKeyboardV1) -> Self {
        Self {
            virtual_keyboard: VirtualKeyboard(vk),
            keymaps: Vec::new(),
            keymap_idx: None,
            latched: Vec::new(),
            pressed: Vec::new(),
        }
    }

    fn key(&self, code: u32, press: PressType) {
        self.virtual_keyboard
            .switch(code, press, Timestamp(0));
    }

    /// Select a keymap, releasing pressed keys and clearing modifiers first,
    /// then restore the latched modifiers on the new keymap.
    fn select_keymap(&mut self, idx: usize) {
        if self.keymap_idx == Some(idx) {
            return;
        }
        self.keymap_idx = Some(idx);

        if !self.latched.is_empty() {
            self.virtual_keyboard
                .set_modifiers_state(Modifiers::empty());
        }
        for key in &self.pressed {
            self.key(key.code, PressType::Released);
        }
        self.pressed.clear();

        if let Some(keymap) = self.keymaps.get(idx) {
            self.virtual_keyboard.update_keymap(keymap.wayland_fd());
        }
        self.virtual_keyboard
            .set_modifiers_state(mods_bits(&self.latched));
    }
}

impl KeyBackend for WaylandBackend {
    fn submit(&mut self, keys: &[KeyCode], latched: &[Modifier]) {
        self.latched = latched.to_vec();
        self.virtual_keyboard
            .set_modifiers_state(mods_bits(latched));

        let count = keys.len();
        for key in keys {
            self.select_keymap(key.keymap_idx);
            match count {
                1 => {
                    self.key(key.code, PressType::Pressed);
                    self.pressed.push(key.clone());
                },
                _ => {
                    self.key(key.code, PressType::Pressed);
                    self.key(key.code, PressType::Released);
                },
            }
        }
    }

    fn release(&mut self, keys: &[KeyCode]) {
        let count = keys.len();
        for key in keys {
            self.select_keymap(key.keymap_idx);
            match count {
                1 => {
                    self.key(key.code, PressType::Released);
                    self.pressed.retain(|pressed| pressed.code != key.code);
                },
                _ => {},
            }
        }
    }

    fn set_latched(&mut self, latched: &[Modifier]) {
        self.latched = latched.to_vec();
        self.virtual_keyboard
            .set_modifiers_state(mods_bits(latched));
    }

    fn use_keymap(&mut self, keymaps: &[KeyMap]) {
        self.keymaps = keymaps.to_vec();
        self.keymap_idx = None;
        self.pressed.clear();
        if !self.keymaps.is_empty() {
            self.select_keymap(0);
        }
    }
}
