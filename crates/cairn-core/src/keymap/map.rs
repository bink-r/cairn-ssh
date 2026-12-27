//! A keymap: the bindings of one preset and how key presses resolve.

use serde::{Deserialize, Serialize};

use super::{Action, KeyChord, KeymapError, PresetId};

const SCHEMA: i64 = 1;

/// The state of the UI that a binding may depend on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyContext {
    /// Whether text is selected in the focused terminal.
    pub has_selection: bool,
    /// Whether a command is suggested in the focused terminal.
    pub has_suggestion: bool,
    /// Whether a program in the focused terminal has the whole screen, as an editor
    /// does.
    pub is_full_screen: bool,
}

/// When a binding applies.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Condition {
    /// In every context.
    #[default]
    Always,
    /// Only while text is selected.
    Selection,
    /// Only while no text is selected.
    NoSelection,
    /// Only while a command is suggested.
    Suggestion,
    /// Not while a program has the whole screen of the terminal.
    NoFullScreen,
}

impl Condition {
    /// Whether the condition holds in `context`.
    pub fn matches(self, context: KeyContext) -> bool {
        match self {
            Condition::Always => true,
            Condition::Selection => context.has_selection,
            Condition::NoSelection => !context.has_selection,
            Condition::Suggestion => context.has_suggestion,
            Condition::NoFullScreen => !context.is_full_screen,
        }
    }

    /// Whether some context satisfies both conditions.
    pub fn overlaps(self, other: Condition) -> bool {
        !matches!(
            (self, other),
            (Condition::Selection, Condition::NoSelection)
                | (Condition::NoSelection, Condition::Selection)
        )
    }
}

/// One chord bound to one action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Binding {
    /// The keys to press.
    pub chord: KeyChord,
    /// What they trigger.
    pub action: Action,
    /// When the binding applies.
    pub when: Condition,
}

/// What a key press means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// Perform this action.
    Action(Action),
    /// Send the key to the remote shell.
    PassThrough,
}

/// The bindings of one preset. No two of them can apply to the same key press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keymap {
    pub(super) id: PresetId,
    pub(super) label: String,
    bindings: Vec<Binding>,
}

impl Keymap {
    /// The identifier of the preset.
    pub fn id(&self) -> &PresetId {
        &self.id
    }

    /// The human-readable name of the preset.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Whether the name looks the same as `label`.
    pub(super) fn has_label(&self, label: &str) -> bool {
        self.label.trim().to_lowercase() == label.trim().to_lowercase()
    }

    /// All bindings, in the order they were added.
    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    /// What pressing `chord` means in `context`.
    ///
    /// There is deliberately no SIGINT action: a passed-through Ctrl+C is sent
    /// to the remote shell as byte `0x03`, like any other control key.
    pub fn resolve(&self, chord: KeyChord, context: KeyContext) -> Resolution {
        let Ok(chord) = chord.normalized() else {
            return Resolution::PassThrough;
        };
        self.bindings
            .iter()
            .find(|binding| binding.chord == chord && binding.when.matches(context))
            .map_or(Resolution::PassThrough, |binding| {
                Resolution::Action(binding.action)
            })
    }

    /// Adds a binding.
    ///
    /// Binding the same action again is accepted. It adds nothing if the
    /// binding exists already or an [`Condition::Always`] binding covers it,
    /// and a new `Always` binding replaces the narrower ones it covers.
    ///
    /// # Errors
    ///
    /// Fails, leaving the keymap unchanged, if the chord is needed for typing
    /// or is bound to a different action under an overlapping condition.
    pub fn bind(&mut self, binding: Binding) -> Result<(), KeymapError> {
        let chord = binding.chord.normalized()?;
        let binding = Binding { chord, ..binding };
        let is_free = binding.when == Condition::Suggestion && chord.may_take_a_suggestion();
        if chord.would_swallow_typing() && !is_free {
            return Err(KeymapError::SwallowsTyping { chord });
        }

        let same_chord = || self.bindings.iter().filter(|other| other.chord == chord);
        if let Some(other) = same_chord()
            .find(|other| other.action != binding.action && other.when.overlaps(binding.when))
        {
            return Err(KeymapError::Conflict {
                chord,
                existing: other.action,
                requested: binding.action,
                when: other.when,
            });
        }
        // Past the conflict check, an `Always` binding on this chord can only
        // belong to the same action.
        if same_chord().any(|other| {
            other.action == binding.action
                && (other.when == binding.when || other.when == Condition::Always)
        }) {
            return Ok(());
        }

        if binding.when == Condition::Always {
            self.bindings.retain(|other| other.chord != chord);
        }
        self.bindings.push(binding);
        Ok(())
    }

