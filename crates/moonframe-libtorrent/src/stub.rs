//! This build has no libtorrent: the engine says so.

use crate::{FileInfo, PeerInfo, Settings, Status, TrackerInfo};

const MISSING: &str =
    "this build has no libtorrent: install libtorrent-rasterbar 2.x and build again";

pub struct Engine;

impl Engine {
    pub fn new(_settings: &Settings) -> Result<Self, String> {
        Err(MISSING.to_owned())
    }

    pub fn version() -> String {
        String::new()
    }

    pub fn apply(&mut self, _settings: &Settings) {}

    pub fn add_magnet(
        &mut self,
        _uri: &str,
        _save_path: &str,
        _paused: bool,
    ) -> Result<String, String> {
        Err(MISSING.to_owned())
    }

    pub fn add_torrent(
        &mut self,
        _: &[u8],
        _: &str,
        _: bool,
        _: bool,
        _: bool,
    ) -> Result<String, String> {
        Err(MISSING.to_owned())
    }

    pub fn check_then_stop(&mut self, _hash: &str) -> bool {
        false
    }

    pub fn remove(&mut self, _hash: &str, _delete_files: bool) -> bool {
        false
    }

    pub fn pause(&mut self, _hash: &str) -> bool {
        false
    }

    pub fn resume(&mut self, _hash: &str) -> bool {
        false
    }

    pub fn reannounce(&mut self, _hash: &str) -> bool {
        false
    }

    pub fn recheck(&mut self, _hash: &str) -> bool {
        false
    }

    pub fn set_file_priority(&mut self, _hash: &str, _index: i32, _priority: i32) -> bool {
        false
    }

    pub fn statuses(&self) -> Vec<Status> {
        Vec::new()
    }

    pub fn trackers(&self, _hash: &str) -> Vec<TrackerInfo> {
        Vec::new()
    }

    pub fn files(&self, _hash: &str) -> Vec<FileInfo> {
        Vec::new()
    }

    pub fn peers(&self, _hash: &str) -> Vec<PeerInfo> {
        Vec::new()
    }

    pub fn poll(&mut self) -> Vec<String> {
        Vec::new()
    }

    pub fn save_changed(&mut self) {}

    pub fn listen_error(&self) -> String {
        String::new()
    }

    pub fn external_address(&self) -> String {
        String::new()
    }
}
