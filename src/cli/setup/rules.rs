//! Marker-delimited upserts of the agent rule `setup` installs.

pub const BEGIN_MARKER: &str = "<!-- context-init:begin -->";
pub const END_MARKER: &str = "<!-- context-init:end -->";

/// Where `marker` stands alone on its line; a marker quoted in prose does not count.
pub fn marker_lines(text: &str, marker: &str) -> Vec<usize> {
    let mut at = 0;
    text.split_inclusive('\n')
        .filter_map(|line| {
            let start = at;
            at += line.len();
            (line.trim() == marker).then(|| start + line.len() - line.trim_start().len())
        })
        .collect()
}

/// Replaces the marker-delimited block in `existing` with `body`, or appends the block
/// (after one blank line) when there is none. Text outside the markers is untouched.
pub fn upsert_marked_block(existing: Option<&str>, body: &str) -> String {
    let block = format!("{BEGIN_MARKER}\n{}\n{END_MARKER}", body.trim_end());
    let existing = existing.unwrap_or("");
    let begins = marker_lines(existing, BEGIN_MARKER);
    // Only an END and the BEGIN nearest above it are a block; a lone marker is the user's text.
    let pair = marker_lines(existing, END_MARKER)
        .into_iter()
        .find_map(|end| Some((*begins.iter().rfind(|&&b| b < end)?, end)));
    if let Some((start, end)) = pair {
        let after = &existing[end + END_MARKER.len()..];
        return format!("{}{block}{after}", &existing[..start]);
    }
    let head = existing.trim_end();
    if head.is_empty() {
        format!("{block}\n")
    } else {
        format!("{head}\n\n{block}\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_marked_block_is_idempotent() {
        let once = upsert_marked_block(Some("# My rules\n"), "body v1");
        let twice = upsert_marked_block(Some(&once), "body v1");
        assert_eq!(once, twice);
        assert_eq!(twice.matches(BEGIN_MARKER).count(), 1);
        let updated = upsert_marked_block(Some(&twice), "body v2");
        assert!(
            updated.contains("body v2") && !updated.contains("body v1"),
            "{updated}"
        );
        assert_eq!(updated.matches(BEGIN_MARKER).count(), 1);
    }

    #[test]
    fn upsert_marked_block_never_replaces_the_users_text() {
        for mine in [
            format!("{BEGIN_MARKER}\nmy own rule.\n"),
            format!("Text between `{BEGIN_MARKER}` and `{END_MARKER}` is generated.\n"),
            format!("{END_MARKER}\nmine\n"),
        ] {
            let once = upsert_marked_block(Some(&mine), "body v1");
            let twice = upsert_marked_block(Some(&once), "body v2");
            assert!(twice.starts_with(&mine), "{twice}");
            assert!(
                twice.contains("body v2") && !twice.contains("body v1"),
                "{twice}"
            );
        }
    }

    #[test]
    fn upsert_marked_block_preserves_surrounding_text() {
        let existing = format!("before\n\n{BEGIN_MARKER}\nold\n{END_MARKER}\n\nafter\n");
        let out = upsert_marked_block(Some(&existing), "new");
        assert!(out.starts_with("before\n"), "{out}");
        assert!(out.ends_with("after\n"), "{out}");
        assert!(out.contains("new") && !out.contains("old"), "{out}");
        assert_eq!(
            upsert_marked_block(None, "x"),
            format!("{BEGIN_MARKER}\nx\n{END_MARKER}\n")
        );
    }
}
