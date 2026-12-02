//! The messaging components: conversation-list, message-thread, composer's
//! offline state, contact-header, safety-number and invite-card.
use {super::*, crate::Stack};

/// A workspace on `dir` in a build with the `messaging` feature.
pub(super) fn messaging_on(dir: &Path) -> Workspace {
    let capabilities = [("messaging".to_owned(), true)].into();
    Workspace::open_with_capabilities(dir, false, None, capabilities)
}

/// The view of `call`, drawn with the app's real components.
fn view(call: &str) -> Node {
    let components = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/components");
    let dir = app(&[(
        "messages",
        &format!("return mod {{ view = function()\n  return {call}\nend }}\n"),
    )]);
    for entry in fs::read_dir(&components).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "luau") {
            let name = path.file_name().unwrap().to_str().unwrap();
            write(
                dir.path(),
                &format!("components/{name}"),
                &fs::read_to_string(&path).unwrap(),
            );
        }
    }
    let workspace = messaging_on(dir.path());
    let slot = workspace.slot("messages").unwrap();
    assert_eq!(slot.error().map(ToString::to_string), None);
    assert!(slot.broken().is_empty(), "{:?}", slot.broken());
    slot.view().unwrap().clone()
}

fn children(node: &Node) -> &[Node] {
    match node {
        Node::Stack(stack) => &stack.children,
        _ => &[],
    }
}

/// Every text under `node`, in order, and button labels.
fn texts(node: &Node) -> Vec<String> {
    match node {
        Node::Text(text) => vec![text.text.clone()],
        Node::Button(button) => vec![button.label.clone()],
        _ => children(node).iter().flat_map(texts).collect(),
    }
}

fn has(stack: &Stack, class: &str) -> bool {
    stack.look.class.iter().any(|each| each == class)
}

/// Every stack under `node` (itself included) with `class`.
fn with_class<'a>(node: &'a Node, class: &str, out: &mut Vec<&'a Stack>) {
    if let Node::Stack(stack) = node
        && has(stack, class)
    {
        out.push(stack);
    }
    for child in children(node) {
        with_class(child, class, out);
    }
}

fn find<'a>(node: &'a Node, class: &str) -> Vec<&'a Stack> {
    let mut out = Vec::new();
    with_class(node, class, &mut out);
    out
}

fn buttons(node: &Node) -> Vec<&crate::Button> {
    match node {
        Node::Button(button) => vec![button],
        _ => children(node).iter().flat_map(buttons).collect(),
    }
}

fn inputs(node: &Node) -> Vec<&crate::Input> {
    match node {
        Node::Input(input) => vec![input],
        _ => children(node).iter().flat_map(inputs).collect(),
    }
}

fn sent<'a>(action: Option<&'a Action>, key: &str) -> Option<&'a str> {
    match action {
        Some(Action::Send { msg, .. }) => msg.get(key).and_then(Data::as_str),
        _ => None,
    }
}

const CONVERSATIONS: &str = r#"(use "conversation-list") { selected = "kenji", conversations = {
    { id = "ana", name = "Ana Souza", preview = "See you", time = "9:41", online = true, mine = true },
    { id = "kenji", name = "Kenji Mori", preview = "Photos", time = "Tue", unread = 3 },
} }"#;

#[test]
fn conversation_list_rows_show_presence_unread_and_open_on_a_click() {
    let drawn = view(CONVERSATIONS);
    let rows = find(&drawn, "conversation-list-row");
    let keys: Vec<_> = rows.iter().map(|row| row.key.as_deref()).collect();
    assert_eq!(keys, [Some("c-ana"), Some("c-kenji")]);
    assert_eq!(rows.iter().map(|row| row.selected).collect::<Vec<_>>(), [
        false, true
    ]);
    assert_eq!(sent(rows[0].action.as_ref(), "select"), Some("ana"));
    // Ana is online, Kenji not; only Kenji has a count.
    let ana = Node::Stack((*rows[0]).clone());
    let kenji = Node::Stack((*rows[1]).clone());
    assert_eq!(find(&ana, "conversation-list-online").len(), 1);
    assert!(find(&kenji, "conversation-list-online").is_empty());
    assert!(texts(&ana).contains(&"You: See you".to_owned()));
    assert!(texts(&kenji).contains(&"3".to_owned()));
    assert!(!texts(&ana).contains(&"3".to_owned()));
}

