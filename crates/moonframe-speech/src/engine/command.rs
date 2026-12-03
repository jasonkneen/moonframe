//! A speech-to-text program the user installed: whisper.cpp, parakeet, a
//! script of their own. It is run without a shell, with `{file}` in its
//! arguments replaced by the take's path, and what it prints is the text.
//!
//! For a media file's words (the `words` provider) it runs its `words`
//! arguments instead, where `{out}` is a path without extension the program
//! may write `{out}.json` to (else what it prints is read) and `{language}`
//! the language asked for, or `auto`. That JSON is whisper.cpp's full output
//! (`-ojf`) or a list of words with times (see `words::transcript`).

use {
    super::{Cancel, FileRequest, expand},
    crate::{run, words::Word},
    moonframe_providers::program,
    serde_json::Value,
    std::{
        path::{Path, PathBuf},
        time::Duration,
    },
};

const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Debug)]
pub(super) struct Command {
    program: String,
    arguments: Vec<String>,
    /// The program and arguments for a media file's words, if it gives
    /// them: often `program` again with other arguments.
    words: Option<Vec<String>>,
    timeout: Duration,
}

/// `{key}`'s words: the program first, then its arguments, `~/` expanded.
fn words_of(value: &Value, key: &str) -> Result<Option<Vec<String>>, String> {
    let Some(list) = value.get(key) else {
        return Ok(None);
    };
    let words = list
        .as_array()
        .ok_or_else(|| format!("`{key}` must be a list"))?
        .iter()
        .map(|word| {
            word.as_str()
                .map(expand)
                .ok_or_else(|| format!("`{key}` holds only text"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if words.is_empty() {
        return Err(format!("`{key}` is empty"));
    }
    if !words[1..].iter().any(|word| word.contains("{file}")) {
        return Err(format!("`{key}` must pass the recording as `{{file}}`"));
    }
    Ok(Some(words))
}

impl Command {
    pub(super) fn read(value: &Value) -> Result<Self, String> {
        if !value.get("command").is_some_and(Value::is_array) {
            return Err("needs a `command` list".into());
        }
        let mut words = words_of(value, "command")?.unwrap_or_default().into_iter();
        let program = words.next().unwrap_or_default();
        let arguments: Vec<String> = words.collect();
        let file_words = words_of(value, "words")?;
        let timeout = value
            .get("timeout")
            .and_then(Value::as_u64)
            .map_or(TIMEOUT, Duration::from_secs);
        Ok(Self {
            program,
            arguments,
            words: file_words,
            timeout,
        })
    }

    fn resolve(&self) -> Option<PathBuf> {
        resolve(&self.program)
    }

    pub(super) fn check(&self) -> Option<String> {
        check(&self.program, &self.arguments)
    }

    /// Whether it can give a media file's words now.
    pub(super) fn check_words(&self) -> Option<String> {
        match self.words.as_deref() {
            Some([program, arguments @ ..]) => check(program, arguments),
            _ => Some(format!("`{}` has no `words` arguments", self.program)),
        }
    }

    pub(super) fn transcribe(&self, file: &Path, cancel: &Cancel) -> Result<String, String> {
        let program = self
            .resolve()
            .ok_or_else(|| format!("`{}` isn't installed", self.program))?;
        let path = file.to_string_lossy();
        let arguments = self
            .arguments
            .iter()
            .map(|word| word.replace("{file}", &path));
        run::run(
            &self.program,
            &program,
            arguments,
            cancel,
            self.timeout,
            &|_| {},
        )?
        .ok(&self.program)
    }

    pub(super) fn words(&self, file: &Path, request: &FileRequest) -> Result<Vec<Word>, String> {
        let Some([name, template @ ..]) = self.words.as_deref() else {
            return Err(format!("`{}` has no `words` arguments", self.program));
        };
        let program = resolve(name).ok_or_else(|| format!("`{name}` isn't installed"))?;
        let out_dir = tempfile::Builder::new()
            .prefix("moonframe-words-")
            .tempdir()
            .map_err(|error| format!("Could not make a folder for `{name}`: {error}"))?;
        let out = out_dir.path().join("words");
        let (path, out_path) = (file.to_string_lossy(), out.to_string_lossy());
        let language = request.language.unwrap_or("auto");
        let arguments = template.iter().map(|word| {
            word.replace("{file}", &path)
                .replace("{out}", &out_path)
                .replace("{language}", language)
        });
        // A file takes as long as it is long: a minute or two for every
        // ten minutes on a laptop, several times that with a big model.
        let timeout = self
            .timeout
            .max(Duration::from_secs_f64(120.0 + request.seconds * 10.0));
        let progress = |fraction: f32| (request.progress)(fraction);
        let stdout = run::run(
            name,
            &program,
            arguments,
            request.cancel,
            timeout,
            &progress,
        )?
        .ok(name)?;
        let written = out.with_extension("json");
        let text = if template.iter().any(|word| word.contains("{out}")) && written.is_file() {
            let bytes = std::fs::read(&written)
                .map_err(|error| format!("Could not read what `{name}` wrote: {error}"))?;
            String::from_utf8_lossy(&bytes).into_owned()
        } else {
            stdout
        };
        crate::words::parse(&text).map_err(|problem| format!("`{name}` gave no words: {problem}"))
    }
}

fn resolve(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_owned());
    }
    program::find(name, &program::default_search_path())
}

fn check(name: &str, arguments: &[String]) -> Option<String> {
    if resolve(name).is_none() {
        return Some(format!("`{name}` isn't installed"));
    }
    // A model named by path that isn't there fails every take.
    let home = std::env::var("HOME").unwrap_or_default();
    arguments
        .iter()
        .find(|word| !home.is_empty() && word.starts_with(&home) && !Path::new(word).exists())
        .map(|word| format!("`{word}` is missing"))
}
