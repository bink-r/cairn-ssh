//! The files panel and the transfers, with a stand-in for the files.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant, UNIX_EPOCH};

use cairn_core::keymap::Platform;
use cairn_core::sftp::{
    Answer, Direction, Entry, EntryKind, FilesState, FilesView, Folder, LocalName, Note, Question,
    RemoteName, RemotePath, SftpError, Transfer, TransferId, TransferState,
};
use eframe::egui::{
    self, DroppedFile, Event, HoveredFile, Key, Modifiers, Role, ViewportCommand, ViewportEvent,
    ViewportId,
};
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::session::{App, attach, key_event, terminal_focused};
use super::tabs::question;
use super::{CTRL, WINDOW, config_dir, press, shows_heading, start};
use crate::app::Screen;
use crate::picker::Choose;
use crate::screens::files::list_id;
use crate::session::fake::{Call, FakeSession};
use crate::session::{Active, Handle, Phase};
use crate::tabs::{Tab, TabId};
use crate::terminal_view::TerminalHost as _;

const CTRL_SHIFT: Modifiers = Modifiers {
    ctrl: true,
    shift: true,
    ..CTRL
};
const LARGE: [f32; 2] = [1200.0, 800.0];
const NAME_FIELD: &str = "Name on this computer";

struct Setup {
    harness: App,
    fake: Arc<FakeSession>,
    id: TabId,
    _dir: tempfile::TempDir,
}

fn path(text: &str) -> RemotePath {
    RemotePath::new(text).unwrap()
}

fn name(text: &str) -> RemoteName {
    RemoteName::new(text.as_bytes()).unwrap()
}

fn entry(text: &str, kind: EntryKind, size: u64, modified: u64) -> Entry {
    Entry {
        name: name(text),
        kind,
        size: Some(size),
        modified: Some(UNIX_EPOCH + Duration::from_secs(modified)),
    }
}

fn file(text: &str) -> Entry {
    entry(text, EntryKind::File, 1_234_567, 1_700_000_000)
}

fn folder(at: &str, entries: Vec<Entry>) -> Arc<Folder> {
    Arc::new(Folder {
        path: path(at),
        entries,
        is_cut_off: false,
        unusable: 0,
    })
}

fn open_view(folder: Arc<Folder>) -> FilesView {
    FilesView {
        state: FilesState::Open,
        folder: Some(folder),
        is_busy: false,
        problem: None,
    }
}

/// A folder, a link, and three files, one of them hidden.
fn home() -> Arc<Folder> {
    folder(
        "/home/me",
        vec![
            entry("notes.txt", EntryKind::File, 30, 300),
            entry("docs", EntryKind::Folder, 4096, 200),
            entry(".secret", EntryKind::File, 5, 500),
            entry("big.bin", EntryKind::File, 2_000_000, 100),
            entry("www", EntryKind::Link, 3, 400),
        ],
    )
}

/// A connected tab, with the terminal focused.
fn connected(size: [f32; 2]) -> Setup {
    let dir = config_dir();
    let mut harness = start(dir.path(), Platform::Windows);
    harness.set_size(size.into());
    let fake = attach(&mut harness, Phase::Connected);
    harness.run();
    harness.step();
    let id = harness.state().shown_tab().map(Tab::id).unwrap();
    Setup {
        harness,
        fake,
        id,
        _dir: dir,
    }
}

/// The same with the files open and `folder` shown.
fn files(folder: Arc<Folder>) -> Setup {
    let mut setup = connected(LARGE);
    press(&mut setup.harness, CTRL_SHIFT, Key::F);
    setup.show(open_view(folder));
    assert_eq!(setup.calls(), [Call::Open]);
    setup
}

impl Setup {
    fn settle(&mut self) {
        self.harness.run();
        self.harness.step();
        self.harness.run();
    }

    fn show(&mut self, view: FilesView) {
        self.fake.files.set_view(view);
        self.settle();
    }

    fn transfers(&mut self, transfers: Vec<Transfer>) {
        self.fake.files.set_transfers(transfers);
        self.settle();
    }

    fn calls(&self) -> Vec<Call> {
        self.fake.files.take_calls()
    }

    fn key(&mut self, key: Key) {
        press(&mut self.harness, Modifiers::NONE, key);
    }

    fn held(&mut self, held: Modifiers, key: Key) {
        press(&mut self.harness, held, key);
    }

    fn click(&mut self, label: &str) {
        self.harness
            .get_by_role_and_label(Role::Button, label)
            .click();
        self.settle();
    }

    fn has(&self, label: &str) -> bool {
        self.harness.query_by_label_contains(label).is_some()
    }

    fn has_button(&self, label: &str) -> bool {
        self.harness
            .query_by_role_and_label(Role::Button, label)
            .is_some()
    }

    fn row<'a>(&'a self, label: &'a str) -> egui_kittest::Node<'a> {
        self.harness
            .get_by_role_and_label(Role::ListBoxOption, label)
    }

    fn click_row(&mut self, label: &str) {
        self.row(label).click();
        self.settle();
    }

    /// The names of the rows from top to bottom.
    fn rows(&self) -> Vec<String> {
        let mut rows: Vec<_> = self
            .harness
            .query_all_by_role(Role::ListBoxOption)
            .map(|node| (node.rect().top(), node.accesskit_node().label().unwrap()))
            .collect();
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        rows.into_iter().map(|(_, label)| label).collect()
    }

    fn selected(&self) -> Vec<String> {
        let mut rows: Vec<_> = self
            .harness
            .query_all_by_role(Role::ListBoxOption)
            .filter(|node| node.accesskit_node().is_selected() == Some(true))
            .map(|node| (node.rect().top(), node.accesskit_node().label().unwrap()))
            .collect();
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        rows.into_iter().map(|(_, label)| label).collect()
    }

