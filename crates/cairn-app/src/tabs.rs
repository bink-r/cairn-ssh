//! The open tabs. Each is a session with its own view; which one is on screen is
//! up to the app.

use crate::screens::connect::ConnectForm;
use crate::screens::files::FilesPanel;
use crate::session::Active;
use crate::terminal_view::TerminalView;

/// Identifies a tab for as long as the app runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabId(u64);

/// A session and what belongs to it on screen.
pub struct Tab {
    id: TabId,
    pub session: Active,
    pub view: TerminalView,
    /// The files of the server, below the terminal.
    pub files: FilesPanel,
    /// Text for this session that waits for the user to confirm it.
    pub pending_paste: Option<String>,
    /// What was typed to connect without saving, without the secrets.
    pub form: Option<ConnectForm>,
    /// Tells tabs with the same label apart. The first one has 1.
    number: usize,
}

impl Tab {
    pub fn id(&self) -> TabId {
        self.id
    }

    /// The name on the tab. It never holds anything that the server sent, which
    /// could imitate another server.
    pub fn name(&self) -> String {
        let label = self.session.label();
        match self.number {
            1 => label,
            number => format!("{label} ({number})"),
        }
    }
}

/// The tabs, from left to right.
#[derive(Default)]
pub struct Tabs {
    list: Vec<Tab>,
    opened: u64,
}

impl Tabs {
    /// Adds a tab on the right.
    pub fn open(&mut self, session: Active, form: Option<ConnectForm>) -> TabId {
        self.opened += 1;
        let id = TabId(self.opened);
        let number = self.free_number(&session.label());
        self.list.push(Tab {
            id,
            session,
            view: TerminalView::default(),
            files: FilesPanel::default(),
            pending_paste: None,
            form,
            number,
        });
        id
    }

    /// Puts another session in a tab and returns the old one.
    pub fn replace(&mut self, id: TabId, session: Active) -> Option<Active> {
        let label = session.label();
        let same = self.get(id)?.session.label() == label;
        let number = (!same).then(|| self.free_number(&label));
        let tab = self.get_mut(id)?;
        tab.number = number.unwrap_or(tab.number);
        tab.view = TerminalView::default();
        tab.files = FilesPanel::default();
        tab.pending_paste = None;
        Some(std::mem::replace(&mut tab.session, session))
    }

    /// Takes a tab out.
    pub fn remove(&mut self, id: TabId) -> Option<Tab> {
        let index = self.position(id)?;
        Some(self.list.remove(index))
    }

    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.list.iter().find(|tab| tab.id == id)
    }

    pub fn get_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.list.iter_mut().find(|tab| tab.id == id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Tab> {
        self.list.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Tab> {
        self.list.iter_mut()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The tab to show once `id` is closed: the one to the right, else the one to
    /// the left.
    pub fn neighbor(&self, id: TabId) -> Option<TabId> {
        let index = self.position(id)?;
        let left = || index.checked_sub(1).and_then(|left| self.list.get(left));
        self.list.get(index + 1).or_else(left).map(Tab::id)
    }

    /// The tab after `from`, or before it. It goes round at the ends. Without a
    /// tab to start from it is the first, or the last.
    pub fn step(&self, from: Option<TabId>, forward: bool) -> Option<TabId> {
        let count = self.list.len();
        let index = match from.and_then(|id| self.position(id)) {
            Some(index) if forward => (index + 1) % count,
            Some(0) => count - 1,
            Some(index) => index - 1,
            None if forward => 0,
            None => count.checked_sub(1)?,
        };
        self.list.get(index).map(Tab::id)
    }

    fn position(&self, id: TabId) -> Option<usize> {
        self.list.iter().position(|tab| tab.id == id)
    }

    /// The lowest number that no tab with this label has.
    fn free_number(&self, label: &str) -> usize {
        let taken: Vec<usize> = self
            .list
            .iter()
            .filter(|tab| tab.session.label() == label)
            .map(|tab| tab.number)
            .collect();
        (1..).find(|number| !taken.contains(number)).unwrap_or(1)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::session::fake::FakeSession;
    use crate::session::{Handle, Phase};

    fn session(host: &str) -> Active {
        let fake = Arc::new(FakeSession::new(Phase::Connected));
        Active::new(Handle::Fake(fake), host, 22, "me")
    }

    fn open(tabs: &mut Tabs, host: &str) -> TabId {
        tabs.open(session(host), None)
    }

    fn names(tabs: &Tabs) -> Vec<String> {
        tabs.iter().map(Tab::name).collect()
    }

    #[test]
    fn tabs_with_the_same_label_keep_their_numbers() {
        let mut tabs = Tabs::default();
        let first = open(&mut tabs, "a");
        open(&mut tabs, "b");
        let second = open(&mut tabs, "a");
        open(&mut tabs, "a");
        assert_eq!(names(&tabs), ["me@a", "me@b", "me@a (2)", "me@a (3)"]);

        // No tab changes its name because another one is closed.
        tabs.remove(first);
        assert_eq!(names(&tabs), ["me@b", "me@a (2)", "me@a (3)"]);
        open(&mut tabs, "a");
        assert_eq!(names(&tabs), ["me@b", "me@a (2)", "me@a (3)", "me@a"]);

        tabs.replace(second, session("a"));
        assert_eq!(names(&tabs), ["me@b", "me@a (2)", "me@a (3)", "me@a"]);
        tabs.replace(second, session("b"));
        assert_eq!(names(&tabs), ["me@b", "me@b (2)", "me@a (3)", "me@a"]);
    }

    #[test]
    fn walks_round_and_closes_to_the_right() {
        let mut tabs = Tabs::default();
        assert_eq!(tabs.step(None, true), None);
        assert_eq!(tabs.step(None, false), None);

        let [a, b, c] = ["a", "b", "c"].map(|host| open(&mut tabs, host));
        for (from, forward, to) in [
            (Some(a), true, b),
            (Some(c), true, a),
            (Some(b), false, a),
            (Some(a), false, c),
            (None, true, a),
            (None, false, c),
        ] {
            assert_eq!(tabs.step(from, forward), Some(to), "{from:?} {forward}");
        }

        assert_eq!(tabs.neighbor(a), Some(b));
        assert_eq!(tabs.neighbor(c), Some(b));
        tabs.remove(b);
        tabs.remove(c);
        assert_eq!(tabs.neighbor(a), None);
        assert_eq!(tabs.step(Some(a), true), Some(a));
        assert_eq!(tabs.step(Some(a), false), Some(a));
        // A tab that is gone is no place to start from.
        assert_eq!(tabs.neighbor(b), None);
        assert_eq!(tabs.step(Some(b), true), Some(a));
    }
}
