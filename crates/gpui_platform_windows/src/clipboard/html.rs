// https://learn.microsoft.com/en-us/windows/win32/dataxchg/html-clipboard-format
pub(super) fn encode(fragment: &str) -> String {
    const PREFIX: &str = "<html><body><!--StartFragment-->";
    const SUFFIX: &str = "<!--EndFragment--></body></html>";

    // Fixed-width fields let us measure the header before computing byte offsets.
    let header = |start, end, first, last| {
        format!(
            "Version:1.0\r\nStartHTML:{start:010}\r\nEndHTML:{end:010}\r\n\
                 StartFragment:{first:010}\r\nEndFragment:{last:010}\r\n"
        )
    };
    let start = header(0, 0, 0, 0).len();
    let first = start + PREFIX.len();
    let last = first + fragment.len();
    let end = last + SUFFIX.len();
    let header = header(start, end, first, last);
    format!("{header}{PREFIX}{fragment}{SUFFIX}\0")
}

pub(super) fn decode(bytes: &[u8]) -> Option<String> {
    let content = std::str::from_utf8(bytes.split(|b| *b == 0).next()?).ok()?;
    let offset = |key: &str| {
        content
            .split(['\r', '\n'])
            .take_while(|line| !line.starts_with('<'))
            .find_map(|line| line.strip_prefix(key))?
            .trim()
            .parse::<usize>()
            .ok()
    };
    let fragment = content.get(offset("StartFragment:")?..offset("EndFragment:")?)?;
    Some(fragment.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_count_utf8_bytes_and_exclude_the_terminator() {
        for fragment in ["", "<b>héllo 世界 🦀</b>", "<i>first</i>\r\nsecond"] {
            let encoded = encode(fragment);
            let (header, _) = encoded.split_once('<').unwrap();
            let offsets = header
                .lines()
                .skip(1)
                .map(|line| {
                    let (_, value) = line.split_once(':').unwrap();
                    value.parse::<usize>().unwrap()
                })
                .collect::<Vec<_>>();
            let [start, end, first, last] = offsets[..] else {
                panic!("expected four offsets")
            };
            assert_eq!(start, header.len());
            assert_eq!(&encoded[start..first], "<html><body><!--StartFragment-->");
            assert_eq!(&encoded[first..last], fragment);
            assert_eq!(&encoded[last..end], "<!--EndFragment--></body></html>");
            assert_eq!(&encoded[end..], "\0");
            assert_eq!(decode(encoded.as_bytes()).as_deref(), Some(fragment));
        }
    }

    #[test]
    fn reads_external_fragment_offsets_and_rejects_invalid_ranges() {
        // This producer uses LF, a 72-byte header and no HTML context.
        let data = |first, last| {
            format!(
                "Version:0.9\nStartHTML:-1\nEndHTML:-1\n\
                     StartFragment:{first:04}\nEndFragment:{last:04}\n前é後"
            )
        };
        assert_eq!(decode(data(75, 77).as_bytes()).as_deref(), Some("é"));
        for invalid in [data(77, 75), data(76, 77), data(75, 9999)] {
            assert_eq!(decode(invalid.as_bytes()), None);
        }
        assert_eq!(decode(b"no header"), None);
    }
}
