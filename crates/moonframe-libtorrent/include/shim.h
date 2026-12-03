// Riptide's bridge to libtorrent-rasterbar 2.x: one session, the few calls
// the app needs, and plain structs back (see src/lib.rs for the Rust side).
#pragma once

#include <memory>
#include <string>
#include <vector>

#include "rust/cxx.h"

#include <libtorrent/session.hpp>

namespace riptide {

struct Settings;
struct Status;
struct TrackerInfo;
struct FileInfo;
struct PeerInfo;

class Session {
public:
    explicit Session(Settings const& settings);
    ~Session();

    void apply(Settings const& settings);
    rust::String add_magnet(rust::Str uri, rust::Str save_path, bool paused);
    rust::String add_torrent(rust::Slice<const uint8_t> bytes, rust::Str save_path, bool paused, bool skip_check, bool sequential);
    bool remove(rust::Str hash, bool delete_files);
    bool pause(rust::Str hash);
    bool resume(rust::Str hash);
    bool reannounce(rust::Str hash);
    bool recheck(rust::Str hash);
    bool set_file_priority(rust::Str hash, int32_t index, int32_t priority);
    rust::Vec<Status> statuses() const;
    rust::Vec<TrackerInfo> trackers(rust::Str hash) const;
    rust::Vec<FileInfo> files(rust::Str hash) const;
    rust::Vec<PeerInfo> peers(rust::Str hash) const;
    // Handles alerts: writes resume data, and returns what went wrong.
    rust::Vec<rust::String> poll();
    // Asks every torrent that changed to save its resume data.
    void save_changed();
    // Saves every torrent's resume data and waits for it (on quit).
    void save_all();
    rust::String listen_error() const;

private:
    lt::torrent_handle find(rust::Str hash) const;
    void write_resume(lt::add_torrent_params const& params);
    void load_resume();

    std::unique_ptr<lt::session> session_;
    std::string state_dir_;
    std::string listen_error_;
};

std::unique_ptr<Session> new_session(Settings const& settings);
rust::String libtorrent_version();

} // namespace riptide
