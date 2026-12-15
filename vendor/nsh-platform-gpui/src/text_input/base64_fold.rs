use std::{borrow::Cow, ops::Range};

const MIN_PAYLOAD_LEN: usize = 128;
const MARKER: char = '…';

#[derive(Default)]
pub(super) struct Base64Folds(Vec<Range<usize>>);

impl Base64Folds {
    pub(super) fn new(text: &str) -> Self {
        let mut ranges = Vec::new();
        let mut offset = 0;
        for line in text.split_inclusive('\n') {
            let bare = line.trim();
            let bare_len = payload_len(bare);
            // shortcut: only whole-line bare Base64 is recognized. Use a parser if multiline payloads are needed.
            if bare_len >= MIN_PAYLOAD_LEN && bare_len == bare.len() && bare_base64(bare) {
                let start = offset + line.len() - line.trim_start().len();
                ranges.push(start..start + bare_len);
            } else {
                let mut from = 0;
                for (semi, _) in line.match_indices(';') {
                    let start = semi + ";base64,".len();
                    if !line
                        .get(semi..start)
                        .is_some_and(|tag| tag.eq_ignore_ascii_case(";base64,"))
                    {
                        continue;
                    }
                    let header = line[from..semi]
                        .rsplit(|ch: char| ch.is_whitespace() || "()<>\"'".contains(ch))
                        .next()
                        .unwrap_or_default();
                    from = start;
                    if !header
                        .get(..5)
                        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
                    {
                        continue;
                    }
                    let len = payload_len(&line[start..]);
                    if len >= MIN_PAYLOAD_LEN {
                        ranges.push(offset + start..offset + start + len);
                    }
                }
            }
            offset += line.len();
        }
        Self(ranges)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn edge(&self, at: usize, forward: bool) -> usize {
        self.containing(at)
            .map_or(at, |range| if forward { range.end } else { range.start })
    }

    fn containing(&self, at: usize) -> Option<&Range<usize>> {
        let i = self.0.partition_point(|range| range.end <= at);
        self.0.get(i).filter(|range| range.start < at)
    }

    pub(super) fn selection(&self, anchor: usize, caret: usize) -> (usize, usize) {
        if anchor == caret {
            let at = self.containing(caret).map_or(caret, |range| {
                if caret - range.start <= range.end - caret {
                    range.start
                } else {
                    range.end
                }
            });
            (at, at)
        } else {
            (
                self.edge(anchor, anchor > caret),
                self.edge(caret, caret > anchor),
            )
        }
    }

    pub(super) fn project<'a>(
        &self,
        shown: &'a str,
        composition: Option<(usize, usize)>,
    ) -> FoldedText<'a> {
        let mut projection = FoldedText {
            text: Cow::Borrowed(shown),
            offsets: Vec::new(),
        };
        let mut end = 0;
        let mut folded = String::new();
        for range in &self.0 {
            let (mut start, mut stop) = (range.start, range.end);
            if let Some((at, len)) = composition {
                if at <= start {
                    start += len;
                    stop += len;
                } else if at < stop {
                    continue;
                }
            }
            folded.push_str(&shown[end..start]);
            folded.push(MARKER);
            projection.offsets.push((folded.len(), stop - folded.len()));
            end = stop;
        }
        if end > 0 {
            folded.push_str(&shown[end..]);
            projection.text = Cow::Owned(folded);
        }
        projection
    }
}

fn payload_len(text: &str) -> usize {
    let len = text
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || b"+/-_".contains(b))
        .count();
    len + text[len..]
        .bytes()
        .take(2)
        .take_while(|&b| b == b'=')
        .count()
}

fn bare_base64(payload: &str) -> bool {
    let digits = payload.trim_end_matches('=');
    let padding = payload.len() - digits.len();
    let valid_length = match padding {
        0 => digits.len() % 4 != 1,
        1 | 2 => digits.len() % 4 + padding == 4,
        _ => false,
    };
    valid_length
        && !(digits.contains(['+', '/']) && digits.contains(['-', '_']))
        && digits.bytes().any(|b| b.is_ascii_alphanumeric())
}

pub(super) struct FoldedText<'a> {
    pub(super) text: Cow<'a, str>,
    // End of each marker in the projection and total bytes hidden up to that point.
    offsets: Vec<(usize, usize)>,
}

