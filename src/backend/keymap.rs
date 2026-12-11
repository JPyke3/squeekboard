/*! Keymap helpers for the uinput backend.
 *
 * The uinput backend cannot ask a compositor to interpret a custom keymap, so
 * it has to emit real evdev key codes plus the modifiers needed to produce the
 * desired key symbol. `LiveKeymap` is a one-time reverse map of the active
 * system keymap from key symbol to `(evdev key code, modifier mask)`.
 */

use std::collections::HashMap;
use std::ffi::CStr;

use xkbcommon::xkb;

/// XKB modifier mask bits. Only the bits emitted around a key are set.
pub const SHIFT: u8 = 0x01;
pub const CONTROL: u8 = 0x04;
pub const MOD1: u8 = 0x08;
pub const MOD4: u8 = 0x40;
pub const MOD5: u8 = 0x80;

/// Reverse map of the system keymap: key symbol -> (evdev key code, modifier mask).
pub struct LiveKeymap {
    map: HashMap<u32, (u16, u8)>,
}

impl LiveKeymap {
    /// Build the reverse map from the default (system) RMLVO keymap.
    pub fn new(context: &xkb::Context) -> Option<Self> {
        let keymap = xkb::Keymap::new_from_names(
            context,
            "",
            "",
            "",
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )?;

        let min = keymap.min_keycode().raw();
        let max = keymap.max_keycode().raw();
        let mut map = HashMap::new();

        // Level 0 is base, level 1 Shift, level 2 AltGr/Mod5,
        // level 3 Shift+AltGr. This covers the layouts used for programming.
        let masks = [0u8, SHIFT, MOD5, SHIFT | MOD5];

        for code in min..=max {
            let evdev = code as i32 - 8;
            if !(1..=248).contains(&evdev) {
                continue;
            }

            let keycode = xkb::Keycode::new(code);
            let levels = keymap.num_levels_for_key(keycode, 0).min(masks.len() as u32);
            for level in 0..levels {
                let syms = keymap.key_get_syms_by_level(keycode, 0, level);
                let Some(&sym) = syms.first() else { continue };
                if sym.raw() == xkb::keysyms::KEY_NoSymbol {
                    continue;
                }
                // Lower levels win when a symbol appears more than once.
                map.entry(sym.raw())
                    .or_insert((evdev as u16, masks[level as usize]));
            }
        }

        Some(Self { map })
    }

    pub fn lookup(&self, keysym: u32) -> Option<(u16, u8)> {
        self.map.get(&keysym).copied()
    }
}

/// Resolve xkb key codes to the key symbol on their level 1,
/// for a squeekboard keymap string.
pub fn keycode_syms(
    context: &xkb::Context,
    keymap_str: &CStr,
) -> Option<HashMap<u32, u32>> {
    let text = keymap_str.to_string_lossy().into_owned();
    let keymap = xkb::Keymap::new_from_string(
        context,
        text,
        xkb::KEYMAP_FORMAT_TEXT_V1,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )?;
    let state = xkb::State::new(&keymap);

    let mut map = HashMap::new();
    for code in keymap.min_keycode().raw()..=keymap.max_keycode().raw() {
        let sym = state.key_get_one_sym(xkb::Keycode::new(code));
        if sym.raw() != xkb::keysyms::KEY_NoSymbol {
            map.insert(code, sym.raw());
        }
    }
    Some(map)
}