    /// Binds like [`Keymap::bind`], but takes the chord away from other actions
    /// first. Returns the bindings that were removed: those of other actions on
    /// this chord whose condition overlaps.
    ///
    /// # Errors
    ///
    /// Fails, leaving the keymap unchanged, if the chord cannot be bound at
    /// all, for example because it is needed for typing.
    pub fn rebind(&mut self, binding: Binding) -> Result<Vec<Binding>, KeymapError> {
        let chord = binding.chord.normalized()?;
        let mut next = self.clone();
        let removed = next
            .bindings
            .extract_if(.., |other| {
                other.chord == chord
                    && other.action != binding.action
                    && other.when.overlaps(binding.when)
            })
            .collect();
        next.bind(binding)?;
        *self = next;
        Ok(removed)
    }

    /// Removes and returns the binding with exactly this chord and condition.
    pub fn unbind(&mut self, chord: KeyChord, when: Condition) -> Option<Binding> {
        let chord = chord.normalized().ok()?;
        let index = self
            .bindings
            .iter()
            .position(|binding| binding.chord == chord && binding.when == when)?;
        Some(self.bindings.remove(index))
    }

    /// The bindings that trigger `action`.
    pub fn chords_for(&self, action: Action) -> impl Iterator<Item = &Binding> {
        self.bindings
            .iter()
            .filter(move |binding| binding.action == action)
    }

    /// Whether any binding needs the Command key.
    pub fn uses_cmd(&self) -> bool {
        self.bindings
            .iter()
            .any(|binding| binding.chord.modifiers.cmd)
    }

    /// Reads a keymap file.
    ///
    /// # Errors
    ///
    /// Fails if the text is not a valid keymap file, uses an unknown schema, or
    /// contains a binding that [`Keymap::bind`] rejects.
    pub fn from_toml(id: PresetId, text: &str) -> Result<Self, KeymapError> {
        // Check the schema first, so that a newer file is reported as such and
        // not as a file with unknown fields.
        let header: Header = toml::from_str(text)?;
        if header.schema != SCHEMA {
            return Err(KeymapError::UnsupportedSchema {
                found: header.schema,
            });
        }

        let file: KeymapFile = toml::from_str(text)?;
        let mut keymap = Self {
            id,
            label: file.label,
            bindings: Vec::new(),
        };
        for entry in file.bindings {
            if entry.keys.is_empty() {
                return Err(KeymapError::EmptyKeys {
                    action: entry.action,
                });
            }
            for key in entry.keys {
                keymap.bind(Binding {
                    chord: key.parse()?,
                    action: entry.action,
                    when: entry.when,
                })?;
            }
        }
        Ok(keymap)
    }

    /// Writes the keymap in the file format. The id is not part of the file.
    ///
    /// # Errors
    ///
    /// Fails if the keymap cannot be serialized.
    pub fn to_toml(&self) -> Result<String, KeymapError> {
        let mut entries: Vec<Entry> = Vec::new();
        for binding in &self.bindings {
            let key = binding.chord.to_string();
            match entries
                .iter_mut()
                .find(|entry| entry.action == binding.action && entry.when == binding.when)
            {
                Some(entry) => entry.keys.push(key),
                None => entries.push(Entry {
                    action: binding.action,
                    keys: vec![key],
                    when: binding.when,
                }),
            }
        }
        Ok(toml::to_string(&KeymapFile {
            schema: SCHEMA,
            label: self.label.clone(),
            bindings: entries,
        })?)
    }
}

