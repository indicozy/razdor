//! The palette's thumbnail grid (Objects, Buildings, Armies): each cell is a picture, or an icon
//! when there is none, with the name under it on one line. The search field filters the cells with
//! the same fuzzy ranking as the command palette (`razdor::studio::palette::rank`).

use egui_macroquad::egui::{self, text::LayoutJob, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2};
use razdor::studio::palette::rank;

use super::map_tab::palette_row_frame;
use super::theme;

/// The picture's side in points.
const PIC: f32 = 64.0;
/// A cell's height: the picture, a gap and the name line.
const CELL_H: f32 = PIC + 22.0;

/// One cell of the grid: the name (the tooltip and the label), its picture when it has one, the
/// icon shown instead otherwise, and whether it is the palette's current choice.
pub struct Cell<'a> {
    pub name: &'a str,
    pub tex: Option<egui::TextureId>,
    pub icon: &'a str,
    pub on: bool,
}

/// How many cells fit in a row of `width` points, at least two.
pub fn columns(width: f32, cell_w: f32) -> usize {
    let fit = if cell_w > 0.0 { (width / cell_w).floor() } else { 0.0 };
    fit.max(2.0) as usize
}

/// The indices of the names the query keeps, best match first. An empty query keeps every name in
/// its order.
pub fn filter(query: &str, names: &[&str]) -> Vec<usize> {
    if query.trim().is_empty() {
        return (0..names.len()).collect();
    }
    let items: Vec<Vec<&str>> = names.iter().map(|name| vec![*name]).collect();
    rank(query, &items).into_iter().map(|(index, _)| index).collect()
}

/// Draws the cells in rows of `columns` and returns the index of the cell clicked this frame.
pub fn grid(ui: &mut Ui, cells: &[Cell], cell_w: f32) -> Option<usize> {
    let cols = columns(ui.available_width(), cell_w);
    let mut clicked = None;
    for (row, chunk) in cells.chunks(cols).enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (col, cell) in chunk.iter().enumerate() {
                if draw_cell(ui, cell, cell_w) {
                    clicked = Some(row * cols + col);
                }
            }
        });
    }
    clicked
}

/// One cell: the frame, the picture or icon, the name cut to one line. True when it was clicked.
fn draw_cell(ui: &mut Ui, cell: &Cell, cell_w: f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(cell_w, CELL_H), Sense::click());
    palette_row_frame(ui, rect, &resp, cell.on);
    let square = Rect::from_min_size(Pos2::new(rect.center().x - PIC / 2.0, rect.min.y + 4.0), Vec2::splat(PIC));
    match cell.tex {
        Some(tex) => {
            ui.painter().image(tex, square, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
        }
        None => {
            ui.painter().rect_filled(square, CornerRadius::same(3), theme::RAISED);
            ui.painter().text(square.center(), egui::Align2::CENTER_CENTER, cell.icon, FontId::proportional(PIC * 0.5), theme::FAINT);
        }
    }
    let color = if cell.on { theme::TEXT } else { theme::DIM };
    let mut job = LayoutJob::simple_singleline(cell.name.to_owned(), FontId::proportional(theme::TEXT_SIZE), color);
    job.wrap.max_width = cell_w - 4.0;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.fonts(|fonts| fonts.layout_job(job));
    let pos = Pos2::new(rect.center().x - galley.size().x / 2.0, square.max.y + 2.0);
    ui.painter().galley(pos, galley, color);
    let clicked = resp.clicked();
    resp.on_hover_text(cell.name);
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_for_zero_one_cell_and_wide_widths() {
        assert_eq!(columns(0.0, 72.0), 2, "no width still gives two columns");
        assert_eq!(columns(72.0, 72.0), 2, "one cell's width still gives two columns");
        assert_eq!(columns(1000.0, 72.0), 13, "wide: the whole cells that fit");
    }

    #[test]
    fn an_empty_query_keeps_the_order() {
        assert_eq!(filter("", &["b", "a", "c"]), vec![0, 1, 2]);
        assert_eq!(filter("   ", &["b", "a"]), vec![0, 1]);
    }

    #[test]
    fn a_cyrillic_query_matches_a_cyrillic_name() {
        assert_eq!(filter("зам", &["Башня", "Замок", "Лес"]), vec![1]);
    }

    #[test]
    fn a_miss_gives_an_empty_list() {
        assert!(filter("xyz", &["Замок", "Башня"]).is_empty());
    }
}