    fn list_focused(&self) -> bool {
        let id = list_id(self.id);
        self.harness.ctx.memory(|memory| memory.has_focus(id))
    }

    fn path_field(&self) -> egui_kittest::Node<'_> {
        self.harness.get_by_role_and_label(Role::TextInput, "Path")
    }

    fn has_dialog(&self) -> bool {
        self.harness.state().dialog.is_some()
    }

    fn is_open(&self) -> bool {
        self.harness
            .state()
            .tabs
            .get(self.id)
            .is_some_and(|tab| tab.files.open)
    }
}

fn transfer(id: u64, state: TransferState) -> Transfer {
    Transfer {
        id: TransferId::from(id),
        direction: Direction::Upload,
        name: format!("file{id}"),
        state,
        files_done: 3,
        files: 12,
        bytes_done: 12_000_000,
        bytes: 40_000_000,
        speed: Some(3_400_000),
        time_left: Some(Duration::from_secs(90)),
        notes: Vec::new(),
        more_notes: 0,
    }
}

#[test]
fn the_button_the_key_and_the_palette_open_and_close_the_panel() {
    let mut setup = connected(LARGE);
    assert!(terminal_focused(&setup.harness));

    // The button.
    setup.click("Files");
    assert!(setup.is_open() && setup.list_focused());
    assert_eq!(setup.calls(), [Call::Open]);
    assert!(setup.has("Opening the files"));
    setup.show(open_view(home()));
    setup.click("Files");
    assert!(!setup.is_open() && terminal_focused(&setup.harness));
    assert!(!setup.has_button("Upload"));

    // The key. The files are open already.
    setup.held(CTRL_SHIFT, Key::F);
    assert!(setup.is_open() && setup.list_focused());
    setup.held(CTRL_SHIFT, Key::F);
    assert!(!setup.is_open() && terminal_focused(&setup.harness));
    assert_eq!(setup.calls(), []);

    // The palette.
    setup.held(CTRL, Key::K);
    setup
        .harness
        .input_mut()
        .events
        .push(Event::Text("show files".into()));
    setup.settle();
    setup.key(Key::Enter);
    setup.settle();
    assert!(setup.is_open() && setup.list_focused());
    // Canceling the palette goes back into the panel.
    setup.held(CTRL, Key::K);
    setup.key(Key::Escape);
    assert!(setup.list_focused());
    assert_eq!(setup.fake.take_sent(), b"");
}

#[test]
fn the_panel_only_opens_for_a_connected_shell() {
    let mut setup = connected(LARGE);
    setup.fake.set_phase(Phase::Over("The shell ended.".into()));
    setup.settle();
    assert!(!setup.has_button("Files"));
    setup.held(CTRL_SHIFT, Key::F);
    assert!(!setup.is_open());
    assert_eq!(setup.calls(), []);
}

#[test]
fn keys_and_text_in_the_panel_do_not_reach_the_shell() {
    let mut setup = files(home());
    for (held, key, text) in [
        (Modifiers::NONE, Key::A, "a"),
        (Modifiers::NONE, Key::Enter, ""),
        (Modifiers::NONE, Key::ArrowDown, ""),
        (CTRL, Key::C, ""),
        (CTRL, Key::D, ""),
        (Modifiers::NONE, Key::Escape, ""),
        (Modifiers::NONE, Key::Tab, ""),
    ] {
        let events = &mut setup.harness.input_mut().events;
        events.push(key_event(held, key, true));
        if !text.is_empty() {
            events.push(Event::Text(text.to_owned()));
        }
        setup.settle();
    }
    setup
        .harness
        .input_mut()
        .events
        .push(Event::Paste("rm -rf".into()));
    setup.settle();
    assert_eq!(setup.fake.take_sent(), b"");

    // A click on a button or on the list does not leave the keys to the shell.
    setup.click("Files");
    setup.click("Files");
    setup.click("Reload");
    setup
        .harness
        .input_mut()
        .events
        .push(Event::Text("x".into()));
    setup.settle();
    assert_eq!(setup.fake.take_sent(), b"");

    // Text that comes right after the key that opens the panel.
    setup.click("Files");
    assert!(terminal_focused(&setup.harness));
    let events = &mut setup.harness.input_mut().events;
    events.push(key_event(CTRL_SHIFT, Key::F, true));
    events.push(Event::Text("y".into()));
    setup.settle();
    assert_eq!(setup.fake.take_sent(), b"");
}

#[test]
fn the_list_shows_folders_first_and_hides_dot_files() {
    let mut setup = files(home());
    assert_eq!(setup.rows(), ["docs", "big.bin", "notes.txt", "www"]);
    setup
        .harness
        .get_by_role_and_label(Role::CheckBox, "Show hidden files")
        .click();
    setup.settle();
    assert_eq!(
        setup.rows(),
        ["docs", ".secret", "big.bin", "notes.txt", "www"]
    );

    for (header, rows) in [
        ("Name", ["docs", "www", "notes.txt", "big.bin", ".secret"]),
        ("Size", ["docs", "www", ".secret", "notes.txt", "big.bin"]),
        ("Size", ["docs", "big.bin", "notes.txt", ".secret", "www"]),
        (
            "Changed",
            ["docs", "big.bin", "notes.txt", "www", ".secret"],
        ),
    ] {
        setup.click(header);
        assert_eq!(setup.rows(), rows, "{header}");
    }
}

