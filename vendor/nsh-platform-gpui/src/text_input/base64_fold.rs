use std::{borrow::Cow, ops::Range};

const MIN_PAYLOAD_LEN: usize = 128;
const MAX_EDIT_LINE_LEN: usize = 1024;
const MARKER: char = '…';

#[derive(Default)]
pub(super) struct Base64Folds {
    ranges: Vec<Range<usize>>,
    has_wrapped_payload: bool,
}

impl Base64Folds {
    pub(super) fn new(text: &str) -> Self {
        let mut ranges = Vec::new();
        let mut has_wrapped_payload = false;
        let mut offset = 0;
        for line in text.split_inclusive('\n') {
            let bare = line.trim();
            let start = offset + line.len() - line.trim_start().len();
            if ranges.last().is_some_and(|r: &Range<usize>| start < r.end) {
                has_wrapped_payload = true;
                offset += line.len();
                continue;
            }
            if bare.len() >= 64 && payload_len(bare) == bare.len() && bare_base64(bare) {
                let end = payload_end(text, start, bare.len());
                if end - start >= MIN_PAYLOAD_LEN {
                    ranges.push(start..end);
                }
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
                    let end = payload_end(text, offset + start, payload_len(&line[start..]));
                    if end - (offset + start) >= MIN_PAYLOAD_LEN {
                        ranges.push(offset + start..end);
                    }
                }
            }
            offset += line.len();
        }
        Self {
            ranges,
            has_wrapped_payload,
        }
    }

    /// Reuses the old ranges after inserting `inserted` at `at` in the now-updated `text`.
    pub(super) fn try_shift_after_insert(&mut self, text: &str, at: usize, inserted: &str) -> bool {
        if self.is_empty() || self.has_wrapped_payload {
            return false;
        }
        let Some(ch) = inserted.chars().next() else {
            return false;
        };
        if ch.len_utf8() != inserted.len() || matches!(ch, '\r' | '\n') {
            return false;
        }

        // shortcut: only check short unfolded lines, widen if profiling shows other edits matter.
        let bytes = text.as_bytes();
        let left = at.saturating_sub(MAX_EDIT_LINE_LEN);
        let start = match bytes[left..at].iter().rposition(|&b| b == b'\n') {
            Some(i) => left + i + 1,
            None if left == 0 => 0,
            None => return false,
        };
        let right = (start + MAX_EDIT_LINE_LEN).min(bytes.len());
        let end = match bytes[at..right].iter().position(|&b| b == b'\n') {
            Some(i) => at + i,
            None if right == bytes.len() => right,
            None => return false,
        };
        // Reject wrapping across either boundary, including rows previously too short to fold.
        if (start > 0 && could_wrap(&bytes[..start - 1]))
            || (end < bytes.len() && could_wrap(&bytes[start..end]))
        {
            return false;
        }

        let first = self.ranges.partition_point(|range| range.end <= start);
        let old_end = end - inserted.len();
        if self
            .ranges
            .get(first)
            .is_some_and(|range| range.start < old_end)
            || !Self::new(&text[start..end]).is_empty()
        {
            return false;
        }
        for range in &mut self.ranges[first..] {
            range.start += inserted.len();
            range.end += inserted.len();
        }
        true
    }

    // All bytes inside a fold (including CR/LF) are one UTF-16 unit each.
    pub(super) fn utf16_at(&self, text: &str, at: usize) -> u32 {
        let mut units = 0;
        let mut from = 0;
        for range in &self.ranges {
            if range.start >= at {
                break;
            }
            units += text[from..range.start].encode_utf16().count();
            from = at.min(range.end);
            units += from - range.start;
        }
        (units + text[from..at].encode_utf16().count()) as u32
    }

    pub(super) fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    pub(super) fn edge(&self, at: usize, forward: bool) -> usize {
        self.containing(at)
            .map_or(at, |range| if forward { range.end } else { range.start })
    }

    fn containing(&self, at: usize) -> Option<&Range<usize>> {
        let i = self.ranges.partition_point(|range| range.end <= at);
        self.ranges.get(i).filter(|range| range.start < at)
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
        for range in &self.ranges {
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

// Keep fixed-width Base64 blocks together without swallowing a short line of prose.
fn payload_end(text: &str, start: usize, width: usize) -> usize {
    let mut end = start + width;
    if !matches!(width, 64 | 76) {
        return end;
    }
    while !text[..end].ends_with('=') {
        let rest = &text[end..];
        let Some(next) = rest
            .strip_prefix("\r\n")
            .or_else(|| rest.strip_prefix('\n'))
        else {
            break;
        };
        let len = payload_len(next);
        let chunk = &next[..len];
        let tail = &next[len..];
        if len == 0
            || len > width
            || !bare_base64(chunk)
            || (len < width && !tail.starts_with(')') && !chunk.ends_with('='))
            || (!tail.is_empty() && !tail.starts_with([')', '\r', '\n']))
        {
            break;
        }
        end = text.len() - tail.len();
    }
    end
}

// payload_end only crosses a line break after a full 64- or 76-byte row.
fn could_wrap(before_lf: &[u8]) -> bool {
    let row = before_lf.strip_suffix(b"\r").unwrap_or(before_lf);
    row.len() >= 64
        && row[row.len() - 64..]
            .iter()
            .all(|&b| payload_byte(b) || b == b'=')
}

fn payload_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"+/-_".contains(&b)
}

fn payload_len(text: &str) -> usize {
    let len = text.bytes().take_while(|&b| payload_byte(b)).count();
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
            while let Some((_, hidden_units)) = offsets.next_if(|&(end, _)| end <= shown) {
                hidden = hidden_units;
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
        assert_eq!(folds.ranges.len(), 3);
        assert_eq!(projected.text, source.replace(&payload, "…"));
        for fold in folds.ranges {
            assert_eq!(&source[fold], payload);
        }
    }

    #[test]
    fn try_shift_after_insert_matches_fresh_scan_before_between_and_after_folds() {
        let payload = "aB3/".repeat(1024);
        let image = format!("![图](data:image/png;base64,{payload})");
        let mut source = format!("Before.\r\n{image}\r\nBetween.\r\n{image}\r\nAfter.");
        let mut folds = Base64Folds::new(&source);
        for (near, inserted) in [("Before.", "🦀"), ("Between.", "字"), ("After.", "!")] {
            let at = source.find(near).unwrap() + near.len();
            source.insert_str(at, inserted);
            assert!(folds.try_shift_after_insert(&source, at, inserted));
            let fresh = Base64Folds::new(&source);
            assert_eq!(folds.ranges, fresh.ranges);
            assert_eq!(
                folds.project(&source, None).text,
                fresh.project(&source, None).text
            );
        }
    }

    #[test]
    fn try_shift_after_insert_rejects_fold_invalidation_and_wrap_dependencies() {
        let payload = "aB3/".repeat(32);
        let image = format!("![a](data:image/png;base64,{payload})");
        let almost_image = format!("![a](data:image/png;base64,{})", &payload[..127]);
        let row = &payload[..64];
        let almost_row = &row[..63];
        let invalidates = format!("{image}\n{payload}");
        let creates = format!("{image}\n{almost_image}");
        let wraps_into_edit = format!("{image}\r\n{row}\r\n{almost_row}");
        let wraps_from_edit = format!("{almost_row}\n{row}\n{image}");
        let wrapped = format!("Before.\n![a](data:image/png;base64,{row}\n{row}\nYQ==)\nAfter.");
        for (mut source, at, inserted, before, after) in [
            (invalidates, image.len() + 1, "!", 2, 1),
            (creates.clone(), creates.len() - 1, "/", 1, 2),
            (wraps_into_edit.clone(), wraps_into_edit.len(), "/", 1, 2),
            (wraps_from_edit, almost_row.len(), "/", 1, 2),
            (wrapped.clone(), "Before.".len(), "!", 1, 1),
            (wrapped.clone(), wrapped.len(), "!", 1, 1),
        ] {
            let mut folds = Base64Folds::new(&source);
            assert_eq!(folds.ranges.len(), before);
            source.insert_str(at, inserted);
            assert!(!folds.try_shift_after_insert(&source, at, inserted));
            assert_eq!(Base64Folds::new(&source).ranges.len(), after);
        }
    }

    #[test]
    fn folded_offsets_match_the_original_text_at_every_boundary() {
        let row = "ab3/".repeat(16);
        let text = format!("🦀中文\n{row}\r\n{row}\n🙂![图](data:image/png;base64,{row}{row})后");
        let folds = Base64Folds::new(&text);
        assert_eq!(folds.ranges.len(), 2);
        for at in (0..=text.len()).filter(|i| text.is_char_boundary(*i)) {
            assert_eq!(
                folds.utf16_at(&text, at),
                text[..at].encode_utf16().count() as u32
            );
        }
    }

    #[test]
    fn wrapped_payload_stops_before_the_next_editable_line() {
        for width in [64, 76] {
            let row = "ab3/".repeat(width / 4);
            let data = format!("{row}\r\n{row}\r\n{row}\r\nYQ==");
            let original = format!("![a](data:image/png;base64,{data})\n{data}\nNext");
            let folds = Base64Folds::new(&original);
            assert_eq!(
                folds.project(&original, None).text,
                original.replace(&data, "…")
            );
            let raw = format!("{row}\n{row}\nNext");
            assert_eq!(Base64Folds::new(&raw).project(&raw, None).text, "…\nNext");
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