#[test]
fn conversation_list_says_when_it_is_empty() {
    let drawn = view(r#"(use "conversation-list") { conversations = {}, empty = "Nobody yet" }"#);
    assert_eq!(texts(&drawn), ["Nobody yet"]);
}

const THREAD: &str = r#"(use "message-thread") { contact = "Ana", retry = "retry", messages = {
    { id = "1", day = "Yesterday", text = "Tickets?", time = "18:02" },
    { id = "2", day = "Today", text = "Morning", time = "8:31" },
    { id = "3", day = "Today", text = "On my way", time = "8:32" },
    { id = "4", day = "Today", text = "Coffee?", mine = true, state = "delivered" },
    { id = "5", day = "Today", text = "Platform 4", mine = true, state = "failed", time = "8:44" },
    { id = "6", day = "Today", text = "See you", mine = true, state = "pending", time = "8:45",
      reply = { author = "Ana", text = "On my way" } },
} }"#;

#[test]
fn message_thread_puts_a_line_where_the_day_changes_and_groups_by_sender() {
    let drawn = view(THREAD);
    let days: Vec<String> = find(&drawn, "message-thread-day")
        .into_iter()
        .flat_map(|day| texts(&Node::Stack(day.clone())))
        .collect();
    assert_eq!(days, ["Yesterday", "Today"]);
    // Ana's two today are one group; my three are another.
    let shape = |class: &str| find(&drawn, class).len();
    assert_eq!(
        (
            shape("message-thread-theirs-first"),
            shape("message-thread-theirs-last")
        ),
        (1, 1)
    );
    assert_eq!(
        (
            shape("message-thread-mine-first"),
            shape("message-thread-mine-middle"),
            shape("message-thread-mine-last")
        ),
        (1, 1, 1)
    );
    // The lone message of yesterday has all its corners round.
    assert_eq!(shape("message-thread-theirs"), 3);
}

#[test]
fn message_thread_shows_each_state_and_retries_a_failed_message() {
    let drawn = view(THREAD);
    let metas = find(&drawn, "message-thread-meta");
    // Under each group's last message, and under a failed or pending one.
    let lines: Vec<Vec<String>> = metas
        .iter()
        .map(|meta| texts(&Node::Stack((*meta).clone())))
        .collect();
    assert_eq!(lines, [
        vec!["18:02"],
        vec!["8:32"],
        vec!["8:44", "Not delivered", "Retry"],
        vec!["8:45", "Pending"],
    ]);
    let retry = buttons(&drawn)
        .into_iter()
        .find(|button| button.label == "Retry")
        .unwrap();
    assert_eq!(sent(retry.action.as_ref(), "retry"), Some("5"));
    let pending = find(&drawn, "message-thread-state");
    assert_eq!(
        pending.last().unwrap().extras.tooltip.as_deref(),
        Some("Waiting until you and Ana are both online")
    );
    assert_eq!(find(&drawn, "message-thread-pending").len(), 1);
    // The reply quotes the message it answers.
    let quote = find(&drawn, "message-thread-quote");
    assert_eq!(texts(&Node::Stack(quote[0].clone())), ["Ana", "On my way"]);
}

#[test]
fn composer_turns_off_with_a_reason() {
    let off = view(
        r#"(use "composer") { multiline = true, disabled = true, send = "send",
        reason = "Ana is offline" }"#,
    );
    let field = inputs(&off)[0];
    assert!(field.disabled && field.multiline);
    assert!(texts(&off).contains(&"Ana is offline".to_owned()));
    let send = find(&off, "composer-send-disabled");
    assert_eq!(send.len(), 1);
    assert!(send[0].action.is_none());

    let on = view(r#"(use "composer") { send = "send" }"#);
    assert!(!inputs(&on)[0].disabled);
    assert!(find(&on, "composer-send-disabled").is_empty());
    assert!(find(&on, "composer-reason").is_empty());
}

