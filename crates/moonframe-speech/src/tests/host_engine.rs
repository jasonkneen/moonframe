//! Engines the app answers in its own Rust: chosen first when ready unless
//! `prefer` orders them, falling back to the settings' engines otherwise.

use {
    super::*,
    crate::{Cancel, SpeechEngine},
};

/// An app's engine: ready or not, and what it hears in the take.
struct Acme {
    ready: bool,
}

impl SpeechEngine for Acme {
    fn status(&self) -> Result<(), String> {
        if self.ready {
            Ok(())
        } else {
            Err("No key: sign in from Settings".into())
        }
    }

    fn transcribe(&self, wav: &Path, _: &Cancel) -> Result<String, String> {
        let bytes = std::fs::read(wav).map_err(|error| error.to_string())?;
        Ok(format!(
            " {} acme words ",
            String::from_utf8_lossy(&bytes[..4])
        ))
    }
}

fn acme(ready: bool) -> HostEngine {
    HostEngine::new("acme", "Acme", Acme { ready })
}

#[test]
fn a_ready_app_engine_is_chosen_first_and_hears_the_take() {
    let mut rig = Rig::build(
        speech_sound(),
        None,
        json!({ "recorders": ["editor"] }),
        vec![acme(true)],
    );
    assert_eq!(rig.state()["available"], true);
    assert_eq!(rig.state()["engine"], "acme");
    let listed = rig.state()["engines"][0].clone();
    assert_eq!(listed["kind"], "host");
    assert_eq!(listed["title"], "Acme");
    assert_eq!(listed["remote"], true);
    rig.tell("editor", json!({ "start": true, "id": 1 }));
    assert_eq!(rig.answer("editor", "start")["engine"], "acme");
    rig.tell("editor", json!({ "stop": true }));
    let answer = rig.answer("editor", "transcript");
    assert_eq!(answer["ok"], true);
    assert_eq!(answer["text"], "RIFF acme words");
    assert_eq!(answer["engine"], "acme");
}

#[cfg(unix)]
#[test]
fn an_app_engine_not_ready_falls_back_and_says_why() {
    let (_dir, settings) = stub("echo local words");
    let mut rig = Rig::build(speech_sound(), None, settings, vec![acme(false)]);
    assert_eq!(rig.state()["engine"], "local");
    let listed = rig.state()["engines"][0].clone();
    assert_eq!(listed["name"], "acme");
    assert_eq!(listed["ready"], false);
    assert_eq!(listed["reason"], "No key: sign in from Settings");
    rig.tell("editor", json!({ "start": true }));
    assert_eq!(rig.answer("editor", "start")["engine"], "local");
}

#[cfg(unix)]
#[test]
fn prefer_orders_an_app_engine_with_the_others() {
    let (_dir, mut settings) = stub("echo local words");
    settings["prefer"] = json!(["local", "acme"]);
    let rig = Rig::build(speech_sound(), None, settings, vec![acme(true)]);
    assert_eq!(rig.state()["engine"], "local");
}

#[test]
fn a_settings_engine_cannot_take_an_app_engines_name() {
    let settings = from_json(&json!({ "engines": {
        "acme": { "kind": "command", "command": ["stt", "{file}"] },
    } }))
    .expect("settings");
    let engines = Engines::read_with(&settings, &[acme(true)]);
    assert_eq!(engines.all.len(), 1);
    assert_eq!(engines.all[0].publish(None)["kind"], "host");
    assert_eq!(engines.problems.len(), 1);
}

#[test]
fn a_second_app_engine_of_one_name_stands_in_for_the_first() {
    let mut rig = Rig::build(
        speech_sound(),
        None,
        json!({ "recorders": ["editor"] }),
        vec![acme(false), acme(true)],
    );
    let engines = rig.state()["engines"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(engines.len(), 1);
    assert_eq!(engines[0]["ready"], true);
    rig.tell("editor", json!({ "start": true }));
    assert_eq!(rig.answer("editor", "start")["ok"], true);
}