/// Both clicks in one frame, well within the time of a double click.
fn double_click(setup: &mut Setup, pos: egui::Pos2) {
    let events = &mut setup.harness.input_mut().events;
    events.push(Event::PointerMoved(pos));
    for pressed in [true, false, true, false] {
        events.push(Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    setup.settle();
}

#[test]
fn walking_goes_through_the_path_field_and_up() {
    let mut setup = files(home());
    assert_eq!(setup.path_field().value().as_deref(), Some("/home/me"));

    setup.click("Up");
    setup.click("Reload");
    assert_eq!(setup.calls(), [Call::GoUp, Call::Reload]);

    // A double click opens a folder and a link.
    for label in ["docs", "www"] {
        let center = setup.row(label).rect().center();
        double_click(&mut setup, center);
        let expected = Call::Go(path("/home/me").join(&name(label)));
        assert_eq!(setup.calls(), [expected], "{label}");
    }
    // So does Enter.
    setup.click_row("docs");
    setup.key(Key::Enter);
    assert_eq!(setup.calls(), [Call::Go(path("/home/me/docs"))]);
    setup.key(Key::Backspace);
    assert_eq!(setup.calls(), [Call::GoUp]);
    // A key that is held walks only once.
    for _ in 0..3 {
        let events = &mut setup.harness.input_mut().events;
        events.push(key_event(Modifiers::NONE, Key::Backspace, true));
        setup.settle();
    }
    let events = &mut setup.harness.input_mut().events;
    events.push(key_event(Modifiers::NONE, Key::Backspace, false));
    setup.settle();
    assert_eq!(setup.calls(), [Call::GoUp]);

    // Typed, and restored with Escape.
    setup.path_field().click();
    setup.settle();
    setup.held(CTRL, Key::A);
    setup.path_field().type_text("/etc");
    setup.settle();
    setup.key(Key::Escape);
    assert_eq!(setup.path_field().value().as_deref(), Some("/home/me"));
    assert!(setup.list_focused());
    assert_eq!(setup.calls(), []);

    setup.path_field().click();
    setup.settle();
    setup.held(CTRL, Key::A);
    setup.path_field().type_text("/etc");
    setup.settle();
    // A new listing does not take away what is being typed.
    setup.show(open_view(home()));
    assert_eq!(setup.path_field().value().as_deref(), Some("/etc"));
    setup.key(Key::Enter);
    assert_eq!(setup.calls(), [Call::GoTyped("/etc".into())]);
    assert!(setup.list_focused());

    setup.show(open_view(folder("/etc", vec![file("hosts")])));
    assert_eq!(setup.path_field().value().as_deref(), Some("/etc"));
    assert_eq!(setup.fake.take_sent(), b"");
}

#[test]
fn going_up_selects_the_folder_that_was_left() {
    let mut setup = files(folder("/home/me/docs/old", vec![file("a")]));
    // Also from further down.
    setup.show(open_view(home()));
    assert_eq!(setup.selected(), ["docs"]);
    setup.show(open_view(folder("/home/me/docs", vec![file("a")])));
    assert!(setup.selected().is_empty());
    setup.show(open_view(home()));
    assert_eq!(setup.selected(), ["docs"]);
}

#[test]
fn the_mouse_and_the_keyboard_select() {
    let mut setup = files(home());
    setup.click_row("docs");
    assert_eq!(setup.selected(), ["docs"]);
    setup.row("notes.txt").click_modifiers(Modifiers::SHIFT);
    setup.settle();
    assert_eq!(setup.selected(), ["docs", "big.bin", "notes.txt"]);
    setup.row("big.bin").click_modifiers(CTRL);
    setup.settle();
    assert_eq!(setup.selected(), ["docs", "notes.txt"]);

    for (held, key, selected) in [
        (Modifiers::NONE, Key::Home, &["docs"][..]),
        (Modifiers::NONE, Key::ArrowDown, &["big.bin"]),
        (Modifiers::SHIFT, Key::ArrowDown, &["big.bin", "notes.txt"]),
        (Modifiers::SHIFT, Key::End, &["big.bin", "notes.txt", "www"]),
        (Modifiers::SHIFT, Key::Home, &["docs", "big.bin"]),
        (Modifiers::NONE, Key::End, &["www"]),
        (Modifiers::NONE, Key::ArrowUp, &["notes.txt"]),
        (Modifiers::NONE, Key::PageUp, &["docs"]),
        (Modifiers::NONE, Key::PageDown, &["www"]),
        (CTRL, Key::A, &["docs", "big.bin", "notes.txt", "www"]),
    ] {
        setup.held(held, key);
        assert_eq!(setup.selected(), selected, "{held:?} {key:?}");
        assert!(setup.list_focused());
    }

    // Reading the folder again keeps the selection by name.
    setup.held(Modifiers::NONE, Key::Home);
    setup.held(Modifiers::NONE, Key::ArrowDown);
    let mut entries = home().entries.clone();
    entries.reverse();
    entries.push(file("another"));
    setup.show(open_view(folder("/home/me", entries)));
    assert_eq!(setup.selected(), ["big.bin"]);

    // What is hidden is not selected any more, so that nothing unseen goes.
    setup
        .harness
        .get_by_role_and_label(Role::CheckBox, "Show hidden files")
        .click();
    setup.settle();
    setup.click_row(".secret");
    setup
        .harness
        .get_by_role_and_label(Role::CheckBox, "Show hidden files")
        .click();
    setup.settle();
    let list = list_id(setup.id);
    setup
        .harness
        .ctx
        .memory_mut(|memory| memory.request_focus(list));
    setup.settle();
    assert!(setup.list_focused());
    setup.key(Key::Delete);
    assert!(!setup.has_dialog());
    let download = setup
        .harness
        .get_by_role_and_label(Role::Button, "Download");
    assert!(download.accesskit_node().is_disabled());
}

#[test]
fn renaming_and_making_a_folder() {
    let mut setup = files(home());
    setup.click_row("big.bin");
    setup.key(Key::F2);
    let field = setup
        .harness
        .get_by_role_and_label(Role::TextInput, "New name");
    assert_eq!(field.value().as_deref(), Some("big.bin"));
    assert!(field.is_focused());
    setup.held(CTRL, Key::A);
    setup
        .harness
        .input_mut()
        .events
        .push(Event::Text("small".into()));
    setup.settle();
    setup.key(Key::Enter);
    let renamed = Call::Rename(path("/home/me/big.bin"), "small".into());
    assert_eq!(setup.calls(), [renamed]);
    assert!(setup.list_focused());
    assert!(!setup.has_button("Save"));

    setup.click("New folder");
    setup
        .harness
        .input_mut()
        .events
        .push(Event::Text("new".into()));
    setup.settle();
    setup.click("Create");
    assert_eq!(
        setup.calls(),
        [Call::MakeFolder(path("/home/me"), "new".into())]
    );

    for close in [Key::Escape, Key::Enter] {
        // Nothing is made without a name.
        setup.click("New folder");
        setup.key(close);
        assert_eq!(setup.calls(), []);
        if close == Key::Enter {
            setup.click("Cancel");
        }
        assert!(!setup.has_button("Create"));
    }
    assert_eq!(setup.fake.take_sent(), b"");
}

#[test]
fn a_name_that_could_deceive_does_not_go_into_the_field() {
    let mut setup = files(folder("/", vec![file("a\u{202e}b")]));
    setup.click_row("a\\u{202e}b");
    setup.key(Key::F2);
    let field = setup
        .harness
        .get_by_role_and_label(Role::TextInput, "New name");
    assert_eq!(field.value().unwrap_or_default(), "");
}

#[test]
fn deleting_asks_first_and_names_what_goes() {
    let entries = (1..=7).map(|n| file(&format!("f{n}"))).collect();
    let mut setup = files(folder("/x", entries));
    setup.held(CTRL, Key::A);
    setup.key(Key::Delete);
    assert!(shows_heading(&setup.harness, "Delete 7 items?"));
    assert!(setup.has("and 2 more"));
    assert!(setup.has("Only empty folders can be deleted. There is no way back."));
    assert!(
        setup
            .harness
            .get_by_role_and_label(Role::Button, "Cancel")
            .is_focused()
    );
    // Enter is Cancel.
    setup.key(Key::Enter);
    assert!(!setup.has_dialog());
    assert_eq!(setup.calls(), []);
    assert!(setup.list_focused());

    setup.click_row("f2");
    setup.key(Key::Delete);
    assert!(shows_heading(&setup.harness, "Delete f2?"));
    setup.click("Delete");
    assert_eq!(setup.calls(), [Call::Delete(vec![path("/x/f2")])]);
}

#[test]
fn the_menus_of_a_row() {
    let mut setup = files(home());
    setup.click_row("docs");
    setup.click("More actions for docs");
    setup.click("Open");
    assert_eq!(setup.calls(), [Call::Go(path("/home/me/docs"))]);

    // A file cannot be opened. A right click on a row outside the selection
    // acts on that row alone.
    setup.row("big.bin").click_secondary();
    setup.settle();
    assert_eq!(setup.selected(), ["big.bin"]);
    assert!(!setup.has_button("Open"));
    setup.click("Delete");
    assert!(shows_heading(&setup.harness, "Delete big.bin?"));
    setup.key(Key::Escape);

    setup.row("notes.txt").click_secondary();
    setup.settle();
    setup.click("Rename");
    assert!(setup.has_button("Save"));
    setup.key(Key::Escape);

    // By keyboard: Tab leads from the list to the menu of the row.
    assert!(setup.list_focused());
    setup.key(Key::Tab);
    let more = "More actions for notes.txt";
    assert!(
        setup
            .harness
            .get_by_role_and_label(Role::Button, more)
            .is_focused()
    );
}

#[test]
fn every_state_of_the_files_is_told() {
    let mut setup = files(folder("/x", Vec::new()));
    assert!(setup.has("This folder is empty."));
    assert!(!setup.has("Working"));

    let mut view = open_view(home());
    view.is_busy = true;
    view.problem = Some(Arc::new(SftpError::InvalidName));
    setup.show(view);
    assert!(setup.has("Working"));
    assert!(setup.has("A name cannot be empty"));
    setup.click("Dismiss");
    assert_eq!(setup.calls(), [Call::DismissProblem]);
    assert!(!setup.has("A name cannot be empty"));

    let mut cut = (*home()).clone();
    cut.is_cut_off = true;
    cut.unusable = 2;
    setup.show(open_view(Arc::new(cut)));
    assert!(setup.has("Only the first 100,000 entries are shown."));
    assert!(setup.has("2 entries have names that cannot be used and are left out."));

    setup.show(FilesView {
        state: FilesState::Failed(Arc::new(SftpError::NotOffered)),
        ..FilesView::default()
    });
    assert!(setup.has("The server does not offer file transfer."));
    assert!(!setup.has_button("Upload"));
    setup.click("Try again");
    assert_eq!(setup.calls(), [Call::Open]);
}

type Choices = Arc<Mutex<Vec<(Choose, Option<PathBuf>, Sender<Vec<PathBuf>>)>>>;

/// Replaces the pickers by one that the test answers.
fn fake_picker(harness: &mut App) -> Choices {
    let opened: Choices = Arc::default();
    let record = Arc::clone(&opened);
    harness.state_mut().transfers.picker = Box::new(move |choose, start, _| {
        let (sender, receiver) = channel();
        let start = start.map(Path::to_owned);
        record.lock().unwrap().push((choose, start, sender));
        Box::pin(async move { receiver.recv().unwrap_or_default() })
    });
    opened
}

/// Answers the last picker and waits until the app has seen it.
fn choose(setup: &mut Setup, opened: &Choices, paths: &[&str]) -> (Choose, Option<PathBuf>) {
    let (what, start, sender) = opened.lock().unwrap().pop().unwrap();
    sender
        .send(paths.iter().map(PathBuf::from).collect())
        .unwrap();
    let started = Instant::now();
    loop {
        setup.harness.step();
        if !setup.harness.state().transfers.is_picking() {
            return (what, start);
        }
        assert!(started.elapsed() < Duration::from_secs(10), "no choice");
        sleep(Duration::from_millis(5));
    }
}

#[test]
fn upload_and_download_go_through_the_pickers() {
    let mut setup = files(home());
    let opened = fake_picker(&mut setup.harness);
    let download = |setup: &Setup| {
        let node = setup
            .harness
            .get_by_role_and_label(Role::Button, "Download");
        node.accesskit_node().is_disabled()
    };
    assert!(download(&setup), "nothing is selected");

    setup.click("Upload");
    assert!(download(&setup));
    // The upload goes to where the user was, also if they have moved on.
    setup.show(open_view(folder("/tmp", vec![file("x")])));
    let (what, start) = choose(&mut setup, &opened, &["a", "b"]);
    assert_eq!((what, start), (Choose::Files, None));
    let sources = vec![PathBuf::from("a"), PathBuf::from("b")];
    assert_eq!(setup.calls(), [Call::Upload(sources, path("/home/me"))]);

    setup.click("More ways to upload");
    setup.click("Upload a folder");
    let (what, _) = choose(&mut setup, &opened, &["dir"]);
    assert_eq!(what, Choose::Folder);
    let sources = vec![PathBuf::from("dir")];
    assert_eq!(setup.calls(), [Call::Upload(sources, path("/tmp"))]);

    setup.show(open_view(home()));
    setup.click_row("notes.txt");
    setup.row("big.bin").click_modifiers(CTRL);
    setup.settle();
    setup.click("Download");
    let (what, start) = choose(&mut setup, &opened, &["downloads"]);
    assert_eq!((what, start), (Choose::Destination, None));
    let sources = vec![path("/home/me/big.bin"), path("/home/me/notes.txt")];
    let folder = PathBuf::from("downloads");
    assert_eq!(setup.calls(), [Call::Download(sources, folder.clone())]);

    // Enter on a file downloads, and the picker starts where the last one went.
    setup.click_row("notes.txt");
    setup.key(Key::Enter);
    let (_, start) = choose(&mut setup, &opened, &[]);
    assert_eq!(start, Some(folder));
    assert_eq!(setup.calls(), []);
}

#[test]
fn a_choice_for_files_that_are_gone_is_dropped() {
    let mut setup = files(home());
    let opened = fake_picker(&mut setup.harness);
    setup.click("Upload");
    setup.show(FilesView::default());
    choose(&mut setup, &opened, &["a"]);
    assert_eq!(setup.calls(), []);

    // A new connection in the same tab, which may lead to another server.
    setup.show(open_view(home()));
    setup.click("Upload");
    let id = setup.id;
    let fake = Arc::new(FakeSession::new(Phase::Connected));
    fake.files.set_view(open_view(home()));
    let session = Active::new(Handle::Fake(Arc::clone(&fake)), "example.org", 22, "me");
    setup.harness.state_mut().tabs.replace(id, session);
    choose(&mut setup, &opened, &["a"]);
    assert_eq!(setup.calls(), []);
    assert_eq!(fake.files.take_calls(), []);

    setup.fake = fake;
    press(&mut setup.harness, CTRL_SHIFT, Key::F);
    setup.settle();
    assert!(setup.is_open());
    setup.click("Upload");
    setup.harness.state_mut().close_tab(id);
    setup.settle();
    choose(&mut setup, &opened, &["a"]);
    assert_eq!(setup.calls(), []);
}

/// A dropped file whose content must not be read.
#[derive(Debug)]
struct Dropped(PathBuf);

impl DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        panic!("the app must not read a dropped file");
    }
}

