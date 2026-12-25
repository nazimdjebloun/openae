//! What one edit changed, as lines in the way of a patch:
//!
//! ```text
//! @@ -39,2 +39,2 @@
//!  let a = 1;
//! -let b = 2;
//! +let b = 3;
//! ```
//!
//! An edit of several files has a `+++ path` line before each one's.

use serde_json::Value;

/// All of a file that wasn't there before.
pub(crate) fn added(text: &str) -> Option<String> {
    whole(text, '+')
}

/// All of a file that is gone.
pub(crate) fn removed(text: &str) -> Option<String> {
    whole(text, '-')
}

fn whole(text: &str, sign: char) -> Option<String> {
    let count = text.lines().count();
    if count == 0 {
        return None;
    }
    let mut out = match sign {
        '+' => format!("@@ -0,0 +1,{count} @@"),
        _ => format!("@@ -1,{count} +0,0 @@"),
    };
    for line in text.lines() {
        out.push('\n');
        out.push(sign);
        out.push_str(line);
    }
    Some(out)
}

/// One text put in another's place, where nobody says at which line.
pub(crate) fn replaced(old: &str, new: &str) -> Option<String> {
    let line = |sign: char| move |line: &str| format!("\n{sign}{line}");
    let lines: String = old
        .lines()
        .map(line('-'))
        .chain(new.lines().map(line('+')))
        .collect();
    (!lines.is_empty()).then(|| format!("@@ … @@{lines}"))
}

/// The hunks of a patch, without the lines that name its files.
pub(crate) fn of_patch(patch: &str) -> Option<String> {
    let start = patch
        .match_indices("@@")
        .map(|(at, _)| at)
        .find(|at| *at == 0 || patch[..*at].ends_with('\n'))?;
    Some(patch[start..].trim_end().to_string())
}

/// The hunks Claude Code tells beside an edit's result, and all of a file it
/// made.
pub(crate) fn of_claude(result: &Value) -> Option<String> {
    let hunks = result.get("structuredPatch")?.as_array()?;
    if hunks.is_empty() {
        let made = result.get("type").and_then(Value::as_str) == Some("create");
        let content = result.get("content").and_then(Value::as_str);
        return content.filter(|_| made).and_then(added);
    }
    let mut out = String::new();
    for hunk in hunks {
        let number = |name: &str| hunk.get(name).and_then(Value::as_u64).unwrap_or(0);
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@",
            number("oldStart"),
            number("oldLines"),
            number("newStart"),
            number("newLines")
        ));
        let lines = hunk.get("lines").and_then(Value::as_array);
        for line in lines.into_iter().flatten().filter_map(Value::as_str) {
            out.push('\n');
            out.push_str(line);
        }
    }
    Some(out)
}

/// The changes of several files under one another, each by its path when there
/// is more than one.
pub(crate) fn of_files(files: Vec<(String, String)>) -> Option<String> {
    let several = files.len() > 1;
    let parts: Vec<String> = files
        .into_iter()
        .map(|(path, change)| {
            if several {
                format!("+++ {path}\n{change}")
            } else {
                change
            }
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}
