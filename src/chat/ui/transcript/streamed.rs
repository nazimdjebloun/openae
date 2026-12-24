//! The text of a long reply while it is being written.
//!
//! Every few words of it draw the row again, and a row is measured whole. So
//! what was already said is cut into blocks that no longer change: each is
//! measured once per width, and only those in view are drawn. A word then
//! costs the same after ten pages as after one.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::{
    App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    Pixels, SharedString, Style, TextStyle, Window, WrappedLine, point, px, relative, size,
};

/// How long a block gets, in bytes, before it ends with the running line.
const BLOCK: usize = 2000;

/// See the module's docs.
pub(super) struct Streamed {
    id: ElementId,
    text: SharedString,
}

impl Streamed {
    pub(super) fn new(id: impl Into<ElementId>, text: &str) -> Self {
        Self {
            id: id.into(),
            text: text.to_owned().into(),
        }
    }
}

/// The text so far, kept from one frame to the next.
#[derive(Default)]
pub(super) struct Blocks {
    /// The ones that no longer change, without the line break after each.
    settled: Vec<SharedString>,
    /// What comes after them.
    rest: SharedString,
    /// The height of each settled block, as far as they were measured with
    /// [`Self::measured_for`].
    heights: Vec<Pixels>,
    measured_for: Option<(Option<Pixels>, Pixels, Pixels)>,
}

impl Blocks {
    /// Takes over `text`, which nearly always is what there was and more.
    fn follow(&mut self, text: &str) {
        let mut at = 0;
        let same = self.settled.iter().all(|block| {
            let there = text[at..].starts_with(block.as_ref())
                && text.as_bytes().get(at + block.len()) == Some(&b'\n');
            at += block.len() + 1;
            there
        });
        if !same {
            *self = Self::default();
            at = 0;
        }
        while let Some(end) = block_end(&text[at..]) {
            self.settled.push(text[at..at + end].to_owned().into());
            at += end + 1;
        }
        self.rest = text[at..].to_owned().into();
    }

    /// The height of all of it, `width` wide.
    fn measure(&mut self, look: &Look, width: Option<Pixels>, window: &Window) -> Pixels {
        let measured_for = Some((width, look.font_size, look.line_height));
        if self.measured_for != measured_for {
            self.measured_for = measured_for;
            self.heights.clear();
        }
        for block in &self.settled[self.heights.len()..] {
            self.heights
                .push(look.height(&look.shape(block, width, window)));
        }
        let rest = look.height(&look.shape(&self.rest, width, window));
        self.heights.iter().fold(rest, |sum, height| sum + *height)
    }
}

/// Where the first block of `text` ends: at the first line break past
/// [`BLOCK`]. None while that is still being written.
fn block_end(text: &str) -> Option<usize> {
    let after = text.as_bytes().get(BLOCK..)?;
    Some(BLOCK + after.iter().position(|byte| *byte == b'\n')?)
}

/// How the text is set.
#[derive(Clone)]
pub(super) struct Look {
    style: TextStyle,
    font_size: Pixels,
    line_height: Pixels,
}

impl Look {
    fn shape(
        &self,
        text: &SharedString,
        width: Option<Pixels>,
        window: &Window,
    ) -> Vec<WrappedLine> {
        let run = self.style.to_run(text.len());
        window
            .text_system()
            .shape_text(text.clone(), self.font_size, &[run], width, None)
            .map(|lines| lines.into_vec())
            .unwrap_or_default()
    }

    fn height(&self, lines: &[WrappedLine]) -> Pixels {
        lines
            .iter()
            .fold(px(0.), |sum, line| sum + line.size(self.line_height).height)
    }
}

impl Element for Streamed {
    type RequestLayoutState = (Rc<RefCell<Blocks>>, Look);
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let style = window.text_style();
        let rem = window.rem_size();
        let look = Look {
            font_size: style.font_size.to_pixels(rem),
            line_height: style.line_height_in_pixels(rem),
            style,
        };
        let blocks = match id {
            Some(id) => window.with_element_state(id, |kept: Option<Rc<RefCell<Blocks>>>, _| {
                let blocks = kept.unwrap_or_default();
                (blocks.clone(), blocks)
            }),
            None => Rc::default(),
        };
        blocks.borrow_mut().follow(&self.text);

        let mut full = Style::default();
        full.size.width = relative(1.).into();
        let (measured, set) = (blocks.clone(), look.clone());
        let layout = window.request_measured_layout(full, move |known, available, window, _| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            let height = measured.borrow_mut().measure(&set, width, window);
            size(width.unwrap_or_default(), height)
        });
        (layout, (blocks, look))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (blocks, look): &mut Self::RequestLayoutState,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut blocks = blocks.borrow_mut();
        let width = Some(bounds.size.width);
        // The width it was given can differ from the one it was measured for.
        blocks.measure(look, width, window);
        let view = window.content_mask().bounds;
        let mut top = bounds.top();
        let last = (&blocks.rest, None);
        let settled = blocks.settled.iter().zip(blocks.heights.iter().map(Some));
        for (text, height) in settled.chain([last]) {
            let bottom = height.map(|height| top + *height);
            if top > view.bottom() {
                break;
            }
            if bottom.is_none_or(|bottom| bottom >= view.top()) {
                let mut line_top = top;
                for line in look.shape(text, width, window) {
                    let height = line.size(look.line_height).height;
                    if line_top + height >= view.top() && line_top <= view.bottom() {
                        line.paint(
                            point(bounds.left(), line_top),
                            look.line_height,
                            look.style.text_align,
                            Some(bounds),
                            window,
                            cx,
                        )
                        .ok();
                    }
                    line_top += height;
                }
            }
            top = bottom.unwrap_or(top);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BLOCK, Blocks};

    #[test]
    fn what_was_said_is_cut_at_line_breaks_and_kept() {
        let line = "Some words that say nothing much.\n";
        let mut text = String::new();
        let mut blocks = Blocks::default();
        let mut kept = 0;
        while text.len() < 5 * BLOCK {
            text.push_str(line);
            blocks.follow(&text);
            // Those there were stay, so their heights still count.
            assert!(blocks.settled.len() >= kept);
            kept = blocks.settled.len();
            let mut whole: Vec<&str> = blocks.settled.iter().map(AsRef::as_ref).collect();
            whole.push(&blocks.rest);
            assert_eq!(whole.join("\n"), text);
            assert!(blocks.rest.len() <= BLOCK + line.len());
        }
        assert!(kept >= 4);

        // Another reply in the same place.
        blocks.heights = vec![gpui_kit::px(1.); kept];
        blocks.follow("Something else.");
        assert!(blocks.settled.is_empty() && blocks.heights.is_empty());
        assert_eq!(blocks.rest.as_ref(), "Something else.");
    }
}
