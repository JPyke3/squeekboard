/*! Managing the state of text input in the application.
 * 
 * This is a library module.
 * 
 * It needs to combine text-input and virtual-keyboard protocols
 * to achieve a consistent view of the text-input state,
 * and to submit exactly what the user wanted.
 * 
 * It must also not get tripped up by sudden disappearances of interfaces.
 * 
 * The virtual-keyboard interface is always present.
 * 
 * The text-input interface may not be presented,
 * and, for simplicity, no further attempt to claim it is made.
 * 
 * The text-input interface may be enabled and disabled at arbitrary times,
 * and those events SHOULD NOT cause any lost events.
 * */

use std::collections::HashSet;
use std::ffi::CString;

use crate::vkeyboard::c::ZwpVirtualKeyboardV1;
use crate::action::Modifier;
use crate::backend;
use crate::backend::{BackendKind, KeyBackend, KeyMap};
use crate::imservice;
use crate::imservice::IMService;
use crate::keyboard::{ KeyCode, KeyStateId };
use crate::layout;
use crate::util::vec_remove;

// traits
use std::iter::FromIterator;

/// Gathers stuff defined in C or called by C
pub mod c {
    use super::*;

    use crate::util::c::Wrapped;

    pub type Submission = Wrapped<super::Submission>;
    

    #[no_mangle]
    pub extern "C"
    fn submission_use_layout(
        submission: Submission,
        layout: *const layout::Layout,
        time: u32,
    ) {
        let submission = submission.clone_ref();
        let mut submission = submission.borrow_mut();
        let layout = unsafe { &*layout };
        submission.use_layout(&layout.shape, Timestamp(time));
    }

    #[no_mangle]
    pub extern "C"
    fn submission_hint_available(submission: Submission) -> u8 {
        let submission = submission.clone_ref();
        let submission = submission.borrow();
        let active = submission.imservice.as_ref()
            .map(|imservice| imservice.is_active());
        (Some(true) == active) as u8
    }
}

#[derive(Clone, Copy)]
pub struct Timestamp(pub u32);

#[derive(Clone)]
enum SubmittedAction {
    /// A collection of keycodes that were pressed
    VirtualKeyboard(Vec<KeyCode>),
    IMService,
}

pub struct Submission {
    imservice: Option<Box<IMService>>,
    backend: Box<dyn KeyBackend>,
    modifiers_active: Vec<(KeyStateId, Modifier)>,
    pressed: Vec<(KeyStateId, SubmittedAction)>,
}

pub enum SubmitData<'a> {
    Text(&'a CString),
    Erase,
    Keycodes,
}

impl Submission {
    pub fn new(
        kind: BackendKind,
        vk: ZwpVirtualKeyboardV1,
        imservice: Option<Box<IMService>>,
    ) -> Self {
        Submission {
            imservice,
            backend: backend::new_backend(kind, vk),
            modifiers_active: Vec::new(),
            pressed: Vec::new(),
        }
    }

    /// Sends a submit text event if possible;
    /// otherwise sends key press and makes a note of it
    pub fn handle_press(
        &mut self,
        key_id: KeyStateId,
        data: SubmitData,
        keycodes: &Vec<KeyCode>,
        _time: Timestamp,
    ) {
        let mods_are_on = !self.modifiers_active.is_empty();
        let is_submit = matches!(data, SubmitData::Text(_) | SubmitData::Keycodes);

        let was_committed_as_text = match (&mut self.imservice, mods_are_on) {
            (Some(imservice), false) => {
                enum Outcome {
                    Submitted(Result<(), imservice::SubmitError>),
                    NotSubmitted,
                }

                let submit_outcome = match data {
                    SubmitData::Text(text) => {
                        Outcome::Submitted(imservice.commit_string(text))
                    },
                    SubmitData::Erase => {
                        /* Delete_surrounding_text takes byte offsets,
                         * so cannot work without get_surrounding_text.
                         * This is a bug in the protocol.
                         */
                        // imservice.delete_surrounding_text(1, 0),
                        Outcome::NotSubmitted
                    },
                    SubmitData::Keycodes => Outcome::NotSubmitted,
                };

                match submit_outcome {
                    Outcome::Submitted(result) => {
                        match result.and_then(|()| imservice.commit()) {
                            Ok(()) => true,
                            Err(imservice::SubmitError::NotActive) => false,
                        }
                    },
                    Outcome::NotSubmitted => false,
                }
            },
            (_, _) => false,
        };

        let submit_action = match was_committed_as_text {
            true => SubmittedAction::IMService,
            false => {
                let latched: Vec<Modifier> = self.modifiers_active
                    .iter()
                    .map(|(_id, modifier)| *modifier)
                    .collect();
                self.backend.submit(keycodes, &latched);
                SubmittedAction::VirtualKeyboard(keycodes.clone())
            },
        };
        
        self.pressed.push((key_id, submit_action));

        // Latched modifiers are one-shot: consume them after any non-modifier
        // Submit so Ctrl+C, Shift+{ and Alt+... do not stick.
        if is_submit && !self.modifiers_active.is_empty() {
            self.clear_all_modifiers();
        }
    }
    
