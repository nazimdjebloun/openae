//! What an agent does with a page: reads it as an outline, and works its
//! parts by the numbers the outline gives them.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::cdp::Trouble;
use crate::input::{Button, Held, Mouse};
use crate::page::Page;

/// How much of an outline is given.
const MOST_OUTLINE: usize = 40_000;

/// How long a click waits for a page it may lead to.
const FOLLOW: Duration = Duration::from_millis(300);

/// How long loading may take before the agent hears of it.
const LOAD: Duration = Duration::from_secs(15);

/// Roles that hold others and say nothing themselves.
const SILENT: &[&str] = &[
    "none",
    "generic",
    "GenericContainer",
    "InlineTextBox",
    "LineBreak",
    "presentation",
    "LayoutTable",
    "LayoutTableRow",
    "LayoutTableCell",
];

/// Roles an agent can do something with.
const WORKABLE: &[&str] = &[
    "button",
    "checkbox",
    "combobox",
    "link",
    "listbox",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "radio",
    "searchbox",
    "slider",
    "spinbutton",
    "switch",
    "tab",
    "textbox",
    "treeitem",
    "Iframe",
];

impl Page {
    /// The page as an outline: a line for each part, with what it is, what
    /// it says, and a number for those that can be worked.
    pub async fn outline(&self) -> Result<String, Trouble> {
        self.outline_within(usize::MAX)
            .await
            .map(Option::unwrap_or_default)
    }

    /// The outline, when it is no longer than `most` bytes. When it is, the
    /// numbers of the last one still count.
    pub async fn outline_within(&self, most: usize) -> Result<Option<String>, Trouble> {
        self.ask("Accessibility.enable", json!({})).await?;
        let tree = self.ask("Accessibility.getFullAXTree", json!({})).await?;
        let empty = Vec::new();
        let nodes = tree["nodes"].as_array().unwrap_or(&empty);
        let (outline, refs) = outline(nodes);
        if outline.len() > most {
            return Ok(None);
        }
        *self.refs.lock() = refs;
        Ok(Some(outline))
    }

    /// The node behind a number of the last outline.
    fn node(&self, number: usize) -> Result<i64, Trouble> {
        let refs = self.refs.lock();
        number
            .checked_sub(1)
            .and_then(|at| refs.get(at).copied())
            .ok_or_else(|| {
                Trouble::Refused(format!(
                    "There is no [{number}] on the page now. Read the page again for its numbers."
                ))
            })
    }

    /// Where the middle of a part is, once it is in view.
    async fn middle(&self, node: i64) -> Result<(f64, f64), Trouble> {
        let about = json!({ "backendNodeId": node });
        self.ask("DOM.scrollIntoViewIfNeeded", about.clone())
            .await?;
        let quads = self.ask("DOM.getContentQuads", about).await?;
        let corners: Vec<f64> = quads
            .pointer("/quads/0")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect();
        if corners.len() != 8 {
            return Err(Trouble::Refused("It has no place on the page.".to_owned()));
        }
        let middle = |from: usize| corners.iter().skip(from).step_by(2).sum::<f64>() / 4.;
        Ok((middle(0), middle(1)))
    }

    /// Clicks a part, `count` times in a row.
    pub async fn click(&self, number: usize, button: Button, count: usize) -> Result<(), Trouble> {
        let (x, y) = self.middle(self.node(number)?).await?;
        self.mouse_done(x, y, Mouse::Moved(None)).await?;
        for nth in 1..=count.clamp(1, 3) {
            self.mouse_done(x, y, Mouse::Pressed(button, nth)).await?;
            self.mouse(x, y, Mouse::Released(button, nth), Held::default());
        }
        self.follow().await;
        Ok(())
    }

    /// Puts the mouse over a part.
    pub async fn hover(&self, number: usize) -> Result<(), Trouble> {
        let (x, y) = self.middle(self.node(number)?).await?;
        self.mouse_done(x, y, Mouse::Moved(None)).await
    }

