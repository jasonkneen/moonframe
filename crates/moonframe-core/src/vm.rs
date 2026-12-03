//! The sandboxed Luau state each module runs in: only the safe standard
//! libraries, a memory limit, an instruction budget per call, and globals
//! frozen once `ui`, `mod`, `style`, `component`, `use`, and `log` are in
//! place.

use {
    crate::component::Library,
    mlua::{
        Lua, LuaOptions, StdLib, Value, Variadic, VmState,
        chunk::{Chunk, ChunkMode, Compiler},
    },
    std::{
        cell::{Cell, RefCell},
        collections::HashMap,
        rc::Rc,
    },
};

const PRELUDE: &str = include_str!("prelude.luau");

/// Luau's interrupt checks per call: one per loop iteration and call, roughly.
pub(crate) const INTERRUPTS: u64 = 10_000_000;
/// The memory a mod's state may use.
pub(crate) const MEMORY: usize = 64 * 1024 * 1024;

/// The memory a component instance, preview, or stylesheet may use. A view
/// may hold up to 256 instances, each a state of its own; at a mod's limit
/// they could take 16 GiB between them before any one ran out.
pub(crate) const SMALL_MEMORY: usize = 8 * 1024 * 1024;

/// Globals a module never gets: code loading, environments, and the
/// collector. `print` is replaced by `log`.
const REMOVED: &[&str] = &[
    "collectgarbage",
    "gcinfo",
    "getfenv",
    "loadstring",
    "newproxy",
    "print",
    "require",
    "setfenv",
];

#[derive(Debug, thiserror::Error)]
#[error("ran out of instructions; is there an endless loop?")]
struct OutOfInstructions;

/// Counts interrupt checks; reset before each call so each gets the whole
/// budget.
#[derive(Clone, Debug, Default)]
pub(crate) struct Meter(Rc<Cell<u64>>);

impl Meter {
    pub(crate) fn reset(&self) {
        self.0.set(0);
    }

    /// The checks used since the last [`reset`](Self::reset).
    pub(crate) fn used(&self) -> u64 {
        self.0.get()
    }
}

/// A sealed state for the module `name`, ready to load its source, with
/// `library`'s components to `use`, and `memory` bytes to use.
pub(crate) fn open(
    name: &str,
    meter: &Meter,
    library: &Library,
    memory: usize,
) -> mlua::Result<Lua> {
    let libs =
        StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::UTF8 | StdLib::BIT | StdLib::BUFFER;
    let lua = Lua::new_with(libs, LuaOptions::new())?;
    // Disable Luau fastcalls that handle userdata inline without bailing out
    // to our wrapped globals (`DataProxy` masquerades as a read-only table).
    lua.set_compiler(compiler());
    let globals = lua.globals();
    for removed in REMOVED {
        globals.raw_set(*removed, Value::Nil)?;
    }
    lua.set_memory_limit(memory)?;
    let count = meter.0.clone();
    lua.set_interrupt(move |_| {
        let used = count.get().saturating_add(1);
        count.set(used);
        if used > INTERRUPTS {
            return Err(mlua::Error::external(OutOfInstructions));
        }
        Ok(VmState::Continue)
    });

    // Install proxy-aware stdlib wrappers before evaluating `PRELUDE` so
    // `prelude.luau` helpers (`ui.memo`, `ui.diagram`, `element`) see them.
    crate::data::proxy::install(&lua, memory)?;

    // The prelude keeps this for itself and the global goes: `ui` stamps
    // each element with the line that built it, for the inspector.
    globals.raw_set(CALLER_LINE, caller_line(&lua, name)?)?;
    let (ui, define, style, component, send): (Value, Value, Value, Value, Value) =
        text(&lua, PRELUDE, "prelude").eval()?;
    globals.raw_set(CALLER_LINE, Value::Nil)?;
    globals.raw_set("ui", ui)?;
    globals.raw_set("mod", define)?;
    globals.raw_set("style", style)?;
    globals.raw_set("component", component)?;
    globals.raw_set("send", send)?;
    library.install(&lua)?;
    let prefix = format!("[{name}]");
    let log = lua.create_function(move |_, values: Variadic<Value>| {
        let line = values
            .iter()
            .map(|value| match value {
                // No more is copied out of Luau than a line can show.
                Value::String(text) => {
                    let bytes = text.as_bytes();
                    String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_LOG * 4)]).into_owned()
                },
                Value::Integer(value) => value.to_string(),
                Value::Number(value) => value.to_string(),
                Value::Boolean(value) => value.to_string(),
                Value::Nil => "nil".to_owned(),
                Value::UserData(ud) if ud.is::<crate::data::proxy::DataProxy>() => {
                    "table".to_owned()
                },
                other => other.type_name().to_owned(),
            })
            .collect::<Vec<_>>()
            .join(" ");
        eprintln!("{prefix} {}", printable(&line));
        Ok(())
    })?;
    globals.raw_set("log", log)?;
    meter.reset();
    lua.sandbox(true)?;
    Ok(lua)
}