    pub fn handle_release(&mut self, key_id: KeyStateId, _time: Timestamp) {
        let index = self.pressed.iter().position(|(id, _)| *id == key_id);
        if let Some(index) = index {
            let (_id, action) = self.pressed.remove(index);
            match action {
                // string already sent, nothing to do
                SubmittedAction::IMService => {},
                // no matter if the imservice got activated,
                // keys must be released
                SubmittedAction::VirtualKeyboard(keycodes) => {
                    self.backend.release(&keycodes);
                },
            }
        };
    }
    
    /// Emit a fresh press+release for a held key without disturbing the
    /// normal press/release bookkeeping. Used for hold-to-repeat.
    pub fn handle_repeat(
        &mut self,
        _key_id: KeyStateId,
        keycodes: &Vec<KeyCode>,
        _time: Timestamp,
    ) {
        let latched: Vec<Modifier> = self.modifiers_active
            .iter()
            .map(|(_id, modifier)| *modifier)
            .collect();
        self.backend.submit(keycodes, &latched);
        self.backend.release(keycodes);
    }

    pub fn handle_add_modifier(
        &mut self,
        key_id: KeyStateId,
        modifier: Modifier,
        _time: Timestamp,
    ) {
        self.modifiers_active.push((key_id, modifier));
        self.update_modifiers();
    }

    pub fn handle_drop_modifier(
        &mut self,
        _key_id: KeyStateId,
        modifier: Modifier,
        _time: Timestamp,
    ) {
        vec_remove(&mut self.modifiers_active, |(_, m)| *m == modifier);
        self.update_modifiers();
    }

    fn update_modifiers(&mut self) {
        let latched: Vec<Modifier> = self.modifiers_active
            .iter()
            .map(|(_id, modifier)| *modifier)
            .collect();
        self.backend.set_latched(&latched);
    }

    pub fn is_modifier_active(&self, modifier: Modifier) -> bool {
        self.modifiers_active.iter()
            .position(|(_id, m)| *m == modifier)
            .is_some()
    }

    pub fn get_active_modifiers(&self) -> HashSet<Modifier> {
        HashSet::from_iter(
            self.modifiers_active.iter().map(|(_id, m)| m.clone())
        )
    }

    fn clear_all_modifiers(&mut self) {
        if self.modifiers_active.is_empty() {
            return;
        }
        self.modifiers_active = Vec::new();
        self.backend.set_latched(&[]);
    }

    fn release_all_virtual_keys(&mut self, time: Timestamp) {
        let virtual_pressed = self.pressed
            .clone().into_iter()
            .filter_map(|(id, action)| {
                match action {
                    SubmittedAction::VirtualKeyboard(_) => Some(id),
                    _ => None,
                }
            });
        for id in virtual_pressed {
            self.handle_release(id, time);
        }
    }


    pub fn use_layout(&mut self, layout: &layout::LayoutData, time: Timestamp) {
        let keymaps: Vec<KeyMap> = layout.keymaps.iter()
            .map(|keymap_str| KeyMap::new(keymap_str.as_c_str()))
            .collect();

        // Release on the old keymaps, then switch to the new ones.
        self.release_all_virtual_keys(time);
        self.backend.use_keymap(&keymaps);

        // Reset modifiers when changing layouts.
        self.clear_all_modifiers();
    }
}