    /// Puts `text` in a field in place of what it had, or picks the option
    /// of a list that says so.
    pub async fn fill(&self, number: usize, text: &str) -> Result<(), Trouble> {
        // A list is set and says so; anything else is emptied, to be typed
        // in as a user would.
        const READY: &str = r#"function(text) {
            if (this instanceof HTMLSelectElement) {
                const wanted = text.trim().toLowerCase();
                const option = [...this.options].find(o =>
                    o.label.trim().toLowerCase() === wanted || o.value.toLowerCase() === wanted);
                if (!option) return "It has no such option. It has: "
                    + [...this.options].map(o => o.label.trim()).join(", ");
                this.value = option.value;
                this.dispatchEvent(new Event("input", { bubbles: true }));
                this.dispatchEvent(new Event("change", { bubbles: true }));
                return "done";
            }
            const field = this.matches("input,textarea,[contenteditable]") ? this
                : this.querySelector("input,textarea,[contenteditable]") || this;
            field.focus();
            if (field.select) field.select();
            else getSelection().selectAllChildren(field);
            const kind = field.type;
            if (["date","time","month","week","datetime-local","color","range"].includes(kind)) {
                const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
                set.call(field, text);
                field.dispatchEvent(new Event("input", { bubbles: true }));
                field.dispatchEvent(new Event("change", { bubbles: true }));
                return "done";
            }
            return "type";
        }"#;
        let node = self.node(number)?;
        self.ask(
            "DOM.scrollIntoViewIfNeeded",
            json!({ "backendNodeId": node }),
        )
        .await?;
        let ready = self
            .on_node(node, READY, json!([{ "value": text }]))
            .await?;
        match ready.as_str() {
            Some("type") if text.is_empty() => self.key("backspace", None, Held::default()),
            Some("type") => {
                self.ask("Input.insertText", json!({ "text": text }))
                    .await?;
            }
            Some("done") => {}
            Some(why) => return Err(Trouble::Refused(why.to_owned())),
            None => {}
        }
        Ok(())
    }

    /// Puts files in a file field, or in the one a label or button stands
    /// for, as if the user had picked them.
    pub async fn give(&self, number: usize, files: &[PathBuf]) -> Result<(), Trouble> {
        const FIELD: &str = r#"function() {
            const files = "input[type=file]";
            if (this.matches(files)) return this;
            if (this.control && this.control.matches(files)) return this.control;
            for (let at = this; at; at = at.parentElement) {
                const found = at.querySelectorAll(files);
                if (found.length === 1) return found[0];
                if (found.length > 1) break;
            }
            throw new Error("That is no field for files.");
        }"#;
        let node = self.node(number)?;
        let found = self
            .ask("DOM.resolveNode", json!({ "backendNodeId": node }))
            .await?;
        let field = self
            .ask(
                "Runtime.callFunctionOn",
                json!({
                    "objectId": found["object"]["objectId"],
                    "functionDeclaration": FIELD,
                }),
            )
            .await?;
        if let Some(why) = thrown(&field) {
            return Err(Trouble::Refused(why));
        }
        self.ask(
            "DOM.setFileInputFiles",
            json!({ "files": files, "objectId": field["result"]["objectId"] }),
        )
        .await?;
        Ok(())
    }

    /// Runs `function` with a node as `this`, and gives what it returns.
    async fn on_node(&self, node: i64, function: &str, args: Value) -> Result<Value, Trouble> {
        let found = self
            .ask("DOM.resolveNode", json!({ "backendNodeId": node }))
            .await?;
        let mut done = self
            .ask(
                "Runtime.callFunctionOn",
                json!({
                    "objectId": found["object"]["objectId"],
                    "functionDeclaration": function,
                    "arguments": args,
                    "returnByValue": true,
                }),
            )
            .await?;
        match thrown(&done) {
            Some(why) => Err(Trouble::Refused(why)),
            None => Ok(done["result"]["value"].take()),
        }
    }

    /// Presses a key where the cursor is, and waits for a page it leads to.
    pub async fn press(&self, key: &str, held: Held) -> Result<(), Trouble> {
        let single = (key.chars().count() == 1).then_some(key);
        for event in crate::input::key_events(&key.to_lowercase(), single, held) {
            self.ask("Input.dispatchKeyEvent", event).await?;
        }
        self.follow().await;
        Ok(())
    }

    /// Scrolls by this many points, down when positive.
    pub async fn scroll(&self, down: f64) -> Result<(), Trouble> {
        let room = self.viewport();
        let (x, y) = (f64::from(room.width) / 2., f64::from(room.height) / 2.);
        self.mouse_done(x, y, Mouse::Wheel { x: 0., y: down }).await
    }

    /// Runs JavaScript in the page and gives the result as JSON.
    pub async fn run(&self, script: &str) -> Result<String, Trouble> {
        let done = self
            .ask(
                "Runtime.evaluate",
                json!({
                    "expression": script,
                    "awaitPromise": true,
                    "returnByValue": true,
                    "userGesture": true,
                    "replMode": true,
                }),
            )
            .await?;
        if let Some(why) = thrown(&done) {
            return Err(Trouble::Refused(why));
        }
        let result = &done["result"];
        Ok(match (&result["value"], result["type"].as_str()) {
            (Value::Null, Some(kind)) if result["subtype"] != "null" => {
                let described = result["description"].as_str();
                described.unwrap_or(kind).to_owned()
            }
            (value, _) => serde_json::to_string_pretty(value).unwrap_or_default(),
        })
    }

    /// A picture of what is in view, as PNG in base64.
    pub async fn photograph(&self) -> Result<String, Trouble> {
        let mut wanted = json!({ "format": "png" });
        // A device's page is drawn as small as its tab shows it. That is no
        // reason to give small print here.
        let scale = self.scale();
        if scale < 1. {
            let room = self.viewport();
            let place = self.ask("Page.getLayoutMetrics", json!({})).await?;
            let view = &place["cssVisualViewport"];
            wanted["clip"] = json!({
                "x": view["pageX"],
                "y": view["pageY"],
                "width": room.width,
                "height": room.height,
                "scale": 1. / scale,
            });
        }
        let mut taken = self.ask("Page.captureScreenshot", wanted).await?;
        match taken["data"].take() {
            Value::String(data) => Ok(data),
            _ => Err(Trouble::Silent),
        }
    }

    /// What is selected on the page, in a field too. Takes it out when
    /// `cut`.
    pub async fn selected(&self, cut: bool) -> Result<String, Trouble> {
        const SELECTED: &str = r"(() => {
            const field = document.activeElement;
            if (field && typeof field.selectionStart === 'number' && field.type !== 'password')
                return field.value.slice(field.selectionStart, field.selectionEnd);
            return String(getSelection());
        })()";
        let text = self
            .ask(
                "Runtime.evaluate",
                json!({ "expression": SELECTED, "returnByValue": true }),
            )
            .await?;
        let text = text["result"]["value"].as_str().unwrap_or_default();
        if cut && !text.is_empty() {
            self.key("delete", None, Held::default());
        }
        Ok(text.to_owned())
    }

    /// Pastes `text`: a page that handles pasting itself gets to.
    pub async fn paste(&self, text: &str) -> Result<(), Trouble> {
        let script = format!(
            "(() => {{
                const data = new DataTransfer();
                data.setData('text/plain', {});
                return (document.activeElement || document.body).dispatchEvent(new ClipboardEvent(
                    'paste', {{ clipboardData: data, bubbles: true, cancelable: true }}));
            }})()",
            Value::from(text)
        );
        let left_to_us = self
            .ask(
                "Runtime.evaluate",
                json!({ "expression": script, "returnByValue": true }),
            )
            .await?;
        if left_to_us["result"]["value"] != false {
            self.insert(text);
        }
        Ok(())
    }

    /// The mouse pointer the page wants at `(x, y)`, by its CSS name.
    pub async fn pointer(&self, x: f64, y: f64) -> Result<String, Trouble> {
        let script = format!(
            "(() => {{
                let at = document.elementFromPoint({x}, {y});
                while (at && at.shadowRoot) {{
                    const inner = at.shadowRoot.elementFromPoint({x}, {y});
                    if (!inner || inner === at) break;
                    at = inner;
                }}
                if (!at) return 'default';
                const wants = getComputedStyle(at).cursor;
                if (wants !== 'auto') return wants;
                if (at.closest('a[href]')) return 'pointer';
                if (at.matches('input:not([type=button],[type=submit],[type=checkbox],[type=radio],[type=range],[type=color],[type=file],[type=reset]),textarea')
                    || at.isContentEditable) return 'text';
                const spot = document.caretRangeFromPoint({x}, {y});
                return spot && spot.startContainer.nodeType === 3
                    && spot.startContainer.parentElement === at ? 'text' : 'default';
            }})()"
        );
        let wants = self
            .ask(
                "Runtime.evaluate",
                json!({ "expression": script, "returnByValue": true, "silent": true }),
            )
            .await?;
        Ok(wants["result"]["value"]
            .as_str()
            .unwrap_or("default")
            .to_owned())
    }

    /// Whether `text` is on the page now.
    pub async fn shows(&self, text: &str) -> Result<bool, Trouble> {
        let script = format!(
            "!!document.body && document.body.innerText.includes({})",
            Value::from(text)
        );
        let shown = self
            .ask(
                "Runtime.evaluate",
                json!({ "expression": script, "returnByValue": true }),
            )
            .await?;
        Ok(shown["result"]["value"] == true)
    }

    /// Waits until it has loaded, or for a while. Says whether it has.
    pub async fn loaded(&self) -> bool {
        let started = Instant::now();
        while started.elapsed() < LOAD {
            if !self.state().loading || self.dialog().is_some() {
                return true;
            }
            smol::Timer::after(Duration::from_millis(50)).await;
        }
        false
    }

    /// Waits for what a click or key may have started.
    async fn follow(&self) {
        smol::Timer::after(FOLLOW).await;
        let started = Instant::now();
        while self.opening.load(Ordering::Acquire) > 0 && started.elapsed() < LOAD {
            smol::Timer::after(Duration::from_millis(20)).await;
        }
        self.loaded().await;
    }
}