#[test]
fn contact_header_shows_verification_and_a_changed_number() {
    let drawn = view(
        r#"(use "contact-header") { name = "Ana", online = true, verified = false,
        changed = true, safety = "safety" }"#,
    );
    let words = texts(&drawn);
    for expected in [
        "Ana",
        "Not verified",
        "Online",
        "Safety number changed",
        "Check",
    ] {
        assert!(
            words.contains(&expected.to_owned()),
            "{expected} in {words:?}"
        );
    }
    let plain = view(r#"(use "contact-header") { name = "Ana" }"#);
    // The avatar's initial, the name, and presence: no badge, no banner.
    assert_eq!(texts(&plain), ["A", "Ana", "Offline"]);
}

#[test]
fn safety_number_shows_twelve_groups_of_five_and_a_code() {
    let digits: String = (0..60).map(|index| char::from(b'0' + index % 10)).collect();
    let drawn = view(&format!(
        r#"(use "safety-number") {{ name = "Ana", number = "{digits}", verify = "verify" }}"#
    ));
    let lines = find(&drawn, "safety-number-line");
    assert_eq!(lines.len(), 3);
    let groups: Vec<String> = lines
        .iter()
        .flat_map(|line| texts(&Node::Stack((*line).clone())))
        .collect();
    assert_eq!(groups.len(), 12);
    assert!(groups.iter().all(|group| group.len() == 5));
    assert_eq!(groups.concat(), digits);
    assert_eq!(find(&drawn, "qr-code").len(), 1);
    let verify = buttons(&drawn)
        .into_iter()
        .find(|button| button.label == "Mark as verified")
        .unwrap();
    assert!(
        matches!(&verify.action, Some(Action::Send { msg, .. }) if msg.as_str() == Some("verify"))
    );

    let verified = view(&format!(
        r#"(use "safety-number") {{ name = "Ana", number = "{digits}", verified = true,
        verify = "verify", unverify = "unverify", changed = true }}"#
    ));
    let words = texts(&verified);
    assert!(words.contains(&"Verified".to_owned()));
    assert!(words.contains(&"Clear verification".to_owned()));
    assert!(words.contains(&"This safety number changed".to_owned()));
}

#[test]
fn invite_card_counts_down_and_offers_a_new_link_once_expired() {
    let live = view(
        r#"(use "invite-card") { link = "https://example.com/i/1", seconds = 245, total = 600 }"#,
    );
    let words = texts(&live);
    assert!(words.contains(&"Expires in 4:05".to_owned()), "{words:?}");
    assert!(words.contains(&"https://example.com/i/1".to_owned()));
    assert_eq!(find(&live, "qr-code").len(), 1);

    let hours = view(r#"(use "invite-card") { link = "x", seconds = 3725 }"#);
    assert!(texts(&hours).contains(&"Expires in 1:02:05".to_owned()));

    let expired = view(r#"(use "invite-card") { link = "x", seconds = 0, renew = "renew" }"#);
    let words = texts(&expired);
    assert!(words.contains(&"This invite expired".to_owned()));
    assert!(words.contains(&"New link".to_owned()));
    assert!(
        !words.contains(&"x".to_owned()),
        "no link to copy once expired"
    );
    assert!(find(&expired, "qr-code").is_empty());
}

#[test]
fn any_app_id_draws_its_row_with_a_key_of_its_own() {
    let long = "x".repeat(64);
    let list = view(&format!(
        r#"(use "conversation-list") {{ conversations = {{
        {{ id = "ana@example.com", name = "Ana" }},
        {{ id = "{long}", name = "Kenji" }},
        {{ id = "ana@example.com", name = "Ana again" }},
        {{ id = "lea", name = "Léa" }},
    }} }}"#
    ));
    let keys: Vec<_> = find(&list, "conversation-list-row")
        .iter()
        .map(|row| row.key.clone())
        .collect();
    assert_eq!(keys.len(), 4, "every id draws a row");
    assert_eq!(keys[3].as_deref(), Some("c-lea"));
    // An address and a long id get a hash; a repeated id draws unkeyed.
    assert!(keys[0].as_deref().is_some_and(|key| key.starts_with("c_")));
    assert!(keys[1].as_deref().is_some_and(|key| key.starts_with("c_")));
    assert_ne!(keys[0], keys[1]);
    assert_eq!(keys[2], None);

    let thread = view(&format!(
        r#"(use "message-thread") {{ messages = {{
        {{ id = "{long}", day = "Today", text = "Hi" }},
        {{ id = "<a@b>", day = "Today", text = "Hello", mine = true }},
    }} }}"#
    ));
    let words = texts(&thread);
    assert!(words.contains(&"Hi".to_owned()) && words.contains(&"Hello".to_owned()));
}

