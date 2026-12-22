/// One line of a patch, numbered on the side(s) it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PatchLine {
    /// `@@ -1,7 +1,8 @@ ...`
    Hunk(String),
    Context {
        old: u32,
        new: u32,
        text: String,
    },
    Removed {
        old: u32,
        text: String,
    },
    Added {
        new: u32,
        text: String,
    },
    /// `\ No newline at end of file`, and anything else unnumbered.
    Note(String),
}

/// Reads a unified patch into numbered lines.
pub(super) fn parse_patch(patch: &str) -> Vec<PatchLine> {
    let (mut old, mut new) = (0u32, 0u32);
    let mut lines = Vec::new();
    for line in patch.lines() {
        if let Some(header) = line.strip_prefix("@@") {
            // `@@ -a,b +c,d @@`
            let mut parts = header.split_whitespace();
            let start = |part: Option<&str>, sign: char| {
                part.and_then(|part| part.strip_prefix(sign))
                    .and_then(|part| part.split(',').next())
                    .and_then(|start| start.parse::<u32>().ok())
                    .unwrap_or(1)
            };
            old = start(parts.next(), '-');
            new = start(parts.next(), '+');
            lines.push(PatchLine::Hunk(line.to_owned()));
        } else if let Some(text) = line.strip_prefix('+') {
            lines.push(PatchLine::Added {
                new,
                text: text.to_owned(),
            });
            new += 1;
        } else if let Some(text) = line.strip_prefix('-') {
            lines.push(PatchLine::Removed {
                old,
                text: text.to_owned(),
            });
            old += 1;
        } else if line.starts_with('\\') {
            lines.push(PatchLine::Note(line.to_owned()));
        } else {
            let text = line.strip_prefix(' ').unwrap_or(line);
            lines.push(PatchLine::Context {
                old,
                new,
                text: text.to_owned(),
            });
            old += 1;
            new += 1;
        }
    }
    lines
}
