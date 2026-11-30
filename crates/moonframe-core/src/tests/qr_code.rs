use {
    super::{messaging::messaging_on, *},
    crate::Stack,
    qrcode::{
        EcLevel, QrCode, Version,
        bits::Bits,
        canvas::{Canvas, MaskPattern},
        ec::construct_codewords,
    },
};

const COMPONENT: &str = include_str!("../../../../app/components/qr-code.luau");

/// The codes `calls` draw (each a `qr_code { ... }` argument list), one
/// module per pixel unless a call gives its own `size`.
fn drawn(calls: &[String]) -> Vec<Stack> {
    let codes: Vec<String> = calls
        .iter()
        .map(|call| {
            if call.contains("size =") {
                format!("qr_code {{ {call} }}")
            } else {
                format!("qr_code {{ size = 1, {call} }}")
            }
        })
        .collect();
    let source = format!(
        "local qr_code = use \"qr-code\"\nreturn mod {{ view = function()\n  return ui.column {{ \
         {} }}\nend }}\n",
        codes.join(", ")
    );
    let dir = app(&[("qr", &source)]);
    write(dir.path(), "components/qr-code.luau", COMPONENT);
    let workspace = messaging_on(dir.path());
    let slot = workspace.slot("qr").unwrap();
    assert_eq!(slot.error().map(ToString::to_string), None);
    let Some(Node::Stack(root)) = slot.view() else {
        panic!("expected a column of codes");
    };
    root.children
        .iter()
        .map(|child| match child {
            Node::Stack(code) => code.clone(),
            other => panic!("expected a code, got {other:?}"),
        })
        .collect()
}

/// A drawn code's modules, row by row, from the widths of its runs.
fn modules(code: &Stack) -> Vec<Vec<bool>> {
    code.children
        .iter()
        .map(|row| {
            let Node::Stack(row) = row else {
                panic!("a row of runs")
            };
            row.children
                .iter()
                .flat_map(|run| {
                    let Node::Stack(run) = run else {
                        panic!("a run")
                    };
                    let dark = run.look.class.iter().any(|class| class == "qr-code-dark");
                    let width = run.frame.width.expect("a run has a width") as usize;
                    std::iter::repeat_n(dark, width)
                })
                .collect()
        })
        .collect()
}

fn rows(colors: Vec<qrcode::Color>, width: usize) -> Vec<Vec<bool>> {
    colors
        .chunks(width)
        .map(|row| {
            row.iter()
                .map(|color| *color == qrcode::Color::Dark)
                .collect()
        })
        .collect()
}

/// What the `qrcode` crate draws for `text` in byte mode at `version`, with
/// the mask it picks or with `mask`.
fn expected(text: &str, version: i16, level: EcLevel, mask: Option<MaskPattern>) -> Vec<Vec<bool>> {
    let mut bits = Bits::new(Version::Normal(version));
    bits.push_byte_data(text.as_bytes()).unwrap();
    bits.push_terminator(level).unwrap();
    let width = Version::Normal(version).width() as usize;
    let Some(mask) = mask else {
        return rows(QrCode::with_bits(bits, level).unwrap().into_colors(), width);
    };
    let (data, ec) =
        construct_codewords(&bits.into_bytes(), Version::Normal(version), level).unwrap();
    let mut canvas = Canvas::new(Version::Normal(version), level);
    canvas.draw_all_functional_patterns();
    canvas.draw_data(&data, &ec);
    canvas.apply_mask(mask);
    rows(canvas.into_colors(), width)
}

fn text(length: usize) -> String {
    "moonframe:invite/7Q2K-"
        .chars()
        .cycle()
        .take(length)
        .collect()
}

#[test]
fn qr_code_matches_the_qrcode_crate_at_every_level_and_size() {
    let levels = [
        ("L", EcLevel::L),
        ("M", EcLevel::M),
        ("Q", EcLevel::Q),
        ("H", EcLevel::H),
    ];
    // Short and long texts: one block and many, an 8-bit length and a
    // 16-bit one, versions with and without alignment and version bits.
    let texts: Vec<String> = [1, 17, 60, 140, 220].into_iter().map(text).collect();
    for (name, level) in levels {
        for each in &texts {
            let codes = drawn(&[format!("text = \"{each}\", level = \"{name}\"")]);
            let got = modules(&codes[0]);
            let version = ((got.len() - 17) / 4) as i16;
            assert_eq!(
                got,
                expected(each, version, level, None),
                "{} bytes at {level:?}",
                each.len()
            );
        }
    }
}