#[test]
fn a_component_behind_a_feature_is_there_only_when_the_build_has_it() {
    let source = r#"local qr_code = use "qr-code"
return mod { view = function() return qr_code { text = "hi" } end }
"#;
    let dir = app(&[("qr", source)]);
    write(
        dir.path(),
        "components/qr-code.luau",
        include_str!("../../../../app/components/qr-code.luau"),
    );
    // A build without the feature: no such component, for `use` or the list.
    let off = Workspace::open(dir.path(), false);
    let error = off.slot("qr").unwrap().error().map(ToString::to_string);
    assert!(
        error
            .as_deref()
            .is_some_and(|error| error.contains("no component named `qr-code`")),
        "{error:?}"
    );
    assert!(
        off.components()
            .iter()
            .all(|component| component.name != "qr-code")
    );
    // With it on, it draws and is listed.
    let on = messaging_on(dir.path());
    assert_eq!(
        on.slot("qr").unwrap().error().map(ToString::to_string),
        None
    );
    assert!(
        on.components()
            .iter()
            .any(|component| component.name == "qr-code")
    );
}

#[test]
fn promoted_messaging_components_draw_cleanly() {
    let pinned = view(
        r#"(use "pinned-banner") { sender = "Ana", text = "Gate 4", jump = "jump", unpin = "unpin" }"#,
    );
    assert!(texts(&pinned).contains(&"Pinned · Ana".to_owned()));
    assert!(texts(&pinned).contains(&"Gate 4".to_owned()));

    let request =
        view(r#"(use "message-request-bar") { name = "Mateo", accept = "ok", block = "no" }"#);
    assert!(texts(&request).contains(&"Accept Request".to_owned()));
    assert!(texts(&request).contains(&"Block".to_owned()));

    let recorder = view(r#"(use "voice-recorder") { seconds = 65, cancel = "c", send = "s" }"#);
    assert!(texts(&recorder).contains(&"1:05".to_owned()));

    let call = view(
        r#"(use "call-pip") { name = "Ana", kind = "video", seconds = 125, camera = true, hangup = "end" }"#,
    );
    assert!(texts(&call).contains(&"Ana".to_owned()));
    assert!(texts(&call).contains(&"Video · 02:05".to_owned()));

    let inspector = view(
        r#"(use "contact-inspector") { chat = { id = "ana", name = "Ana", verified = true, disappearing = "24h" } }"#,
    );
    assert!(texts(&inspector).contains(&"Contact Info".to_owned()));
    assert!(texts(&inspector).contains(&"Safety Number".to_owned()));

    let thread = view(
        r#"(use "rich-thread") { disappearing = "24h", messages = {
        { id = "1", day = "Today", mine = false, text = "Hello", time = "9:30" },
        { id = "2", day = "Today", mine = true, text = "Hi!", time = "9:31", state = "read" },
    } }"#,
    );
    let words = texts(&thread);
    assert!(words.contains(&"Hello".to_owned()));
    assert!(words.contains(&"Hi!".to_owned()));
    assert!(words.contains(&"Read".to_owned()));
}
