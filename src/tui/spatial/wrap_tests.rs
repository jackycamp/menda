use super::*;

// Keep the previous full wrapping path as a semantic oracle for this presentation optimization.
fn original(text: &str, width: usize, rows: usize) -> Vec<String> {
    if width == 0 || rows == 0 {
        return vec![];
    }
    let mut output = vec![String::new()];
    for word in text.split_whitespace() {
        if !output.last().expect("initial line").is_empty() {
            if output.last().expect("line").width() + 1 + word.width() <= width {
                output.last_mut().expect("line").push(' ');
            } else {
                output.push(String::new());
            }
        }
        for grapheme in word.graphemes(true) {
            let cells = grapheme.width();
            if cells > width {
                continue;
            }
            if output.last().expect("line").width() + cells > width {
                output.push(String::new());
            }
            output.last_mut().expect("line").push_str(grapheme);
        }
    }
    if output.len() > rows {
        output.truncate(rows);
        let last = output.last_mut().expect("positive rows");
        while last.width() >= width {
            let index = last
                .grapheme_indices(true)
                .next_back()
                .map(|(i, _)| i)
                .unwrap_or(0);
            last.truncate(index);
        }
        last.push('…');
    }
    output
}
#[test]
fn visible_excerpt_matches_previous_word_whitespace_and_grapheme_semantics() {
    let corpus = [
        "",
        "   \n\t",
        "one two three four",
        "  a\t b\n c\u{2003}d ",
        "abcdefghijk abc defghijklmnop",
        "e\u{301} 👩‍💻 界 A",
        "لاA لاB لا",
        "\u{301}\u{301} A 界界 B",
        "A \u{1b} B",
        "👨‍👩‍👧‍👦abc ZWJ 👩‍💻",
        "first second last",
    ];
    for text in corpus {
        for width in 0..20 {
            for rows in 0..6 {
                assert_eq!(
                    wrap_excerpt(text, width, rows),
                    original(text, width, rows),
                    "width{width},rows{rows},text{text:?}"
                );
            }
        }
    }
    let pieces = ["A", "two", "e\u{301}", "لا", "界", "👩‍💻", "\t", "\n"];
    for a in pieces {
        for b in pieces {
            for c in pieces {
                let text = format!("{a} {b}{c} trailing text");
                for width in [1, 2, 3, 5, 9, 17] {
                    for rows in [1, 2, 4] {
                        assert_eq!(
                            wrap_excerpt(&text, width, rows),
                            original(&text, width, rows),
                            "generated{text:?},width{width},rows{rows}"
                        );
                    }
                }
            }
        }
    }
}
#[test]
fn long_unseen_tail_does_not_change_the_visible_prefix_or_ellipsis() {
    let text = format!(
        "visible first rows {}",
        "hidden words and Unicode 👩‍💻 界 ".repeat(10_000)
    );
    assert_eq!(wrap_excerpt(&text, 12, 2), vec!["visible", "first rows…"]);
}