fn drop_file(setup: &mut Setup) {
    let file = Arc::new(Dropped(PathBuf::from("dropped")));
    setup.harness.input_mut().dropped_files.push(file);
    setup.harness.step();
    setup.harness.input_mut().dropped_files.clear();
    setup.settle();
}

#[test]
fn dropped_files_are_uploaded_only_into_a_visible_folder() {
    let mut setup = connected(LARGE);
    drop_file(&mut setup);
    assert_eq!(setup.calls(), []);

    let mut setup = files(home());
    let hovered = HoveredFile {
        path: Some("dropped".into()),
        ..HoveredFile::default()
    };
    setup.harness.input_mut().hovered_files.push(hovered);
    // egui draws all the time while files hover.
    setup.harness.run_steps(3);
    assert!(setup.has("Drop to upload here"));
    setup.harness.input_mut().hovered_files.clear();
    drop_file(&mut setup);
    let upload = Call::Upload(vec!["dropped".into()], path("/home/me"));
    assert_eq!(setup.calls(), [upload]);

    // Not behind a dialog.
    setup.click_row("docs");
    setup.key(Key::Delete);
    assert!(!setup.has("Drop to upload here"));
    drop_file(&mut setup);
    assert_eq!(setup.calls(), []);
    setup.key(Key::Escape);

    // Not on another screen, and not into a closed panel.
    setup.held(CTRL, Key::Comma);
    drop_file(&mut setup);
    setup.held(CTRL, Key::Tab);
    setup.held(CTRL_SHIFT, Key::F);
    assert!(!setup.is_open());
    assert!(!setup.has("Drop to upload here"));
    drop_file(&mut setup);
    assert_eq!(setup.calls(), []);
}

