//! The Luau side of moonframe. Luau modules describe the whole window: an
//! app folder holds `main.luau`, the shell that lays out the window, and
//! `mods/<name>/main.luau`, extensions the shell places by name or by region.
//! Each module returns `mod { init, update, view }`; `view` returns a tree of
//! plain tables that [`Node`] checks, so the app draws data and never calls
//! Lua while painting.
//!
//! ```lua
//! return mod {
//!   region = "left",
//!   init = function(previous) return previous or { count = 0 } end,
//!   update = function(state, msg)
//!     if msg == "add" then state.count += 1 end
//!   end,
//!   view = function(state, app)
//!     return ui.panel { title = "Counter", grow = true,
//!       ui.text(`Clicked {state.count} times`),
//!       ui.button { "Add", msg = "add" },
//!     }
//!   end,
//! }
//! ```
//!
//! Nothing here touches GPUI, files outside the app folder, or the network.

#[macro_use]
mod tokens;

// keep-sorted start
mod component;
mod data;
mod diagnostic;
pub mod entries;
mod error;
mod keys;
mod menus;
mod module;
mod node;
mod peaks;
pub mod perf;
mod persist;
mod pick_report;
mod read;
mod request;
mod roots;
mod schema;
mod scroll_follow;
mod style;
mod view_access;
mod vm;
mod window;
pub mod words;
mod workspace;
// keep-sorted end

pub use {
    component::{Component, Demo, catalogue},
    data::{Data, ListSource, SharedList},
    diagnostic::{ViewDiagnostic, ViewLevel},
    error::Error,
    keys::{Chord, Keys, Pressed},
    menus::{About, AppMenu, MenuCommand, MenuEntry},
    module::Meta,
    node::*,
    persist::Persist,
    pick_report::{PickReport, Sends},
    read::MAX_DOCUMENT,
    request::{
        APP, AccessibilityRequest, AllowFiles, AllowHttp, AppIcon, Appearance, Awake, Capture,
        Captured, CornerAt, CornerRequest, Devtools, DevtoolsPlace, Dock, Edit, EditChange,
        FrontApp, FrontSelection, Guard, Hotkey, ICON_TYPES, MAX_SELECTION, MAX_SOURCE, MAX_ZOOM,
        MIN_ZOOM, Notification, Paper, Pdf, PdfSource, Pick, PickBlock, PickKind, PickedBlock,
        Request, SOUND_TYPES, ScratchWindow, Selected, SelectionRequest, Share, Sound, Splice,
        StatusEntry, StatusIcon, StatusItem, StatusLook, TextOf, TextRequest, WindowRequest,
        public_address,
    },
    roots::{AppLayer, Roots, mod_name},
    schema::{
        ElementSchema, KeySchema, KeyType, SCHEMA_VERSION, Schema, StyleSchema, TokenSet, schema,
    },
    scroll_follow::{SCROLL_JITTER, ScrollFollow},
    style::{
        Case, Color, Corners, Curve, Font, Gradient, Look, MonoFont, Paint, Part, Resolved, Rules,
        Shade, Shadow, ShadowLayer, ShadowPreset, Sides, States, Style, Stylesheet, Token,
        Transition, TransitionKind,
    },
    view_access::{Acting, MAX_VIEW_NODES, ViewAct, ViewNode, ViewTree},
    vm::printable,
    window::{
        Chrome, Display, ModWindowSize, Platform, ScreenCorner, Titlebar, WindowPlace, WindowState,
    },
    workspace::{
        DEMO, DEVTOOLS, FEEDBACK, FEEDBACK_WINDOW, PROVIDER, SHELL, Slot, TOPIC, ViewContext,
        ViewDiagnostics, Workspace,
    },
};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
