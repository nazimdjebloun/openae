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