#[test]
fn every_state_of_a_transfer_is_shown() {
    let mut setup = files(home());
    assert!(!setup.has_button("Clear"));
    let mut failed = transfer(6, TransferState::Failed(Arc::new(SftpError::TimedOut)));
    failed.notes = vec![Arc::new(Note::LinkSkipped("a/b".into()))];
    failed.more_notes = 2;

    for (state, texts) in [
        (TransferState::Waiting, &["Waiting"][..]),
        (TransferState::Preparing, &["Preparing"]),
        (
            TransferState::Running,
            &["3 of 12 files", "12 MB of 40 MB", "3.4 MB/s", "2 min left"],
        ),
        (TransferState::Done, &["Done"]),
        (TransferState::Canceled, &["Canceled"]),
    ] {
        let over = state.is_over();
        setup.transfers(vec![transfer(1, state.clone())]);
        for text in texts {
            assert!(setup.has(text), "{state:?}: {text}");
        }
        assert_eq!(setup.has_button("Cancel file1"), !over, "{state:?}");
        assert_eq!(setup.has_button("Clear"), over, "{state:?}");
    }

    setup.transfers(vec![transfer(1, TransferState::Running)]);
    setup.click("Cancel file1");
    assert_eq!(setup.calls(), [Call::Cancel(TransferId::from(1))]);

    setup.transfers(vec![failed]);
    assert!(setup.has("The server did not answer in time."));
    assert!(!setup.has("was left out"));
    let notes = setup.harness.get_by_label("3 notes");
    notes.scroll_to_me();
    setup.settle();
    setup.click("3 notes");
    assert!(setup.has("the link a/b was left out"));
    assert!(setup.has("and 2 more"));
    setup.click("Clear");
    assert_eq!(setup.calls(), [Call::ClearFinished]);
    assert!(!setup.has("did not answer"));
}

