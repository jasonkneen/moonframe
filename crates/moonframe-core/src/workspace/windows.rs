//! Window state for mods opened in windows of their own.

use super::*;

impl Workspace {
    /// Shares a mod's own window state with its view and the instances it
    /// draws, and tells those that subscribe to `app/window`. `None` closes
    /// that context, returning them to the main window's state, which they
    /// are told (its instances as they are drawn again there). Like its
    /// state, a mod's view is shared wherever it is mounted.
    pub fn set_mod_window(&mut self, name: &str, window: Option<WindowState>) {
        if name == SHELL || self.mod_windows.get(name).copied() == window {
            return;
        }
        let value = match window {
            Some(window) => {
                self.mod_windows.insert(name.to_owned(), window);
                window.data()
            },
            None => {
                self.mod_windows.remove(name);
                self.window.data()
            },
        };
        // Those drawing in it now; instances that come to it or leave it
        // hear as they are drawn again (`rehomed`).
        let deliveries: VecDeque<_> = self
            .deliveries(&format!("{APP_TOPIC}window"), &value)
            .into_iter()
            .filter(|(_, key, _)| {
                key == name
                    || self.instances.get(key).is_some_and(|mounted| {
                        window.is_some() && mounted.home.as_deref() == Some(name)
                    })
            })
            .collect();
        self.process(deliveries);
        self.settle();
    }

    /// The mod whose own window the module `key` draws in: itself, or for
    /// an instance the one its view last drew in (that of the module that
    /// draws it), as views take `app.window`; `None` in the main window.
    pub(crate) fn window_owner<'a>(&'a self, key: &'a str) -> Option<&'a str> {
        if self.mod_windows.contains_key(key) {
            return Some(key);
        }
        self.instances.get(key)?.home.as_deref()
    }

    /// `app/window` for each instance whose window changed as it was drawn
    /// (now drawn by a module in another window), with that window's state.
    pub(super) fn rehomed(&mut self) -> Vec<(String, String, Data)> {
        let moved: BTreeSet<String> = self
            .instances
            .iter_mut()
            .filter_map(|(key, mounted)| std::mem::take(&mut mounted.rehomed).then(|| key.clone()))
            .collect();
        if moved.is_empty() {
            return Vec::new();
        }
        let main = self.window.data();
        let homes: BTreeMap<String, Data> = moved
            .iter()
            .map(|key| {
                let state = self
                    .window_owner(key)
                    .and_then(|home| self.mod_windows.get(home))
                    .map_or_else(|| main.clone(), WindowState::data);
                (key.clone(), state)
            })
            .collect();
        let name = format!("{APP_TOPIC}window");
        self.deliveries(&name, &Data::Nil)
            .into_iter()
            .filter_map(|(topic, key, _)| {
                let value = homes.get(&key)?;
                Some((topic, key.clone(), messages::topic_message(&name, value)))
            })
            .collect()
    }
}