impl FoldedText<'_> {
    fn source_at(&self, shown: usize) -> usize {
        let i = self.offsets.partition_point(|&(end, _)| end <= shown);
        shown + self.offsets[..i].last().map_or(0, |&(_, hidden)| hidden)
    }

    fn shown_at(&self, source: usize) -> usize {
        let i = self
            .offsets
            .partition_point(|&(end, hidden)| end + hidden <= source);
        source - self.offsets[..i].last().map_or(0, |&(_, hidden)| hidden)
    }

    pub(super) fn utf16_offsets(&self) -> impl FnMut(u32) -> u32 {
        let (mut end, mut units, mut hidden) = (0, 0, 0);
        let mut offsets = self
            .offsets
            .iter()
            .enumerate()
            .map(move |(i, &(marker_end, hidden_bytes))| {
                units += self.text[end..marker_end].encode_utf16().count() as u32;
                end = marker_end;
                let hidden_units = hidden_bytes + (MARKER.len_utf8() - 1) * (i + 1);
                (units, hidden_units as u32)
            })
            .peekable();
        move |shown| {
            while offsets.peek().is_some_and(|&(end, _)| end <= shown) {
                hidden = offsets.next().unwrap().1;
            }
            shown + hidden
        }
    }
}

/// Moves a source byte offset with the same atomic Base64 markers as the GPUI input.
pub fn move_base64_cursor(
    text: &str,
    at: usize,
    movement: impl FnOnce(&str, usize) -> usize,
) -> usize {
    let folds = Base64Folds::new(text);
    let shown = folds.project(text, None);
    let at = folds.selection(at, at).0;
    shown.source_at(movement(&shown.text, shown.shown_at(at)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_only_payloads_and_keeps_the_markdown_source() {
        let payload = "Ab3/+z9x".repeat(48) + "YQ==";
        let source = format!(
            "🙂 ![图](data:image/png;BASE64,{payload}) ![b](data:image/gif;base64,{payload})\n  {payload}  \n短 data:image/png;base64,YWJj\n{} !",
            "-".repeat(160)
        );
        let folds = Base64Folds::new(&source);
        let projected = folds.project(&source, None);
        assert!(!folds.is_empty());
        assert!(Base64Folds::new("data:image/png;base64,YWJj").is_empty());
        assert_eq!(folds.0.len(), 3);
        assert_eq!(projected.text, source.replace(&payload, "…"));
        for fold in folds.0 {
            assert_eq!(&source[fold], payload);
        }
    }

    #[test]
    fn bare_base64_accepts_url_safe_payloads_but_rejects_obvious_non_base64() {
        assert!(!Base64Folds::new(&"AB-_".repeat(32)).is_empty());
        assert!(Base64Folds::new(&"-".repeat(128)).is_empty());
        assert!(Base64Folds::new(&"A/-_".repeat(32)).is_empty());
        assert!(Base64Folds::new(&("AB-_".repeat(32) + "=")).is_empty());
    }

    #[test]
    fn maps_marker_edges_to_original_bytes_and_utf16_with_composition() {
        let payload = "AB9/".repeat(80);
        let source = format!("🦀 data:image/png;base64,{payload})\n{payload}\n后");
        let folds = Base64Folds::new(&source);
        let start = source.find(&payload).unwrap();
        let end = start + payload.len();
        assert_eq!(folds.selection(start + 1, end - 1), (start, end));
        assert_eq!(folds.selection(end, start + 1), (end, start));
        assert_eq!(
            move_base64_cursor(&source, start, |_, at| at + MARKER.len_utf8()),
            end
        );
        assert_eq!(
            move_base64_cursor(&source, end, |_, at| at - MARKER.len_utf8()),
            start
        );

        let shown = format!("{}拼🙂{}", &source[..start], &source[start..]);
        let projection = folds.project(&shown, Some((start, "拼🙂".len())));
        let mut to_source = projection.utf16_offsets();
        for (index, _) in projection
            .text
            .char_indices()
            .chain([(projection.text.len(), '\0')])
        {
            let original = projection.source_at(index);
            assert_eq!(
                to_source(projection.text[..index].encode_utf16().count() as u32),
                shown[..original].encode_utf16().count() as u32
            );
        }
    }
}