#[test]
fn the_active_transfers_come_first_and_then_the_latest() {
    let mut setup = files(home());
    setup.transfers(vec![
        transfer(1, TransferState::Done),
        transfer(2, TransferState::Canceled),
        transfer(3, TransferState::Running),
        transfer(4, TransferState::Waiting),
    ]);
    let tops: Vec<_> = ["file3", "file4", "file2", "file1"]
        .map(|label| setup.harness.get_by_label(label).rect().top())
        .to_vec();
    assert!(tops.is_sorted_by(|a, b| a < b), "{tops:?}");
}

fn exists(has_more: bool) -> Arc<Question> {
    Arc::new(Question::Exists {
        place: "/home/me/notes.txt".into(),
        old: (Some(10), None),
        new: (Some(2000), Some(UNIX_EPOCH)),
        has_more,
    })
}

fn unusable() -> Arc<Question> {
    Arc::new(Question::UnusableName {
        name: "a:b".into(),
        suggestion: LocalName::new("a_b").unwrap(),
        has_more: true,
    })
}

#[test]
fn the_question_about_an_existing_file_takes_every_answer() {
    let mut setup = files(home());
    for (button, for_all, answer) in [
        ("Cancel", false, Answer::Cancel),
        ("Skip", false, Answer::Skip { for_all: false }),
        ("Skip", true, Answer::Skip { for_all: true }),
        ("Replace", false, Answer::Replace { for_all: false }),
        ("Replace", true, Answer::Replace { for_all: true }),
    ] {
        setup.transfers(vec![transfer(1, TransferState::Asking(exists(true)))]);
        assert!(shows_heading(&setup.harness, "Replace notes.txt?"));
        assert!(setup.has("Existing file") && setup.has("New file"));
        assert!(setup.has("10 B") && setup.has("2.0 kB") && setup.has("Unknown"));
        assert!(
            setup
                .harness
                .get_by_role_and_label(Role::Button, "Cancel")
                .is_focused()
        );
        if for_all {
            setup
                .harness
                .get_by_role_and_label(Role::CheckBox, "Do this for all")
                .click();
            setup.settle();
        }
        setup.click(button);
        let expected = Call::Answer(TransferId::from(1), answer);
        assert_eq!(setup.calls(), [expected], "{button} {for_all}");
        assert!(!setup.has_dialog());
        assert!(setup.list_focused());
    }

    // Escape cancels, and there is no box for a single file.
    setup.transfers(vec![transfer(1, TransferState::Asking(exists(false)))]);
    assert!(!setup.has("Do this for all"));
    setup.key(Key::Escape);
    let expected = Call::Answer(TransferId::from(1), Answer::Cancel);
    assert_eq!(setup.calls(), [expected]);
}

#[test]
fn the_question_about_an_unusable_name() {
    let mut setup = files(home());
    let asking = || vec![transfer(1, TransferState::Asking(unusable()))];
    let save = |setup: &Setup| {
        let node = setup.harness.get_by_role_and_label(Role::Button, "Save");
        !node.accesskit_node().is_disabled()
    };
    let answered = |setup: &Setup, answer| {
        assert_eq!(setup.calls(), [Call::Answer(TransferId::from(1), answer)]);
    };

    setup.transfers(asking());
    assert!(
        setup
            .harness
            .get_by_role_and_label(Role::Button, "Cancel")
            .is_focused()
    );
    let field = |setup: &Setup| {
        let harness = &setup.harness;
        let node = harness.get_by_role_and_label(Role::TextInput, NAME_FIELD);
        node.value().unwrap_or_default()
    };
    assert_eq!(field(&setup), "a_b");
    assert!(save(&setup));
    setup.click("Save");
    let name = LocalName::new("a_b").unwrap();
    answered(
        &setup,
        Answer::SaveAs {
            name,
            for_all: false,
        },
    );

    setup.transfers(asking());
    setup
        .harness
        .get_by_role_and_label(Role::TextInput, NAME_FIELD)
        .click();
    setup.settle();
    setup.held(CTRL, Key::A);
    setup
        .harness
        .input_mut()
        .events
        .push(Event::Text("a/b".into()));
    setup.settle();
    assert!(!save(&setup));
    // Skipping stays possible.
    setup
        .harness
        .get_by_role_and_label(Role::CheckBox, "Do this for all")
        .click();
    setup.settle();
    setup.click("Skip");
    answered(&setup, Answer::Skip { for_all: true });

    setup.transfers(asking());
    setup
        .harness
        .get_by_role_and_label(Role::TextInput, NAME_FIELD)
        .click();
    setup.settle();
    setup.held(CTRL, Key::A);
    setup
        .harness
        .input_mut()
        .events
        .push(Event::Text("other".into()));
    setup.settle();
    setup.key(Key::Enter);
    let name = LocalName::new("other").unwrap();
    answered(
        &setup,
        Answer::SaveAs {
            name,
            for_all: false,
        },
    );

    // A name can be pasted, and does not go to the shell behind the question.
    setup.transfers(asking());
    setup
        .harness
        .get_by_role_and_label(Role::TextInput, NAME_FIELD)
        .click();
    setup.settle();
    setup.held(CTRL, Key::A);
    super::session::paste(&mut setup.harness, "pasted");
    assert_eq!(field(&setup), "pasted");
    assert_eq!(setup.fake.take_sent(), b"");
    setup.click("Skip");
    answered(&setup, Answer::Skip { for_all: false });

    setup.transfers(asking());
    setup.click("Cancel");
    answered(&setup, Answer::Cancel);
}