#[derive(Deserialize)]
struct Header {
    schema: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeymapFile {
    schema: i64,
    label: String,
    #[serde(default)]
    bindings: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    action: Action,
    keys: Vec<String>,
    #[serde(default, skip_serializing_if = "is_always")]
    when: Condition,
}

fn is_always(when: &Condition) -> bool {
    *when == Condition::Always
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::{ChordParseError, Key, Modifiers};

    const SELECTED: KeyContext = KeyContext {
        has_selection: true,
        has_suggestion: false,
        is_full_screen: false,
    };
    const UNSELECTED: KeyContext = KeyContext {
        has_selection: false,
        has_suggestion: false,
        is_full_screen: false,
    };

    fn id() -> PresetId {
        "test".parse().unwrap()
    }

    fn empty() -> Keymap {
        Keymap::from_toml(id(), "schema = 1\nlabel = \"Test\"\n").unwrap()
    }

    fn chord(text: &str) -> KeyChord {
        text.parse().unwrap()
    }

    fn binding(text: &str, action: Action, when: Condition) -> Binding {
        Binding {
            chord: chord(text),
            action,
            when,
        }
    }

    fn file(body: &str) -> Result<Keymap, KeymapError> {
        Keymap::from_toml(id(), &format!("schema = 1\nlabel = \"Test\"\n{body}"))
    }

    #[test]
    fn conditions_match_and_overlap() {
        use Condition::{Always, NoSelection, Selection};
        assert!(Always.matches(SELECTED) && Always.matches(UNSELECTED));
        assert!(Selection.matches(SELECTED) && !Selection.matches(UNSELECTED));
        assert!(NoSelection.matches(UNSELECTED) && !NoSelection.matches(SELECTED));
        for a in [Always, Selection, NoSelection] {
            for b in [Always, Selection, NoSelection] {
                let disjoint = matches!((a, b), (Selection, NoSelection))
                    || matches!((a, b), (NoSelection, Selection));
                assert_eq!(a.overlaps(b), !disjoint, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn rejects_overlap_and_leaves_the_map_unchanged() {
        let mut map = empty();
        map.bind(binding("Ctrl+K", Action::CommandPalette, Condition::Always))
            .unwrap();
        let before = map.clone();

        for when in [
            Condition::Always,
            Condition::Selection,
            Condition::NoSelection,
        ] {
            let error = map.bind(binding("Ctrl+K", Action::Copy, when)).unwrap_err();
            assert!(matches!(
                error,
                KeymapError::Conflict {
                    existing: Action::CommandPalette,
                    requested: Action::Copy,
                    ..
                }
            ));
            assert_eq!(
                error.to_string(),
                "Ctrl+K is already bound to Command palette"
            );
            assert_eq!(map, before);
        }
    }

    #[test]
    fn conflict_message_names_the_condition() {
        let mut map = empty();
        map.bind(binding("Ctrl+C", Action::Copy, Condition::Selection))
            .unwrap();
        let error = map
            .bind(binding("Ctrl+C", Action::Paste, Condition::Always))
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Ctrl+C is already bound to Copy when text is selected"
        );
    }

    #[test]
    fn accepts_a_split_on_selection() {
        let mut map = empty();
        map.bind(binding("Ctrl+C", Action::Copy, Condition::Selection))
            .unwrap();
        map.bind(binding("Ctrl+C", Action::Paste, Condition::NoSelection))
            .unwrap();
        assert_eq!(
            map.resolve(chord("Ctrl+C"), SELECTED),
            Resolution::Action(Action::Copy)
        );
        assert_eq!(
            map.resolve(chord("Ctrl+C"), UNSELECTED),
            Resolution::Action(Action::Paste)
        );
    }

    #[test]
    fn rebinding_the_same_action_does_not_depend_on_order() {
        let narrow = binding("Ctrl+C", Action::Copy, Condition::Selection);
        let other = binding("Ctrl+C", Action::Copy, Condition::NoSelection);
        let broad = binding("Ctrl+C", Action::Copy, Condition::Always);

        for order in [
            [narrow, other, broad],
            [broad, narrow, other],
            [narrow, broad, broad],
        ] {
            let mut map = empty();
            for item in order {
                map.bind(item).unwrap();
            }
            assert_eq!(map.bindings(), [broad]);
        }

        let mut map = empty();
        map.bind(narrow).unwrap();
        map.bind(narrow).unwrap();
        assert_eq!(map.bindings(), [narrow]);
    }

    #[test]
    fn file_order_does_not_change_the_result() {
        let copy = "[[bindings]]\naction = \"copy\"\nkeys = [\"Ctrl+C\"]\nwhen = \"selection\"\n";
        let paste =
            "[[bindings]]\naction = \"paste\"\nkeys = [\"Ctrl+C\"]\nwhen = \"no-selection\"\n";
        let forward = file(&format!("{copy}{paste}")).unwrap();
        let backward = file(&format!("{paste}{copy}")).unwrap();
        for context in [SELECTED, UNSELECTED] {
            assert_eq!(
                forward.resolve(chord("Ctrl+C"), context),
                backward.resolve(chord("Ctrl+C"), context)
            );
        }

        let clash = "[[bindings]]\naction = \"paste\"\nkeys = [\"Ctrl+C\"]\n";
        for body in [format!("{copy}{clash}"), format!("{clash}{copy}")] {
            assert!(matches!(file(&body), Err(KeymapError::Conflict { .. })));
        }
    }

    #[test]
    fn rejects_chords_that_swallow_typing() {
        let mut map = empty();
        let error = map
            .bind(binding("Shift+A", Action::Copy, Condition::Always))
            .unwrap_err();
        assert!(matches!(error, KeymapError::SwallowsTyping { .. }));
        assert!(map.bindings().is_empty());

        let body = "[[bindings]]\naction = \"copy\"\nkeys = [\"Enter\"]\n";
        assert!(matches!(
            file(body),
            Err(KeymapError::SwallowsTyping { .. })
        ));
    }

    #[test]
    fn normalizes_and_validates_keys_built_in_code() {
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let raw = |key| KeyChord {
            modifiers: ctrl,
            key,
        };
        let mut map = empty();
        map.bind(Binding {
            chord: raw(Key::Char('k')),
            action: Action::CommandPalette,
            when: Condition::Always,
        })
        .unwrap();
        assert_eq!(map.bindings()[0].chord, chord("Ctrl+K"));
        assert_eq!(
            map.resolve(raw(Key::Char('k')), UNSELECTED),
            Resolution::Action(Action::CommandPalette)
        );

        for key in [Key::Char(' '), Key::Function(0)] {
            let result = map.bind(Binding {
                chord: raw(key),
                action: Action::Copy,
                when: Condition::Always,
            });
            assert!(matches!(
                result,
                Err(KeymapError::Chord(ChordParseError::InvalidKey { .. }))
            ));
        }
    }

    #[test]
    fn rebind_takes_the_chord_only_where_the_conditions_overlap() {
        use Condition::{Always, NoSelection, Selection};
        for old in [Always, Selection, NoSelection] {
            for new in [Always, Selection, NoSelection] {
                let mut map = empty();
                let taken = binding("Ctrl+K", Action::Copy, old);
                let wanted = binding("Ctrl+K", Action::Paste, new);
                map.bind(taken).unwrap();

                let removed = map.rebind(wanted).unwrap();

                if old.overlaps(new) {
                    assert_eq!(removed, [taken], "{old:?} {new:?}");
                    assert_eq!(map.bindings(), [wanted], "{old:?} {new:?}");
                } else {
                    assert_eq!(removed, [], "{old:?} {new:?}");
                    assert_eq!(map.bindings(), [taken, wanted], "{old:?} {new:?}");
                }
            }
        }
    }

    #[test]
    fn rebind_removes_every_overlapping_action_and_nothing_else() {
        let mut map = empty();
        let copy = binding("Ctrl+C", Action::Copy, Condition::Selection);
        let paste = binding("Ctrl+C", Action::Paste, Condition::NoSelection);
        let elsewhere = binding("Ctrl+V", Action::Paste, Condition::Always);
        for item in [copy, paste, elsewhere] {
            map.bind(item).unwrap();
        }
        let zoom = binding("Ctrl+C", Action::ZoomIn, Condition::Always);
        assert_eq!(map.rebind(zoom).unwrap(), [copy, paste]);
        assert_eq!(map.bindings(), [elsewhere, zoom]);
    }

    #[test]
    fn rebind_keeps_the_bindings_of_the_same_action() {
        let mut map = empty();
        let narrow = binding("Ctrl+C", Action::Copy, Condition::Selection);
        map.bind(narrow).unwrap();
        assert_eq!(map.rebind(narrow).unwrap(), []);
        assert_eq!(map.bindings(), [narrow]);

        let broad = binding("Ctrl+C", Action::Copy, Condition::Always);
        assert_eq!(map.rebind(broad).unwrap(), []);
        assert_eq!(map.bindings(), [broad]);
    }

    #[test]
    fn a_failed_rebind_changes_nothing() {
        let mut map = empty();
        map.bind(binding("Ctrl+C", Action::Copy, Condition::Always))
            .unwrap();
        let before = map.clone();
        let typing = binding("Shift+A", Action::Paste, Condition::Always);
        assert!(matches!(
            map.rebind(typing),
            Err(KeymapError::SwallowsTyping { .. })
        ));
        assert_eq!(map, before);
    }

    #[test]
    fn unbind_needs_the_exact_condition() {
        let mut map = empty();
        let copy = binding("Ctrl+C", Action::Copy, Condition::Selection);
        map.bind(copy).unwrap();
        assert_eq!(map.unbind(copy.chord, Condition::Always), None);
        assert_eq!(map.unbind(copy.chord, Condition::Selection), Some(copy));
        assert_eq!(map.resolve(copy.chord, SELECTED), Resolution::PassThrough);
    }

    #[test]
    fn lists_bindings_per_action_and_detects_cmd() {
        let mut map = empty();
        map.bind(binding("Ctrl+V", Action::Paste, Condition::Always))
            .unwrap();
        assert!(!map.uses_cmd());
        map.bind(binding("Cmd+V", Action::Paste, Condition::Always))
            .unwrap();
        assert!(map.uses_cmd());
        assert_eq!(map.chords_for(Action::Paste).count(), 2);
        assert_eq!(map.chords_for(Action::Copy).count(), 0);
    }

    #[test]
    fn reports_typed_errors_for_bad_files() {
        let parse = |text| Keymap::from_toml(id(), text);
        assert!(matches!(parse("not toml ["), Err(KeymapError::Parse(_))));
        assert!(matches!(parse("label = \"x\""), Err(KeymapError::Parse(_))));
        assert!(matches!(
            parse("schema = 2\nlabel = \"x\"\nnew-field = 1"),
            Err(KeymapError::UnsupportedSchema { found: 2 })
        ));
        for body in [
            "extra = 1\n",
            "[[bindings]]\naction = \"sigint\"\nkeys = [\"Ctrl+C\"]\n",
            "[[bindings]]\naction = \"copy\"\nkeys = [\"Ctrl+C\"]\nextra = 1\n",
            "[[bindings]]\naction = \"copy\"\nkeys = [\"Ctrl+C\"]\nwhen = \"never\"\n",
        ] {
            assert!(matches!(file(body), Err(KeymapError::Parse(_))), "{body}");
        }
        assert!(matches!(
            file("[[bindings]]\naction = \"copy\"\nkeys = [\"Ctrl++\"]\n"),
            Err(KeymapError::Chord(ChordParseError::EmptyPart { .. }))
        ));
        assert!(matches!(
            file("[[bindings]]\naction = \"copy\"\nkeys = []\n"),
            Err(KeymapError::EmptyKeys {
                action: Action::Copy
            })
        ));
    }

    #[test]
    fn round_trips_through_toml() {
        let mut map = empty();
        for item in [
            binding("Ctrl+C", Action::Copy, Condition::Selection),
            binding("Ctrl+Shift+C", Action::Copy, Condition::Always),
            binding("Ctrl+C", Action::Paste, Condition::NoSelection),
            binding("Ctrl+Plus", Action::ZoomIn, Condition::Always),
            binding("Ctrl+=", Action::ZoomIn, Condition::Always),
        ] {
            map.bind(item).unwrap();
        }
        let text = map.to_toml().unwrap();
        assert_eq!(Keymap::from_toml(id(), &text).unwrap(), map);

        let none = empty();
        let text = none.to_toml().unwrap();
        assert_eq!(Keymap::from_toml(id(), &text).unwrap(), none);
    }

    #[test]
    fn a_key_for_typing_may_only_take_a_suggestion() {
        let mut keymap = empty();
        for text in ["ArrowRight", "Tab"] {
            let take = |when| binding(text, Action::TakeSuggestion, when);
            for when in [Condition::Always, Condition::NoSelection] {
                let refused = keymap.bind(take(when));
                assert!(
                    matches!(refused, Err(KeymapError::SwallowsTyping { .. })),
                    "{text}"
                );
            }
            keymap.bind(take(Condition::Suggestion)).unwrap();
            let suggested = KeyContext {
                has_suggestion: true,
                ..UNSELECTED
            };
            assert_eq!(
                keymap.resolve(chord(text), UNSELECTED),
                Resolution::PassThrough
            );
            assert_eq!(
                keymap.resolve(chord(text), suggested),
                Resolution::Action(Action::TakeSuggestion)
            );
        }
        for text in ["Enter", "A", "Space", "Backspace", "Escape", "ArrowUp"] {
            let refused = keymap.bind(binding(text, Action::TakeSuggestion, Condition::Suggestion));
            assert!(
                matches!(refused, Err(KeymapError::SwallowsTyping { .. })),
                "{text}"
            );
        }
    }
}
