//! `marks` on a `ui.text`, drawn where rows are built: a list's rows.

use super::*;

#[test]
fn a_list_row_draws_its_marked_text() {
    let source = r#"
local titles = { "Acme notes", "Weekly acme sync" }
return mod {
  view = function()
    return ui.list { count = #titles, row_height = 20, row = function(i)
      local title = titles[i]
      return ui.text { title, marks = { { string.find(title:lower(), "acme", 1, true) } } }
    end }
  end,
}"#;
    let Node::List(list) = view_of(source).unwrap() else {
        panic!("expected a list");
    };
    let marked: Vec<&str> = list
        .rows
        .iter()
        .map(|row| match row {
            Node::Text(text) => &text.text[text.marks[0].clone()],
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(marked, ["Acme", "acme"]);
}