/// A transfer can ask at any moment, also while the user types or clicks.
#[test]
fn a_question_that_comes_up_by_itself_takes_no_answer_at_once() {
    let dir = config_dir();
    let config = dir.path().to_owned();
    // Short steps, so that half a second takes many.
    let mut harness = egui_kittest::Harness::builder()
        .with_size(LARGE)
        .with_step_dt(0.02)
        .build_eframe(move |cc| {
            let secrets = Arc::new(cairn_core::secrets::MemoryStore::default());
            let platform = Platform::Windows;
            crate::app::CairnApp::new(&cc.egui_ctx, &config, None, secrets, platform).unwrap()
        });
    let fake = attach(&mut harness, Phase::Connected);
    harness.run();
    let asking = TransferState::Asking(exists(false));
    fake.files.set_transfers(vec![transfer(1, asking)]);
    harness.step();
    harness.step();
    assert!(shows_heading(&harness, "Replace notes.txt?"));
    let replace = |harness: &App| {
        let button = harness.get_by_role_and_label(Role::Button, "Replace");
        button.click();
    };

    replace(&harness);
    harness.key_press(Key::Enter);
    harness.key_press(Key::Escape);
    harness.run_steps(12);
    assert_eq!(fake.files.take_calls(), []);
    assert!(harness.state().dialog.is_some());

    harness.run_steps(30);
    replace(&harness);
    harness.run_steps(5);
    let answer = Answer::Replace { for_all: false };
    let expected = Call::Answer(TransferId::from(1), answer);
    assert_eq!(fake.files.take_calls(), [expected]);
}

#[test]
fn a_hidden_tab_that_asks_is_marked_and_opens_no_dialog() {
    let mut setup = files(home());
    attach(&mut setup.harness, Phase::Connected);
    setup.settle();
    let description = |setup: &Setup| {
        let tab = setup
            .harness
            .get_by_role_and_label(Role::Tab, "me@example.org");
        tab.accesskit_node().description()
    };

    setup.transfers(vec![transfer(1, TransferState::Running)]);
    assert_eq!(description(&setup).as_deref(), Some("copying files"));
    setup.transfers(vec![transfer(1, TransferState::Asking(exists(false)))]);
    assert_eq!(description(&setup).as_deref(), Some("needs an answer"));
    assert!(!setup.has_dialog());

    setup.held(CTRL, Key::Tab);
    setup.settle();
    assert!(shows_heading(&setup.harness, "Replace notes.txt?"));
    assert_eq!(setup.calls(), []);

    // The questions of the login come first.
    setup.fake.set_phase(question());
    setup.settle();
    assert!(shows_heading(&setup.harness, "Password for me@example.org"));

    setup.fake.set_phase(Phase::Connected);
    setup.transfers(vec![transfer(1, TransferState::Done)]);
    assert_eq!(description(&setup), None);
}

/// Returns whether the window would close.
fn close_window(setup: &mut Setup) -> bool {
    let input = setup.harness.input_mut();
    let root = input.viewports.entry(ViewportId::ROOT).or_default();
    root.events.push(ViewportEvent::Close);
    setup.harness.step();
    let commands = &setup.harness.output().viewport_output[&ViewportId::ROOT].commands;
    let closes = !commands.contains(&ViewportCommand::CancelClose);
    if let Some(root) = setup
        .harness
        .input_mut()
        .viewports
        .get_mut(&ViewportId::ROOT)
    {
        root.events.clear();
    }
    setup.settle();
    closes
}

