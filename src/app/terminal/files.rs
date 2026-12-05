//! Convert native file drops to literal paths for the terminal's paste handling.

use eframe::egui::DroppedFile;

pub(crate) fn paths(files: &[DroppedFile]) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let mut text = String::new();
    for file in files {
        let path = file.path.as_ref()?;
        let value = path.to_str()?;
        // A control character could submit input when bracketed paste is disabled.
        if !path.is_absolute() || value.chars().any(char::is_control) {
            return None;
        }
        text.push('\'');
        text.push_str(&value.replace('\'', "'\\''"));
        text.push_str("' ");
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_keep_spaces_quotes_unicode_and_multiple_files_literal() {
        let files: Vec<_> = [
            "/tmp/a b.png",
            "/tmp/Jack's café.txt",
            "/tmp/$(touch marker).txt",
        ]
        .into_iter()
        .map(|path| DroppedFile {
            path: Some(path.into()),
            ..Default::default()
        })
        .collect();
        assert_eq!(
            paths(&files).as_deref(),
            Some("'/tmp/a b.png' '/tmp/Jack'\\''s café.txt' '/tmp/$(touch marker).txt' ")
        );
    }

    #[test]
    fn unsupported_paths_do_not_produce_partial_or_executable_input() {
        assert_eq!(paths(&[]), None);
        for path in [
            "relative.txt",
            "/tmp/new\nline",
            "/tmp/escape\x1b",
            "/tmp/return\r",
        ] {
            let files = [
                DroppedFile {
                    path: Some("/tmp/valid".into()),
                    ..Default::default()
                },
                DroppedFile {
                    path: Some(path.into()),
                    ..Default::default()
                },
            ];
            assert_eq!(paths(&files), None);
        }
        assert_eq!(paths(&[DroppedFile::default()]), None);
    }
}
