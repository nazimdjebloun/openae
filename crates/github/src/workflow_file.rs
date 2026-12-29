//! What a workflow file says about being started by hand: whether it has a
//! `workflow_dispatch` trigger, and its inputs. Reads only that corner of
//! the YAML, by indentation, which is how workflow files are written.

use forge::WorkflowInput;

/// A line with its indent, comments and trailing space dropped.
struct Line<'a> {
    indent: usize,
    text: &'a str,
}

fn lines(file: &str) -> Vec<Line<'_>> {
    file.lines()
        .filter_map(|line| {
            let text = strip_comment(line).trim_end();
            let trimmed = text.trim_start();
            if trimmed.is_empty() {
                return None;
            }
            Some(Line {
                indent: text.len() - trimmed.len(),
                text: trimmed,
            })
        })
        .collect()
}

/// The line without a `#` comment that starts it or follows a space,
/// outside quotes.
fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    let mut previous = ' ';
    for (at, char) in line.char_indices() {
        match quote {
            Some(open) if char == open => quote = None,
            Some(_) => {}
            None if char == '"' || char == '\'' => quote = Some(char),
            None if char == '#' && previous.is_whitespace() => return &line[..at],
            None => {}
        }
        previous = char;
    }
    line
}

/// `key: value` split, the key unquoted; `None` for a line that isn't one.
fn key_value(text: &str) -> Option<(&str, &str)> {
    let (key, value) = text.split_once(':')?;
    if !(value.is_empty() || value.starts_with(' ')) {
        return None;
    }
    Some((unquote(key.trim()), value.trim()))
}

fn unquote(text: &str) -> &str {
    let text = text.trim();
    for quote in ['"', '\''] {
        if let Some(inner) = text
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    text
}

/// The lines under `lines[at]`: those after it indented deeper.
fn children<'a, 'b>(lines: &'b [Line<'a>], at: usize) -> &'b [Line<'a>] {
    let indent = lines[at].indent;
    let end = lines[at + 1..]
        .iter()
        .position(|line| line.indent <= indent)
        .map_or(lines.len(), |offset| at + 1 + offset);
    &lines[at + 1..end]
}