/// What a script threw.
fn thrown(done: &Value) -> Option<String> {
    let details = done.get("exceptionDetails")?;
    let words = details["exception"]["description"]
        .as_str()
        .or(details["exception"]["value"].as_str())
        .or(details["text"].as_str());
    Some(words.unwrap_or("The script failed.").to_owned())
}

/// Writes the outline of `nodes`, and gives the nodes behind its numbers.
fn outline(nodes: &[Value]) -> (String, Vec<i64>) {
    let by_id: std::collections::HashMap<&str, &Value> = nodes
        .iter()
        .filter_map(|node| Some((node["nodeId"].as_str()?, node)))
        .collect();
    let mut writer = Writer {
        by_id,
        text: String::new(),
        refs: Vec::new(),
        full: false,
    };
    if let Some(root) = nodes.first() {
        writer.write(root, 0, "");
    }
    if writer.full {
        writer.text.push_str("(the rest of the page is left out)\n");
    }
    (writer.text, writer.refs)
}

struct Writer<'a> {
    by_id: std::collections::HashMap<&'a str, &'a Value>,
    text: String,
    refs: Vec<i64>,
    full: bool,
}

impl Writer<'_> {
    fn write(&mut self, node: &Value, depth: usize, around: &str) {
        if self.text.len() > MOST_OUTLINE || depth > 200 {
            self.full = true;
            return;
        }
        let said = |field: &str| node[field]["value"].as_str().unwrap_or_default().trim();
        let (role, name) = (said("role"), said("name"));
        let ignored = node["ignored"] == true || SILENT.contains(&role) || role.is_empty();
        // Text that only repeats the name of what it is in.
        let repeats = role == "StaticText" && (name.is_empty() || around.contains(name));
        let mut below = depth;
        if !ignored && !repeats {
            self.line(node, role, name, depth);
            below += 1;
        }
        let around = if ignored { around } else { name };
        for child in node["childIds"].as_array().into_iter().flatten() {
            let child = child.as_str().and_then(|id| self.by_id.get(id)).copied();
            if let Some(child) = child {
                self.write(child, below, around);
            }
        }
    }

    fn line(&mut self, node: &Value, role: &str, name: &str, depth: usize) {
        self.text.extend(std::iter::repeat_n("  ", depth));
        if role == "StaticText" {
            let _ = writeln!(self.text, "{}", one_line(name));
            return;
        }
        let role = if role == "RootWebArea" { "page" } else { role };
        self.text.push_str(role);
        if !name.is_empty() {
            let _ = write!(self.text, " \"{}\"", one_line(name));
        }
        let mut focusable = false;
        for property in node["properties"].as_array().into_iter().flatten() {
            let value = &property["value"]["value"];
            let on = *value == true || *value == "true";
            match property["name"].as_str().unwrap_or_default() {
                "focusable" => focusable = on,
                "focused" if on => self.text.push_str(" focused"),
                "disabled" if on => self.text.push_str(" disabled"),
                "required" if on => self.text.push_str(" required"),
                "selected" if on => self.text.push_str(" selected"),
                "checked" if on => self.text.push_str(" checked"),
                "expanded" => self
                    .text
                    .push_str(if on { " expanded" } else { " collapsed" }),
                "level" => {
                    let _ = write!(self.text, " {value}");
                }
                "invalid" if on => self.text.push_str(" invalid"),
                _ => {}
            }
        }
        let value = match &node["value"]["value"] {
            Value::String(value) => value.clone(),
            Value::Null => String::new(),
            value => value.to_string(),
        };
        if !value.is_empty() && value != name {
            let _ = write!(self.text, " = \"{}\"", one_line(&value));
        }
        if (focusable || WORKABLE.contains(&role))
            && role != "page"
            && let Some(id) = node["backendDOMNodeId"].as_i64()
        {
            self.refs.push(id);
            let _ = write!(self.text, " [{}]", self.refs.len());
        }
        self.text.push('\n');
    }
}

