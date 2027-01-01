use crate::Document;
use artic::element::RenderCx;
use artic::layout::MeasureCx;
use artic::layout::geometry::{Point, Rect, Size};
use artic::layout::text::{
    GenericFamily, Paragraph, ParagraphStyle, StyledText, TextLimits, TextStyle,
};
use artic::render::{Brush, Color, SceneBuilder};
use artic::{ElementImpl, Property, element};
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

pub(crate) const ROW_HEIGHT: f32 = 20.0;
pub(crate) const HEIGHT: f32 = 800.0;
pub(crate) const WIDTH: f32 = 1280.0;

#[element]
#[derive(Debug)]
pub(crate) struct Editor {
    #[ui(required)]
    document: Rc<RefCell<Document>>,
    #[ui(affects = layout)]
    pub(crate) revision: Property<u64>,
    cell_width: OnceCell<f32>,
}

impl ElementImpl for Editor {
    fn measure_override(&self, cx: &mut MeasureCx<'_>, available: Size) -> Size {
        let mut doc = self.document.borrow_mut();
        let count = rows(available.height, doc.lines.len() - doc.first);
        let mut cache = HashMap::with_capacity(count);
        let mut visible = Vec::with_capacity(count);
        let font = TextStyle::new(GenericFamily::Monospace.into(), 14.0);
        let style = ParagraphStyle {
            line_height: Some(ROW_HEIGHT),
            ..Default::default()
        };
        let mut shape = |line: &str| {
            let mut text = StyledText::new();
            for word in line.split_inclusive(' ') {
                text.push(word, font.clone());
            }
            cx.text().paragraph(&text, &style, TextLimits::NONE)
        };
        let cell = *self.cell_width.get_or_init(|| shape("0").size().width);
        let mut old = std::mem::take(&mut doc.cache);
        for line in &doc.lines[doc.first..doc.first + count] {
            let (key, paragraph) = old
                .remove_entry(line)
                .unwrap_or_else(|| (line.clone(), shape(line)));
            visible.push(paragraph.clone());
            cache.insert(key, paragraph);
        }
        doc.cache = cache;
        cx.set_measured((visible, cell));
        Size::new(
            if available.width.is_finite() {
                available.width
            } else {
                WIDTH
            },
            if available.height.is_finite() {
                available.height
            } else {
                HEIGHT
            },
        )
    }

    fn render(&self, cx: &mut RenderCx<'_>, scene: &mut SceneBuilder) {
        let size = cx.size();
        scene.fill(
            Rect::new(0.0, 0.0, size.width, size.height),
            Color::rgb(24, 27, 34),
        );
        let Some((visible, cell)) = cx.layout_result::<(Vec<Paragraph>, f32)>() else {
            return;
        };
        let colors = [
            Color::rgb(192, 174, 255),
            Color::rgb(151, 218, 255),
            Color::rgb(246, 201, 138),
            Color::rgb(171, 223, 179),
        ];
        let mut doc = self.document.borrow_mut();
        for (index, paragraph) in visible.iter().enumerate() {
            let y = index as f32 * ROW_HEIGHT;
            let styles = paragraph
                .runs()
                .iter()
                .map(|run| run.style() + 1)
                .max()
                .unwrap_or(0);
            let brushes: Vec<Brush> = colors
                .iter()
                .copied()
                .cycle()
                .take(styles)
                .map(Into::into)
                .collect();
            scene.text(paragraph, Point::new(0.0, y), brushes);
            if doc.first + index == doc.line {
                let column = doc.lines[doc.line][..doc.byte].chars().count();
                scene.fill(
                    Rect::new(column as f32 * cell, y, 1.5, ROW_HEIGHT),
                    Color::rgb(255, 255, 255),
                );
            }
        }
        doc.drawn = doc.revision;
    }
}

fn rows(height: f32, lines_left: usize) -> usize {
    let height = if height.is_finite() { height } else { HEIGHT };
    ((height / ROW_HEIGHT).ceil() as usize).min(lines_left)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_fit_the_height() {
        for (height, left, count) in [
            (800.0, 10_000, 40),
            (90.0, 10_000, 5),
            (0.0, 10_000, 0),
            (800.0, 3, 3),
            (f32::INFINITY, 10_000, 40),
            (f32::NAN, 10_000, 40),
        ] {
            assert_eq!(rows(height, left), count, "{height} pixels, {left} left");
        }
    }
}