/// The entries of a block: each line at its first line's indent, by index.
fn entries(block: &[Line<'_>]) -> Vec<usize> {
    let Some(first) = block.first() else {
        return Vec::new();
    };
    (0..block.len())
        .filter(|at| block[*at].indent == first.indent)
        .collect()
}

/// An inline list, `[a, b]`, or a single value.
fn inline_list(value: &str) -> Vec<String> {
    let inner = value
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(value);
    inner
        .split(',')
        .map(|item| unquote(item).to_owned())
        .filter(|item| !item.is_empty())
        .collect()
}

/// The inputs a workflow takes when started by hand; `None` when it has no
/// `workflow_dispatch` trigger.
pub(crate) fn dispatch_inputs(file: &str) -> Option<Vec<WorkflowInput>> {
    let lines = lines(file);
    let on = lines.iter().position(|line| {
        line.indent == 0
            && key_value(line.text).is_some_and(|(key, _)| key == "on" || key == "true")
    })?;
    let (_, value) = key_value(lines[on].text)?;
    if !value.is_empty() {
        // `on: workflow_dispatch` or `on: [push, workflow_dispatch]`.
        return inline_list(value)
            .iter()
            .any(|event| event == "workflow_dispatch")
            .then(Vec::new);
    }
    let triggers = children(&lines, on);
    let mut dispatch = None;
    for at in entries(triggers) {
        let text = triggers[at].text;
        if let Some(item) = text.strip_prefix("- ") {
            if unquote(item) == "workflow_dispatch" {
                return Some(Vec::new());
            }
        } else if key_value(text).is_some_and(|(key, _)| key == "workflow_dispatch") {
            dispatch = Some(at);
        }
    }
    let dispatch = dispatch?;
    let settings = children(triggers, dispatch);
    let Some(inputs) = entries(settings)
        .into_iter()
        .find(|at| key_value(settings[*at].text).is_some_and(|(key, _)| key == "inputs"))
    else {
        return Some(Vec::new());
    };
    let block = children(settings, inputs);
    let mut found = Vec::new();
    for at in entries(block) {
        let Some((name, _)) = key_value(block[at].text) else {
            continue;
        };
        let mut input = WorkflowInput {
            name: name.to_owned(),
            kind: "string".to_owned(),
            ..WorkflowInput::default()
        };
        let props = children(block, at);
        for prop in entries(props) {
            let Some((key, value)) = key_value(props[prop].text) else {
                continue;
            };
            let value = unquote(value);
            match key {
                "description" => input.description = Some(value.to_owned()),
                "required" => input.required = value == "true",
                "default" => input.default = Some(value.to_owned()),
                "type" => input.kind = value.to_owned(),
                "options" if !value.is_empty() => input.options = inline_list(value),
                "options" => {
                    input.options = children(props, prop)
                        .iter()
                        .filter_map(|line| line.text.strip_prefix('-'))
                        .map(|item| unquote(item).to_owned())
                        .collect();
                }
                _ => {}
            }
        }
        found.push(input);
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workflow_without_manual_dispatch_has_no_inputs() {
        assert_eq!(
            dispatch_inputs("name: CI\non: push\njobs:\n  test:\n    runs-on: ubuntu-latest\n"),
            None
        );
        assert_eq!(dispatch_inputs("name: CI\n"), None);
        assert_eq!(dispatch_inputs(""), None);
    }

    #[test]
    fn a_plain_dispatch_has_no_inputs() {
        assert_eq!(dispatch_inputs("on: workflow_dispatch\n"), Some(Vec::new()));
        assert_eq!(
            dispatch_inputs("on: [push, workflow_dispatch]\n"),
            Some(Vec::new())
        );
        assert_eq!(
            dispatch_inputs("on: workflow_dispatch # manual only\n"),
            Some(Vec::new())
        );
    }

    #[test]
    fn other_inline_triggers_do_not_include_dispatch() {
        assert_eq!(dispatch_inputs("on: push\n"), None);
        assert_eq!(dispatch_inputs("on: [push, pull_request]\n"), None);
        assert_eq!(dispatch_inputs("on: workflow_call\n"), None);
    }

    #[test]
    fn block_triggers_are_read_by_indentation() {
        let file = "\
name: Deploy
on:
  push:
    branches: [main]
  workflow_dispatch:
    inputs:
      env:
        description: \"Where to deploy\"
        required: true
        default: 'prod'
        type: choice
        options: [dev, \"prod\"]
      dry_run:
        type: boolean
        default: false
      version:
        description: \"Version # not a comment\" # trailing
        type: string
  pull_request:
    branches: [main]
jobs:
  deploy:
    runs-on: ubuntu-latest
";
        let inputs = dispatch_inputs(file).expect("dispatch inputs");
        assert_eq!(inputs.len(), 3, "{inputs:?}");

        let env = &inputs[0];
        assert_eq!(env.name, "env");
        assert_eq!(env.description.as_deref(), Some("Where to deploy"));
        assert!(env.required);
        assert_eq!(env.default.as_deref(), Some("prod"));
        assert_eq!(env.kind, "choice");
        assert_eq!(env.options, ["dev", "prod"]);

        let dry = &inputs[1];
        assert_eq!(dry.name, "dry_run");
        assert!(!dry.required);
        assert_eq!(dry.default.as_deref(), Some("false"));
        assert_eq!(dry.kind, "boolean");
        assert!(dry.options.is_empty());
        assert_eq!(dry.description, None);

        let version = &inputs[2];
        assert_eq!(version.name, "version");
        assert_eq!(
            version.description.as_deref(),
            Some("Version # not a comment")
        );
        assert_eq!(version.kind, "string");
        assert!(!version.required);
        assert_eq!(version.default, None);
    }

    #[test]
    fn list_style_options_are_read_too() {
        let file = "\
on:
  workflow_dispatch:
    inputs:
      target:
        type: choice
        options:
          - one
          - \"two words\"
      # a comment between inputs
      flag:
        type: boolean
";
        let inputs = dispatch_inputs(file).expect("dispatch inputs");
        assert_eq!(inputs.len(), 2);
        assert_eq!(inputs[0].name, "target");
        assert_eq!(inputs[0].kind, "choice");
        assert_eq!(inputs[0].options, ["one", "two words"]);
        assert_eq!(inputs[1].name, "flag");
        assert_eq!(inputs[1].kind, "boolean");
    }

    #[test]
    fn a_dispatch_without_inputs_returns_an_empty_list() {
        let file = "\
on:
  workflow_dispatch:
    inputs:
jobs:
  test:
    runs-on: ubuntu-latest
";
        assert_eq!(dispatch_inputs(file), Some(Vec::new()));
    }

    #[test]
    fn quoted_on_and_yaml_boolean_true_both_count_as_the_trigger() {
        assert_eq!(
            dispatch_inputs("'on': workflow_dispatch\n"),
            Some(Vec::new())
        );
        assert_eq!(
            dispatch_inputs("\"on\":\n  workflow_dispatch:\n"),
            Some(Vec::new())
        );
        assert_eq!(
            dispatch_inputs("true:\n  workflow_dispatch:\n"),
            Some(Vec::new())
        );
        // A nested key named `on` is not the top-level trigger.
        assert_eq!(
            dispatch_inputs("jobs:\n  on:\n    workflow_dispatch:\n"),
            None
        );
    }

    #[test]
    fn a_hash_inside_a_quoted_value_is_not_a_comment() {
        let file = "\
on:
  workflow_dispatch:
    inputs:
      message:
        description: 'use # for a comment'
        default: \"a # b\"
";
        let inputs = dispatch_inputs(file).expect("dispatch inputs");
        assert_eq!(
            inputs[0].description.as_deref(),
            Some("use # for a comment")
        );
        assert_eq!(inputs[0].default.as_deref(), Some("a # b"));
    }

    #[test]
    fn dispatch_trigger_written_without_a_value_works() {
        let file = "\
on:
  workflow_dispatch:
  push:
";
        assert_eq!(dispatch_inputs(file), Some(Vec::new()));
    }
}
