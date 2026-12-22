use std::rc::Rc;

use gpui::{
    KeybindingKeystroke, Keystroke, PlatformKeyboardLayout, PlatformKeyboardMapper, SharedString,
};
use gpui_util::collections::FxHashMap;
#[cfg(any(feature = "wayland", feature = "x11"))]
use xkbcommon::xkb;

#[cfg(any(feature = "wayland", feature = "x11"))]
pub(crate) enum ImeInput {
    InsertText(String),
    CommitOnPointerPress(String),
    SetMarkedText(String, Option<std::ops::Range<usize>>),
    UnmarkText,
    DeleteText,
}

#[cfg(any(feature = "wayland", feature = "x11"))]
impl ImeInput {
    pub(crate) fn dispatch(self, handler: &mut gpui::PlatformInputHandler) {
        match self {
            Self::InsertText(text) => handler.replace_text_in_range(None, &text),
            Self::CommitOnPointerPress(text) => handler.commit_text_on_pointer_press(&text),
            Self::SetMarkedText(text, selection) => {
                handler.replace_and_mark_text_in_range(None, &text, selection);
            }
            Self::UnmarkText => handler.unmark_text(),
            Self::DeleteText => {
                if let Some(marked) = handler.marked_text_range() {
                    handler.replace_text_in_range(Some(marked), "");
                }
            }
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct LinuxKeyboardLayout {
    name: SharedString,
    mapper: Rc<LinuxKeyboardMapper>,
}

impl PlatformKeyboardLayout for LinuxKeyboardLayout {
    fn id(&self) -> &str {
        &self.name
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        self.mapper.clone()
    }
}

impl LinuxKeyboardLayout {
    /// A layout without a keymap. Its mapper leaves bindings as written.
    pub(crate) fn new(name: SharedString) -> Self {
        Self {
            name,
            mapper: Rc::default(),
        }
    }

    /// The active layout of `state`.
    #[cfg(any(feature = "wayland", feature = "x11"))]
    pub(crate) fn from_xkb(state: &xkb::State) -> Self {
        let keymap = state.get_keymap();
        let layout = state.serialize_layout(xkb::STATE_LAYOUT_EFFECTIVE);
        Self {
            name: keymap.layout_get_name(layout).to_string().into(),
            mapper: Rc::new(LinuxKeyboardMapper::new(&keymap, layout)),
        }
    }
}

/// Whether keystrokes for `key` leave out the Shift that was held to type it.
pub(crate) fn shift_is_part_of_key(key: &str) -> bool {
    key.chars().count() == 1 && key.to_lowercase() == key.to_uppercase()
}

/// Rewrites bindings such as `alt-shift-1` to the `alt-!` that
/// `keystroke_from_xkb` reports for that key press.
#[derive(Default, PartialEq)]
pub(crate) struct LinuxKeyboardMapper {
    shifted_keys: ShiftedKeys,
    /// With several layouts, xkbcommon can take the character from another one
    /// while Ctrl is held.
    shifted_keys_with_control: ShiftedKeys,
}

/// The key reported while Shift is held, by the digit or symbol of that key.
type ShiftedKeys = FxHashMap<String, String>;

impl PlatformKeyboardMapper for LinuxKeyboardMapper {
    // Windows moves `use_key_equivalents` bindings to the key in the same place
    // on a US keyboard. Keystrokes here don't identify one key: on a German
    // layout both `ß` and `-` are reported as `-`. Moving bindings could make
    // two of them collide, so they stay on the character they name.
    fn map_key_equivalent(
        &self,
        mut keystroke: Keystroke,
        _use_key_equivalents: bool,
    ) -> KeybindingKeystroke {
        let shifted_keys = if keystroke.modifiers.control {
            &self.shifted_keys_with_control
        } else {
            &self.shifted_keys
        };
        if keystroke.modifiers.shift
            && let Some(shifted_key) = shifted_keys.get(&keystroke.key)
        {
            keystroke.key.clone_from(shifted_key);
            keystroke.modifiers.shift = !shift_is_part_of_key(shifted_key);
        }
        KeybindingKeystroke::from_keystroke(keystroke)
    }

    fn get_key_equivalents(&self) -> Option<&FxHashMap<char, char>> {
        None
    }
}

#[cfg(any(feature = "wayland", feature = "x11"))]
impl LinuxKeyboardMapper {
    fn new(keymap: &xkb::Keymap, layout: xkb::LayoutIndex) -> Self {
        Self {
            shifted_keys: shifted_keys(keymap, layout, false),
            shifted_keys_with_control: shifted_keys(keymap, layout, true),
        }
    }
}

#[cfg(any(feature = "wayland", feature = "x11"))]
fn shifted_keys(keymap: &xkb::Keymap, layout: xkb::LayoutIndex, control: bool) -> ShiftedKeys {
    use gpui::Modifiers;

    let press = |shift, control| {
        let mut mask = 0;
        for (held, name) in [(shift, xkb::MOD_NAME_SHIFT), (control, xkb::MOD_NAME_CTRL)] {
            if held {
                mask |= 1 << keymap.mod_get_index(name);
            }
        }
        let mut state = xkb::State::new(keymap);
        state.update_mask(mask, 0, 0, 0, 0, layout);
        let modifiers = Modifiers {
            shift,
            control,
            ..Modifiers::none()
        };
        move |keycode| super::keystroke_from_xkb(&state, modifiers, keycode)
    };
    let types_its_key = |typed: &Keystroke| typed.key_char.as_ref() == Some(&typed.key);
    let text = press(false, false);
    let shifted_text = press(true, false);
    let plain = press(false, control);
    let shifted = press(true, control);

    let mut keys = ShiftedKeys::default();
    let mut us_equivalents = ShiftedKeys::default();
    let mut already_shifted = Vec::new();
    for keycode in keymap.min_keycode().raw()..=keymap.max_keycode().raw() {
        let keycode = xkb::Keycode::new(keycode);
        if keymap.num_layouts_for_key(keycode) == 0 {
            continue;
        }
        let text = text(keycode);
        let shifted_text = shifted_text(keycode);
        let shifted_key = shifted(keycode).key;
        let shift_changes_key = plain(keycode).key != shifted_key;

        if shift_is_part_of_key(&text.key) {
            // A key that types the character wins over one that is only
            // reported as its US equivalent. US layouts have `<` twice: with
            // Shift, and without it on the extra key of ISO keyboards.
            if types_its_key(&text) {
                if !already_shifted.contains(&text.key) {
                    keys.entry(text.key).or_insert(shifted_key.clone());
                }
            } else if shift_changes_key {
                us_equivalents
                    .entry(text.key)
                    .or_insert(shifted_key.clone());
            }
        }
        if shift_is_part_of_key(&shifted_key) && (shift_changes_key || types_its_key(&shifted_text))
        {
            already_shifted.push(shifted_key);
        }
    }

    for (key, shifted_key) in us_equivalents {
        keys.entry(key).or_insert(shifted_key);
    }
    // Digits need Shift on a French layout, so `alt-shift-1` is `alt-1`.
    for key in already_shifted {
        keys.entry(key.clone()).or_insert(key);
    }
    keys
}

#[cfg(all(test, any(feature = "wayland", feature = "x11")))]
mod tests {
    use super::*;
    use crate::linux::keystroke_from_xkb;
    use gpui::{Modifiers, OperatingSystem};

    const LAYOUTS: [(&str, &str, xkb::LayoutIndex); 9] = [
        ("us", "", 0),
        ("us", "intl", 0),
        ("de", "", 0),
        ("de", "neo", 0),
        ("fr", "", 0),
        ("ru", "", 0),
        ("us,ru", "", 0),
        ("us,ru", "", 1),
        ("us,de", "", 1),
    ];

    struct Keyboard {
        keymap: xkb::Keymap,
        group: xkb::LayoutIndex,
    }

    impl Keyboard {
        fn new(layouts: &str, variants: &str, group: xkb::LayoutIndex) -> Self {
            let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
            let keymap = xkb::Keymap::new_from_names(
                &context,
                "",
                "pc105",
                layouts,
                variants,
                None,
                xkb::COMPILE_NO_FLAGS,
            )
            .expect("test keymap should compile");
            Self { keymap, group }
        }

        fn state(&self, modifiers: Modifiers, altgr: bool) -> xkb::State {
            let mut mask = 0;
            for (held, name) in [
                (modifiers.shift, xkb::MOD_NAME_SHIFT),
                (modifiers.control, xkb::MOD_NAME_CTRL),
                (modifiers.alt, xkb::MOD_NAME_ALT),
                (altgr, xkb::MOD_NAME_ISO_LEVEL3_SHIFT),
            ] {
                if held {
                    mask |= 1 << self.keymap.mod_get_index(name);
                }
            }
            let mut state = xkb::State::new(&self.keymap);
            state.update_mask(mask, 0, 0, 0, 0, self.group);
            state
        }

        fn layout(&self) -> LinuxKeyboardLayout {
            LinuxKeyboardLayout::from_xkb(&self.state(Modifiers::none(), false))
        }

        fn press(&self, key_name: &str, modifiers: Modifiers, altgr: bool) -> Keystroke {
            let keycode = self.keymap.key_by_name(key_name).expect(key_name);
            keystroke_from_xkb(&self.state(modifiers, altgr), modifiers, keycode)
        }

        /// Maps a binding the way `KeyBinding::load` does.
        fn load(&self, binding: Keystroke) -> KeybindingKeystroke {
            KeybindingKeystroke::new_with_mapper(binding, false, &*self.layout().mapper())
        }
    }

    fn parse(binding: &str) -> Keystroke {
        Keystroke::parse_with_os(binding, OperatingSystem::Linux).expect(binding)
    }

    #[test]
    fn bindings_match_the_keys_they_name() {
        let us = Keyboard::new("us", "", 0);
        let intl = Keyboard::new("us", "intl", 0);
        let german = Keyboard::new("de", "", 0);
        let french = Keyboard::new("fr", "", 0);
        let russian = Keyboard::new("ru", "", 0);
        let us_then_russian = Keyboard::new("us,ru", "", 1);

        for (keyboard, binding, loaded, key_name) in [
            (&us, "alt-shift-1", "alt-!", "AE01"),
            (&us, "alt-!", "alt-!", "AE01"),
            (&us, "ctrl-shift-/", "ctrl-?", "AB10"),
            (&us, "ctrl-?", "ctrl-?", "AB10"),
            (&us, "ctrl-shift-<", "ctrl-<", "AB08"),
            (&us, "ctrl-shift-=", "ctrl-+", "AE12"),
            (&us, "shift-1", "!", "AE01"),
            (&us, "alt-shift-a", "alt-shift-a", "AC01"),
            (&us, "ctrl-shift-enter", "ctrl-shift-enter", "RTRN"),
            (&us, "shift-tab", "shift-tab", "TAB"),
            (&us, "shift-f5", "shift-f5", "FK05"),
            (&intl, "alt-shift-'", "alt-\"", "AC11"),
            (&german, "alt-shift-1", "alt-!", "AE01"),
            // `§` is reported by name, which keeps Shift.
            (&german, "alt-shift-3", "alt-shift-section", "AE03"),
            (&german, "alt-shift-7", "alt-/", "AE07"),
            // `ß` is reported as `-` too, but this layout has a real `-` key.
            (&german, "ctrl-shift--", "ctrl-_", "AB10"),
            // `ö` is reported as `;`.
            (&german, "ctrl-shift-;", "ctrl-:", "AC10"),
            (&french, "alt-shift-1", "alt-1", "AE01"),
            (&french, "alt-shift-;", "alt-.", "AB08"),
            (&french, "ctrl-shift-a", "ctrl-shift-a", "AD01"),
            (&russian, "alt-shift-1", "alt-!", "AE01"),
            (&russian, "alt-shift-2", "alt-\"", "AE02"),
            (&russian, "alt-shift-[", "alt-{", "AD11"),
            (&russian, "ctrl-shift-s", "ctrl-shift-s", "AC02"),
            // `№` is reported by name, but as the US `#` while Ctrl is held.
            (
                &us_then_russian,
                "alt-shift-3",
                "alt-shift-numerosign",
                "AE03",
            ),
            (&us_then_russian, "ctrl-shift-3", "ctrl-#", "AE03"),
        ] {
            let name = keyboard.layout().name;
            let target = keyboard.load(parse(binding));
            assert_eq!(
                target.unparse(OperatingSystem::Linux),
                loaded,
                "{binding} on {name}"
            );
            let modifiers = Modifiers {
                shift: true,
                ..parse(binding).modifiers
            };
            let typed = keyboard.press(key_name, modifiers, false);
            assert!(
                typed.should_match(&target),
                "{binding} on {name}: {typed:?}"
            );
        }
    }

    #[test]
    fn shift_with_any_number_row_key_matches() {
        for (layouts, variants, group) in LAYOUTS {
            let keyboard = Keyboard::new(layouts, variants, group);
            for held in [
                Modifiers::none(),
                Modifiers::control(),
                Modifiers::alt(),
                Modifiers::command(),
            ] {
                for number in 1..=12 {
                    let key_name = format!("AE{number:02}");
                    let plain = keyboard.press(&key_name, Modifiers::none(), false);
                    if plain.key_char.as_ref() != Some(&plain.key) {
                        continue;
                    }
                    let with_shift = Modifiers {
                        shift: true,
                        ..held
                    };
                    let binding = Keystroke {
                        modifiers: with_shift,
                        key: plain.key,
                        key_char: None,
                    };
                    let typed = keyboard.press(&key_name, with_shift, false);
                    assert!(
                        typed.should_match(&keyboard.load(binding.clone())),
                        "{binding:?} on {layouts} {variants}: {typed:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn bindings_the_layout_cannot_type_with_shift_stay_as_written() {
        let german = Keyboard::new("de", "", 0);
        // `@` is AltGr+Q.
        let typed = german.press("AD01", Modifiers::control(), true);
        assert!(typed.should_match(&german.load(parse("ctrl-@"))));

        let unknown = LinuxKeyboardLayout::new("unknown".into());
        for (layout, binding) in [
            (german.layout(), "ctrl-shift-@"),
            (german.layout(), "ctrl-shift-nosuchkey"),
            (unknown, "alt-shift-1"),
        ] {
            let target =
                KeybindingKeystroke::new_with_mapper(parse(binding), false, &*layout.mapper());
            assert_eq!(target.inner(), &parse(binding));
        }
    }

    #[test]
    fn bindings_that_match_without_a_mapper_still_match() {
        for (layouts, variants, group) in LAYOUTS {
            let keyboard = Keyboard::new(layouts, variants, group);
            let mapper = keyboard.layout().mapper();
            let keymap = &keyboard.keymap;
            for held in 0..16 {
                let modifiers = Modifiers {
                    shift: held & 1 != 0,
                    control: held & 2 != 0,
                    alt: held & 4 != 0,
                    ..Modifiers::none()
                };
                let state = keyboard.state(modifiers, held & 8 != 0);
                for keycode in keymap.min_keycode().raw()..=keymap.max_keycode().raw() {
                    let typed = keystroke_from_xkb(&state, modifiers, keycode.into());
                    // `should_match` accepts the key with every modifier, or
                    // the typed text with Ctrl and Super only.
                    let by_key = Keystroke {
                        key_char: None,
                        ..typed.clone()
                    };
                    let by_text = typed.key_char.clone().map(|key| Keystroke {
                        modifiers: Modifiers {
                            control: modifiers.control,
                            ..Modifiers::none()
                        },
                        key,
                        key_char: None,
                    });
                    for binding in [Some(by_key), by_text].into_iter().flatten() {
                        let unmapped = KeybindingKeystroke::from_keystroke(binding.clone());
                        if typed.should_match(&unmapped) {
                            for use_key_equivalents in [false, true] {
                                let mapped =
                                    mapper.map_key_equivalent(binding.clone(), use_key_equivalents);
                                assert_eq!(mapped, unmapped, "{layouts} {variants}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn layout_changes_when_only_its_keys_do() {
        let keymap = |shifted: &str| {
            let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
            let text = format!(
                "xkb_keymap {{
                    xkb_keycodes {{ <AE01> = 10; }};
                    xkb_types {{ include \"complete\" }};
                    xkb_compat {{ include \"complete\" }};
                    xkb_symbols {{ name[Group1] = \"Custom\"; key <AE01> {{ [ 1, {shifted} ] }}; }};
                }};"
            );
            let keymap = xkb::Keymap::new_from_string(
                &context,
                text,
                xkb::KEYMAP_FORMAT_TEXT_V1,
                xkb::COMPILE_NO_FLAGS,
            )
            .expect("test keymap should compile");
            Keyboard { keymap, group: 0 }.layout()
        };
        assert!(keymap("exclam") == keymap("exclam"));
        assert_eq!(keymap("exclam").name, keymap("at").name);
        assert!(keymap("exclam") != keymap("at"));
    }
}
