//! What a call of one of openAE's own tools is about, in the few words the
//! chat has room for: the address it opens, or the command it runs. It is
//! kept on a line of its own in front of the tool's result.

use serde_json::Value;

use crate::tools::{browser_twin, own_tool};

const MARK: &str = "[about: ";

/// How long those words get.
const MOST: usize = 160;

/// The line for a call of `name` with `input`. `None` when the tool isn't
/// one of openAE's, or like one of them.
pub(crate) fn asked(name: &str, input: &Value) -> Option<String> {
    let tool = own_tool(name).or_else(|| browser_twin(name))?;
    let read;
    let input = match input {
        // Some send what they pass as text.
        Value::String(text) => {
            read = serde_json::from_str(text).unwrap_or_default();
            &read
        }
        input => input,
    };
    Some(format!("{MARK}{}]", words(tool, input)))
}

/// Splits a tool's summary into what the call was about, when it says so,
/// and the rest.
pub fn split_asked(summary: &str) -> (Option<&str>, &str) {
    let (first, rest) = summary.split_once('\n').unwrap_or((summary, ""));
    match first
        .strip_prefix(MARK)
        .and_then(|line| line.strip_suffix(']'))
    {
        Some(about) => (Some(about), rest),
        None => (None, summary),
    }
}

/// `result` under the line `asked` starts with, unless it has its own.
pub(crate) fn keep_asked(asked: &str, result: String) -> String {
    match split_asked(asked).0 {
        Some(about) if split_asked(&result).0.is_none() => format!("{MARK}{about}]\n{result}"),
        _ => result,
    }
}

/// How much a call tells about a step that made several: doing something
/// says more than looking at what came of it.
pub(crate) fn weight(tool: &str) -> u8 {
    match tool {
        "terminal_list" | "browser_list" | "browser_console" | "browser_network" | "tab_list" => 0,
        "conversation_read" | "github_list" | "pr_read" | "issue_read" | "ci_read" | "ci_wait"
        | "chat_look" | "chat_wait" | "terminal_read" | "terminal_wait" | "browser_read"
        | "browser_wait" | "browser_screenshot" => 1,
        // Mostly to read something off the page.
        "browser_run" => 2,
        _ => 3,
    }
}

fn words(tool: &str, input: &Value) -> String {
    let text = |name: &str| {
        input
            .get(name)
            .and_then(Value::as_str)
            .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|text| !text.is_empty())
    };
    let list = |name: &str| -> Vec<&str> {
        let items = input.get(name).and_then(Value::as_array);
        items
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    };
    let quoted = |text: String| format!("\"{text}\"");
    let number = |name: &str| input.get(name).and_then(Value::as_u64);
    let pull = || match number("pull") {
        Some(number) => format!("PR #{number}"),
        None => "this branch's PR".to_owned(),
    };
    let words = match tool {
        "terminal_open" => text("command").or_else(|| text("name")),
        "terminal_write" => {
            let typed = text("text").into_iter();
            let pressed = list("keys").into_iter().map(str::to_owned);
            Some(typed.chain(pressed).collect::<Vec<_>>().join(" "))
        }
        "terminal_wait" => text("for").map(quoted),
        "conversation_read" => text("search").map(quoted),
        "browser_open" | "browser_navigate" => {
            text("address").or_else(|| text("url")).map(|address| {
                match address.as_str() {
                    "back" => "the page before",
                    "forward" => "the page after",
                    "reload" => "the same page again",
                    address => address
                        .trim_start_matches("https://")
                        .trim_start_matches("http://")
                        .trim_end_matches('/'),
                }
                .to_owned()
            })
        }
        "browser_wait" => text("for")
            .map(quoted)
            .or_else(|| text("gone").map(|gone| format!("\"{gone}\" to go"))),
        "browser_press" => text("key"),
        "browser_resize" => text("size"),
        "browser_run" => text("script"),
        "browser_upload" => {
            let names = list("files").into_iter().map(|file| {
                let name = file.rsplit(['/', '\\']).next();
                name.unwrap_or(file).to_owned()
            });
            Some(names.collect::<Vec<_>>().join(", "))
        }
        "file_open" => text("file").map(|file| match number("line") {
            Some(line) => format!("{file}:{line}"),
            None => file,
        }),
        "file_note" | "diff_open" => text("file"),
        "history_open" => text("file").or_else(|| text("commit").map(|at| format!("at {at}"))),
        "github_open" => Some(match (number("issue"), number("run")) {
            (Some(issue), _) => format!("issue #{issue}"),
            (None, Some(_)) => "a CI run".to_owned(),
            (None, None) => pull(),
        }),
        "github_list" => Some(
            match text("kind").as_deref() {
                Some("issue") => "issues",
                Some("run") => "CI runs",
                _ => "pull requests",
            }
            .to_owned(),
        ),
        "pr_read" | "pr_reply" => Some(pull()),
        "pr_draft" => Some("a pull request".to_owned()),
        "issue_read" => number("issue").map(|issue| format!("issue #{issue}")),
        "ci_read" | "ci_wait" => Some(match (number("run"), number("pull")) {
            (None, Some(pull)) => format!("CI of PR #{pull}"),
            _ => "CI".to_owned(),
        }),
        "ci_rerun" => Some("CI".to_owned()),
        "chat_start" => text("title").map(quoted),
        // What is filled in may be a password: it isn't repeated.
        _ => None,
    };
    let words = words.unwrap_or_default();
    match words.char_indices().nth(MOST) {
        Some((end, _)) => format!("{}…", &words[..end]),
        None => words,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn about(tool: &str, input: Value) -> String {
        let line = asked(&crate::tools::full_name(tool), &input).expect("one of openAE's");
        split_asked(&line).0.expect("marked").to_owned()
    }

    #[test]
    fn a_call_is_told_in_a_few_words() {
        let page = json!({ "address": "http://localhost:3000/docs/" });
        assert_eq!(about("browser_open", page), "localhost:3000/docs");
        let back = json!({ "address": "back" });
        assert_eq!(about("browser_navigate", back), "the page before");
        let typed = json!({ "text": "npm\n test", "keys": ["enter"] });
        assert_eq!(about("terminal_write", typed), "npm test enter");
        let files = json!({ "files": ["a/logo.png", "b.txt"] });
        assert_eq!(about("browser_upload", files), "logo.png, b.txt");
        assert_eq!(about("pr_read", json!({ "pull": 12 })), "PR #12");
        assert_eq!(about("pr_read", json!({})), "this branch's PR");
        let line = json!({ "file": "src/a.rs", "line": 4 });
        assert_eq!(about("file_open", line), "src/a.rs:4");
        // Sent as text.
        assert_eq!(about("terminal_open", json!(r#"{"command":"ls"}"#)), "ls");
        assert_eq!(asked("Bash", &json!({ "command": "ls" })), None);
    }

    #[test]
    fn what_is_filled_in_is_not_repeated() {
        let secret = json!({ "page": "p1", "element": 3, "text": "hunter2" });
        assert_eq!(about("browser_fill", secret), "");
    }

    #[test]
    fn it_stays_in_front_of_the_result() {
        let kept = keep_asked("[about: ls]", "done\nwell".to_owned());
        assert_eq!(split_asked(&kept), (Some("ls"), "done\nwell"));
        assert_eq!(keep_asked("[about: other]", kept.clone()), kept);
        assert_eq!(keep_asked("ls", "done".to_owned()), "done");
        assert_eq!(split_asked("a\nb"), (None, "a\nb"));
    }
}