const CALLER_LINE: &str = "__caller_line";
/// Frames looked through for the module's own code.
const MAX_FRAMES: usize = 64;

/// A function giving the line of the module `name`'s source that is running
/// further up the stack: where a `ui` call was made, or, from inside a
/// component, where the module used the component.
fn caller_line(lua: &Lua, name: &str) -> mlua::Result<mlua::Function> {
    let chunk = format!("={name}");
    lua.create_function(move |lua, ()| {
        for level in 1..MAX_FRAMES {
            let frame = lua.inspect_stack(level, |debug| {
                let ours = debug.source().source.as_deref() == Some(chunk.as_str());
                ours.then(|| debug.current_line()).flatten()
            });
            match frame {
                // Past the bottom of the stack.
                None => return Ok(None),
                Some(Some(line)) => return Ok(i64::try_from(line).ok()),
                Some(None) => {},
            }
        }
        Ok(None)
    })
}

/// Longer log lines are cut.
const MAX_LOG: usize = 4096;

/// A log line safe for a terminal: control characters, which could move the
/// cursor or rewrite earlier output, become `?`, and the line is capped.
pub fn printable(line: &str) -> String {
    line.chars()
        .take(MAX_LOG)
        .map(|char| match char {
            '\t' => char,
            char if char.is_control() => '?',
            char => char,
        })
        .collect()
}

/// The compiler every state uses. It leaves out the Luau fastcalls that
/// handle userdata inline without bailing out to our wrapped globals
/// (`DataProxy` masquerades as a read-only table).
fn compiler() -> Compiler {
    Compiler::new().set_disabled_builtins(vec![
        "getmetatable".to_owned(),
        "rawequal".to_owned(),
        "type".to_owned(),
        "typeof".to_owned(),
    ])
}

/// Sources whose bytecode is kept; past it, the cache starts over.
const MAX_COMPILED: usize = 512;

thread_local! {
    /// Bytecode by the source text it was compiled from, with [`compiler`]:
    /// every state compiles the prelude, and every instance of a mod its
    /// file, so a tab switch would compile both again.
    static COMPILED: RefCell<HashMap<String, Rc<[u8]>>> = RefCell::new(HashMap::new());
}

/// `source`'s bytecode, compiled once; `None` when it does not compile, so
/// the error comes from loading the text as before.
fn compiled(source: &str) -> Option<Rc<[u8]>> {
    COMPILED.with_borrow_mut(|cache| {
        if let Some(bytecode) = cache.get(source) {
            return Some(bytecode.clone());
        }
        let bytecode: Rc<[u8]> = compiler().compile(source).ok()?.into();
        if cache.len() >= MAX_COMPILED {
            cache.clear();
        }
        cache.insert(source.to_owned(), bytecode.clone());
        Some(bytecode)
    })
}

/// A table of globals for one chunk: it reads the shared ones, and what it
/// assigns stays its own.
pub(crate) fn own_globals(lua: &Lua) -> mlua::Result<mlua::Table> {
    let globals = lua.create_table()?;
    let meta = lua.create_table()?;
    meta.raw_set("__index", lua.globals())?;
    globals.set_metatable(Some(meta))?;
    Ok(globals)
}

/// A script's source as a chunk named `name` in errors. Never bytecode
/// from a file: Luau bytecode is not verified when loaded, so a file that
/// looks like bytecode could escape the sandbox; in text mode it is a
/// syntax error. What loads as bytecode is what this process compiled from
/// that text, kept so the same text is compiled once ([`compiled`]).
pub(crate) fn text<'a>(lua: &Lua, source: &'a str, name: &str) -> Chunk<'a> {
    let chunk = match compiled(source) {
        Some(bytecode) => lua.load(bytecode.to_vec()).set_mode(ChunkMode::Binary),
        None => lua.load(source).set_mode(ChunkMode::Text),
    };
    chunk.set_name(format!("={name}"))
}
