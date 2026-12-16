pub(crate) const MAX_BYTES: usize = 4096;

pub(crate) fn checked(text: &str) -> Result<&str, String> {
    if text.len() > MAX_BYTES {
        return Err(format!(
            "Task instructions must be at most {MAX_BYTES} bytes."
        ));
    }
    if text
        .chars()
        .any(|character| character.is_control() && character != '\n' && character != '\t')
    {
        return Err(
            "Task instructions must not contain control characters other than line breaks and tabs."
                .into(),
        );
    }
    let text = text.trim();
    if text.is_empty() {
        return Err("Task instructions must not be blank.".into());
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instructions_keep_lines_and_tabs_and_refuse_other_control_characters() {
        assert_eq!(
            checked("  - Read src/a.rs\n\tFix it.\n"),
            Ok("- Read src/a.rs\n\tFix it.")
        );
        let largest = "a".repeat(MAX_BYTES);
        assert_eq!(checked(&largest), Ok(largest.as_str()));
        for text in [
            "Line\r\nbreak".to_owned(),
            "\u{1b}[31mred".into(),
            "nul\0".into(),
            "a".repeat(MAX_BYTES + 1),
            " \n\t ".into(),
        ] {
            assert!(checked(&text).is_err(), "{text:?}");
        }
    }
}
