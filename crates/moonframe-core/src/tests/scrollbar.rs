use super::*;

#[test]
fn a_scrolling_frame_draws_its_scrollbar_unless_told_not_to() {
    let frame = |source: &str| {
        let Node::Stack(stack) = view_of(source).unwrap() else {
            panic!("expected a column");
        };
        (stack.frame.scroll, stack.frame.scrollbar)
    };
    let shown = r#"return mod { view = function() return ui.column { scroll = true, "a" } end }"#;
    assert_eq!(frame(shown), (crate::Scroll::Along, true));
    let hidden = r#"return mod { view = function() return ui.column { scroll = true, scrollbar = false, "a" } end }"#;
    assert_eq!(frame(hidden), (crate::Scroll::Along, false));

    let wrong = r#"return mod { view = function() return ui.column { scrollbar = "no" } end }"#;
    let error = view_of(wrong).unwrap_err();
    assert!(error.contains("scrollbar"), "{error}");
}

#[test]
fn list_scrollbar_parses_visibility_modes_and_booleans() {
    let list_of = |extra: &str| {
        let source = format!(
            r#"return mod {{ view = function() return ui.list {{
                count = 10, row_height = 20, {extra}
                row = function(i) return ui.text(tostring(i)) end,
            }} end }}"#
        );
        let Node::List(list) = view_of(&source).unwrap() else {
            panic!("expected a list");
        };
        (list.scrollbar, list.frame.scrollbar)
    };
    assert_eq!(list_of(""), (crate::ListScrollbar::Scrolling, true));
    assert_eq!(
        list_of(r#"scrollbar = "scrolling","#),
        (crate::ListScrollbar::Scrolling, true)
    );
    assert_eq!(
        list_of(r#"scrollbar = "always","#),
        (crate::ListScrollbar::Always, true)
    );
    assert_eq!(
        list_of(r#"scrollbar = "hover","#),
        (crate::ListScrollbar::Hover, true)
    );
    assert_eq!(
        list_of(r#"scrollbar = "never","#),
        (crate::ListScrollbar::Never, false)
    );
    assert_eq!(
        list_of("scrollbar = true,"),
        (crate::ListScrollbar::Scrolling, true)
    );
    assert_eq!(
        list_of("scrollbar = false,"),
        (crate::ListScrollbar::Never, false)
    );

    for bad in [r#"scrollbar = "sometimes","#, "scrollbar = 42,"] {
        let source = format!(
            r#"return mod {{ view = function() return ui.list {{
                count = 10, row_height = 20, {bad}
                row = function(i) return ui.text(tostring(i)) end,
            }} end }}"#
        );
        let error = view_of(&source).unwrap_err();
        assert!(error.contains("scrollbar"), "{bad}: {error}");
        assert!(error.contains("always"), "{bad}: {error}");
    }

    let doc = crate::schema();
    let set = doc
        .tokens
        .iter()
        .find(|set| set.name == "ListScrollbar")
        .expect("ListScrollbar in schema tokens");
    assert_eq!(set.names, crate::ListScrollbar::NAMES);
    let list = doc.element("list").expect("list in schema");
    let key = list
        .keys
        .iter()
        .find(|key| key.name == "scrollbar")
        .expect("scrollbar key on list");
    assert!(matches!(key.kind, crate::KeyType::OneOf(_)));
}