fn one_line(text: &str) -> String {
    const LONGEST: usize = 300;
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.len() <= LONGEST {
        return line;
    }
    format!("{}…", &line[..line.floor_char_boundary(LONGEST)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(text: &str) -> Value {
        json!({ "value": text })
    }

    fn node(id: &str, role: &str, name: &str, children: &[&str]) -> Value {
        json!({
            "nodeId": id,
            "role": field(role),
            "name": field(name),
            "childIds": children,
        })
    }

    #[test]
    fn one_line_collapses_whitespace_and_cuts_long_text_at_a_boundary() {
        assert_eq!(one_line("  a \n\t b   c "), "a b c");
        assert_eq!(one_line(""), "");
        let long = "a".repeat(301);
        let cut = one_line(&long);
        assert_eq!(cut, format!("{}…", "a".repeat(300)));
        let unicode = "é".repeat(200);
        let cut = one_line(&unicode);
        assert_eq!(cut, format!("{}…", "é".repeat(150)));
    }

    #[test]
    fn thrown_finds_the_script_error_message() {
        assert_eq!(
            thrown(&json!({"exceptionDetails": {"exception": {"description": "TypeError: x"}}})),
            Some("TypeError: x".to_owned())
        );
        assert_eq!(
            thrown(&json!({"exceptionDetails": {"exception": {"value": "bad"}}})),
            Some("bad".to_owned())
        );
        assert_eq!(
            thrown(&json!({"exceptionDetails": {"text": "Uncaught"}})),
            Some("Uncaught".to_owned())
        );
        assert_eq!(
            thrown(&json!({"exceptionDetails": {}})),
            Some("The script failed.".to_owned())
        );
        assert_eq!(thrown(&json!({})), None);
    }

    #[test]
    fn outline_writes_roles_names_text_and_skips_repeated_text() {
        let nodes = vec![
            node("1", "RootWebArea", "Shop", &["2", "3", "4"]),
            node("2", "link", "Home", &[]),
            node("3", "StaticText", "Hello   world", &[]),
            {
                let mut n = node("4", "button", "Submit", &["5"]);
                n["backendDOMNodeId"] = json!(42);
                n
            },
            node("5", "StaticText", "Submit", &[]),
        ];
        let (text, refs) = outline(&nodes);
        assert_eq!(
            text,
            "page \"Shop\"\n  link \"Home\"\n  Hello world\n  button \"Submit\" [1]\n"
        );
        assert_eq!(refs, [42]);
    }

    #[test]
    fn outline_emits_properties_values_and_references_in_order() {
        let textbox = json!({
            "nodeId": "1",
            "role": field("textbox"),
            "name": field("Name"),
            "value": field("old value"),
            "properties": [
                {"name": "focusable", "value": {"value": true}},
                {"name": "required", "value": {"value": "true"}},
                {"name": "invalid", "value": {"value": true}}
            ],
            "backendDOMNodeId": 7,
            "childIds": [],
        });
        let slider = json!({
            "nodeId": "2",
            "role": field("slider"),
            "name": field("Volume"),
            "value": {"value": 5},
            "properties": [
                {"name": "level", "value": {"value": 2}},
                {"name": "expanded", "value": {"value": false}},
                {"name": "checked", "value": {"value": "true"}}
            ],
            "backendDOMNodeId": 8,
            "childIds": [],
        });
        let (text, refs) = outline(&[textbox]);
        assert_eq!(
            text,
            "textbox \"Name\" required invalid = \"old value\" [1]\n"
        );
        assert_eq!(refs, [7]);

        let (text, refs) = outline(&[slider]);
        assert_eq!(text, "slider \"Volume\" 2 collapsed checked = \"5\" [1]\n");
        assert_eq!(refs, [8]);
    }

    #[test]
    fn outline_skips_silent_and_ignored_nodes_but_keeps_their_children() {
        let mut ignored = node("2", "button", "Not shown", &["3"]);
        ignored["ignored"] = json!(true);
        let nodes = vec![
            node("1", "RootWebArea", "Page", &["2", "4"]),
            ignored,
            {
                let mut n = node("3", "StaticText", "Kept text", &[]);
                n["backendDOMNodeId"] = json!(9);
                n
            },
            node("4", "paragraph", "Prose", &[]),
        ];
        let (text, refs) = outline(&nodes);
        assert_eq!(text, "page \"Page\"\n  Kept text\n  paragraph \"Prose\"\n");
        assert!(refs.is_empty());
    }

    #[test]
    fn outline_marks_a_tree_that_is_cut_short() {
        // A chain deeper than the writer follows.
        let mut nodes = Vec::new();
        for at in 0..=205 {
            let id = at.to_string();
            let child = (at + 1).to_string();
            let children: Vec<&str> = if at < 205 {
                vec![child.as_str()]
            } else {
                vec![]
            };
            nodes.push(node(&id, "group", &format!("level {at}"), &children));
        }
        let (text, _) = outline(&nodes);
        assert!(
            text.ends_with("(the rest of the page is left out)\n"),
            "{text:?}"
        );
        assert!(text.contains("group \"level 0\""), "{text:?}");
        assert!(!text.contains("level 205"), "{text:?}");
    }

    #[test]
    fn a_link_value_or_name_alone_does_not_repeat() {
        let checkbox = json!({
            "nodeId": "1",
            "role": field("checkbox"),
            "name": field("Agree"),
            "value": field("Agree"),
            "backendDOMNodeId": 3,
            "childIds": [],
        });
        let (text, refs) = outline(&[checkbox]);
        assert_eq!(text, "checkbox \"Agree\" [1]\n");
        assert_eq!(refs, [3]);
    }
}
