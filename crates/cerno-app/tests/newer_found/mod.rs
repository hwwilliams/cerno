//! A newer version for the Update dialog to offer, for the dialogs' speed test and the soak test.

use std::collections::HashMap;

use cerno_app::update::FOUND;

/// The version the Update dialog offers. Nothing downloads it.
pub const NEWER: &str = "99.0.0";

/// eframe's storage, held in memory. It tells the window that a newer version is out, so the
/// Update dialog can open.
pub struct Memory(HashMap<String, String>);

impl eframe::Storage for Memory {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.to_owned(), value);
    }
    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }
    fn flush(&mut self) {}
}

/// The storage of a Cerno that found the version `NEWER`, whose release notes are `changes`.
pub fn newer_found(changes: &str) -> Memory {
    let release = cerno_update::Release {
        version: cerno_update::Version::parse(NEWER).unwrap(),
        page: "https://example.com/release".into(),
        changes: changes.into(),
        files: Vec::new(),
    };
    Memory(HashMap::from([(
        FOUND.to_owned(),
        cerno_update::Newer::from(release).to_json(),
    )]))
}