#[test]
fn qr_code_picks_the_smallest_version_that_holds_the_text() {
    // Version 1 at M holds 14 bytes; 15 need version 2.
    let codes = drawn(&[
        format!("text = \"{}\"", text(14)),
        format!("text = \"{}\"", text(15)),
    ]);
    assert_eq!(modules(&codes[0]).len(), 21);
    assert_eq!(modules(&codes[1]).len(), 25);
    // The most it draws: version 15, 77 modules a side.
    let largest = drawn(&[
        format!("text = \"{}\", level = \"L\"", text(520)),
        format!("text = \"{}\"", text(412)),
    ]);
    assert_eq!(modules(&largest[0]).len(), 77);
    assert_eq!(modules(&largest[1]).len(), 77);
}

#[test]
fn qr_code_draws_a_mask_it_is_given() {
    let patterns = [
        MaskPattern::Checkerboard,
        MaskPattern::HorizontalLines,
        MaskPattern::VerticalLines,
        MaskPattern::DiagonalLines,
        MaskPattern::LargeCheckerboard,
        MaskPattern::Fields,
        MaskPattern::Diamonds,
        MaskPattern::Meadow,
    ];
    let link = "https://moonframe.dev";
    let calls: Vec<String> = (0..patterns.len())
        .map(|mask| format!("text = \"{link}\", mask = {mask}"))
        .collect();
    for (code, pattern) in drawn(&calls).iter().zip(patterns) {
        assert_eq!(modules(code), expected(link, 2, EcLevel::M, Some(pattern)));
    }
}

#[test]
fn qr_code_keeps_a_quiet_zone_and_says_when_a_text_is_too_long() {
    let source = "local qr_code = use \"qr-code\"\nreturn mod { view = function()\n  return \
                  ui.column { qr_code { text = \"hi\", size = 116 }, qr_code { text = \
                  string.rep(\"x\", 521) } }\nend }\n";
    let dir = app(&[("qr", source)]);
    write(dir.path(), "components/qr-code.luau", COMPONENT);
    let workspace = messaging_on(dir.path());
    let slot = workspace.slot("qr").unwrap();
    let Some(Node::Stack(root)) = slot.view() else {
        panic!("expected a column");
    };
    // 21 modules and 8 of quiet zone in 116 pixels: 4 pixels a module.
    let Node::Stack(code) = &root.children[0] else {
        panic!("a code")
    };
    let Node::Stack(row) = &code.children[0] else {
        panic!("a row")
    };
    let Node::Stack(run) = &row.children[0] else {
        panic!("a run")
    };
    assert_eq!(run.frame.height, Some(4.0));
    assert_eq!(texts(&root.children[1]), ["Too long for a QR code"]);
}

fn texts(node: &Node) -> Vec<String> {
    match node {
        Node::Text(text) => vec![text.text.clone()],
        Node::Stack(stack) => stack.children.iter().flat_map(texts).collect(),
        _ => Vec::new(),
    }
}

#[test]
fn qr_code_drawn_again_from_its_cache_is_the_same_code() {
    let link = "https://moonframe.dev";
    // The same code twice in one view, the second from the cache, and once
    // more at another size, which is drawn anew.
    let codes = drawn(&[
        format!("text = \"{link}\""),
        format!("text = \"{link}\""),
        format!("text = \"{link}\", size = 250"),
    ]);
    let first = modules(&codes[0]);
    assert_eq!(first, expected(link, 2, EcLevel::M, None));
    assert_eq!(modules(&codes[1]), first);
    // `drawn` asks for one pixel a module; 250 pixels make it 7.
    let Node::Stack(row) = &codes[2].children[0] else {
        panic!("a row")
    };
    let Node::Stack(run) = &row.children[0] else {
        panic!("a run")
    };
    assert_eq!(run.frame.height, Some(7.0));
}
