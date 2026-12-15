// EWMH titles are UTF-8; the ICCCM STRING fallback is ISO-8859-1.
pub(super) fn decode_title(
    bytes: &[u8],
    format: u8,
    bytes_after: u32,
    expected_type: bool,
    latin1: bool,
) -> Option<String> {
    if !expected_type || format != 8 || bytes_after != 0 {
        return None;
    }
    let value = bytes.split(|byte| *byte == 0).next()?;
    let title = if latin1 {
        value.iter().copied().map(char::from).collect::<String>()
    } else {
        std::str::from_utf8(value).ok()?.to_owned()
    };
    let title = title.trim();
    if title.is_empty() {
        None
    } else {
        Some(title.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::decode_title;

    #[test]
    fn keeps_modern_and_legacy_accents() {
        assert_eq!(
            decode_title("Café 🐱".as_bytes(), 8, 0, true, false).as_deref(),
            Some("Café 🐱")
        );
        assert_eq!(
            decode_title(b"Caf\xe9\0", 8, 0, true, true).as_deref(),
            Some("Café")
        );
    }

    #[test]
    fn rejects_incomplete_or_mislabeled_text() {
        assert_eq!(decode_title(b"Caf\xe9", 8, 0, true, false), None);
        assert_eq!(decode_title(b"Cafe", 8, 1, true, false), None);
        assert_eq!(decode_title(b"Cafe", 8, 0, false, false), None);
        assert_eq!(decode_title(b"Cafe", 16, 0, true, false), None);
        assert_eq!(decode_title(b" \0", 8, 0, true, false), None);
    }
}