#[test]
fn closing_a_tab_that_copies_asks_first() {
    let mut setup = files(home());
    let running = || {
        vec![
            transfer(1, TransferState::Running),
            transfer(2, TransferState::Waiting),
            transfer(3, TransferState::Done),
        ]
    };
    setup.transfers(running());
    let text = "2 transfers are not done. They stop, and what is not complete is removed.";
    let ways: [fn(&mut Setup); 4] = [
        |setup| setup.click("Close me@example.org"),
        |setup| {
            let tab = setup
                .harness
                .get_by_role_and_label(Role::Tab, "me@example.org");
            let center = tab.rect().center();
            for pressed in [true, false] {
                setup.harness.input_mut().events.push(Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Middle,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
            }
            setup.settle();
        },
        |setup| setup.held(CTRL_SHIFT, Key::W),
        |setup| setup.click("Disconnect"),
    ];
    for way in ways {
        way(&mut setup);
        assert!(shows_heading(&setup.harness, "Close me@example.org?"));
        assert!(setup.has(text));
        setup.key(Key::Enter);
        assert!(!setup.has_dialog());
        assert!(setup.harness.state().tabs.get(setup.id).is_some());
    }

    // The shell ends while the files are still being copied.
    setup
        .fake
        .set_phase(Phase::Finishing("The shell ended.".into()));
    setup.settle();
    assert!(setup.has_button("Files") && !setup.has_button("Disconnect"));
    setup.click("Files");
    setup.click("Files");
    assert!(setup.is_open());
    setup.click("Close");
    assert!(setup.has_dialog());
    setup.click("Close tab");
    assert!(setup.harness.state().tabs.is_empty());
}

#[test]
fn closing_the_window_counts_transfers() {
    let mut setup = files(home());
    setup.transfers(vec![transfer(1, TransferState::Running)]);
    assert!(!close_window(&mut setup));
    assert!(setup.has(
        "1 shell is still running. It ends if you close the window. 1 transfer is not done. \
         It stops, and what is not complete is removed."
    ));
    setup.click("Cancel");

    // Without a shell, the transfers alone are reason to ask.
    setup
        .fake
        .set_phase(Phase::Finishing("The shell ended.".into()));
    setup.settle();
    assert!(!close_window(&mut setup));
    assert!(!setup.has("shell is still running"));
    assert!(setup.has("1 transfer is not done."));
    setup.click("Cancel");

    setup.transfers(vec![transfer(1, TransferState::Done)]);
    assert!(close_window(&mut setup));
}

#[test]
fn after_the_shell_only_the_transfers_are_left() {
    let mut setup = files(home());
    setup.transfers(vec![transfer(1, TransferState::Done)]);
    setup.fake.set_phase(Phase::Over("The shell ended.".into()));
    setup.show(FilesView::default());
    assert!(setup.is_open() && setup.has("file1"));
    assert!(!setup.has_button("Upload"));
    assert!(setup.rows().is_empty());
    setup.click("Files");
    assert!(!setup.is_open() && !setup.has_button("Files"));
}

#[test]
fn the_terminal_is_never_covered_and_nothing_is_too_wide() {
    for size in [WINDOW, LARGE] {
        let mut setup = connected(size);
        setup.held(CTRL_SHIFT, Key::F);
        let long = "a very long name ".repeat(20);
        let mut view = open_view(folder("/home/me", vec![file(&long), file("b")]));
        view.problem = Some(Arc::new(SftpError::NotFound {
            path: "/long".repeat(60),
        }));
        setup.show(view);
        setup.transfers(vec![
            transfer(1, TransferState::Running),
            transfer(2, TransferState::Done),
        ]);

        for label in [
            "Upload",
            "Download",
            "New folder",
            "Show hidden files",
            "Clear",
        ] {
            let rect = setup.harness.get_by_label(label).rect();
            assert!(rect.right() <= size[0], "{size:?} {label}: {rect:?}");
            assert!(rect.bottom() <= size[1], "{size:?} {label}: {rect:?}");
        }
        for node in setup.harness.query_all_by_role(Role::ListBoxOption) {
            assert!(node.rect().right() <= size[0], "{size:?}");
        }
        let terminal = setup.harness.get_by_role(Role::Terminal).rect();
        let up = setup.harness.get_by_label("Up").rect();
        assert!(
            terminal.bottom() <= up.top(),
            "{size:?}: {terminal:?} {up:?}"
        );
        assert!(setup.fake.terminal().size().rows() >= 3, "{size:?}");

        // Dragged as far as it goes, the terminal keeps three lines.
        let from = egui::pos2(up.center().x, up.top() - 9.0);
        for to in [0.0, size[1]] {
            let from = egui::pos2(from.x, terminal_bottom(&setup));
            setup.harness.drag_at(from);
            setup.harness.step();
            setup.harness.hover_at(egui::pos2(from.x, to));
            setup.harness.step();
            setup.harness.drop_at(egui::pos2(from.x, to));
            setup.settle();
            let rows = setup.fake.terminal().size().rows();
            assert!(rows >= 3, "{size:?} dragged to {to}: {rows}");
            let up = setup.harness.get_by_label("Up").rect();
            assert!(terminal_bottom(&setup) <= up.top(), "{size:?} {to}");
        }
    }
}

fn terminal_bottom(setup: &Setup) -> f32 {
    setup.harness.get_by_role(Role::Terminal).rect().bottom()
}

fn many(count: usize) -> Arc<Folder> {
    let entries = (0..count).map(|n| file(&format!("f{n:06}"))).collect();
    folder("/x", entries)
}

#[test]
fn a_hundred_thousand_entries_lay_out_only_the_rows_in_view() {
    let mut setup = files(many(100_000));
    let shown = setup.rows();
    assert!(shown.len() < 40, "{}", shown.len());
    assert_eq!(shown[0], "f000000");

    setup.key(Key::End);
    let shown = setup.rows();
    assert!(shown.len() < 40, "{}", shown.len());
    assert_eq!(shown.last().map(String::as_str), Some("f099999"));
    assert_eq!(setup.selected(), ["f099999"]);
    setup.held(Modifiers::SHIFT, Key::Home);
    assert!(setup.has_button("Download"));
    assert_eq!(setup.rows()[0], "f000000");
}

/// ```text
/// cargo test --release -p cairn-app frame_time_with_10000 -- --ignored --nocapture
/// ```
#[test]
#[ignore = "a measurement"]
fn frame_time_with_10000_entries() {
    for size in [WINDOW, LARGE] {
        let mut setup = connected(size);
        setup.held(CTRL_SHIFT, Key::F);
        setup.show(open_view(many(10_000)));
        setup.held(CTRL, Key::A);
        let mut times: Vec<Duration> = (0..300)
            .map(|_| {
                let started = Instant::now();
                setup.harness.step();
                let shapes = setup.harness.output().shapes.clone();
                let ppp = setup.harness.ctx.pixels_per_point();
                std::hint::black_box(setup.harness.ctx.tessellate(shapes, ppp));
                started.elapsed()
            })
            .collect();
        times.sort();
        println!(
            "{size:?}: frame median {:?}, 99th percentile {:?}",
            times[150], times[297]
        );
        assert!(matches!(setup.harness.state().screen, Screen::Tab(_)));
    }
}
