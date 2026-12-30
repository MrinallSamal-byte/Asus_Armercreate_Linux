//! Fan curve editor widget

use asus_armoury_common::FanCurve;
use gtk4::{prelude::*, DrawingArea, GestureDrag};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Widget for editing fan curves
pub struct FanCurveWidget {
    drawing_area: DrawingArea,
    curve: Rc<RefCell<FanCurve>>,
    on_changed: Rc<RefCell<Option<Box<dyn Fn(FanCurve)>>>>,
    active_point_idx: Rc<RefCell<Option<usize>>>,
}

impl FanCurveWidget {
    pub fn new() -> Self {
        let drawing_area = DrawingArea::new();
        drawing_area.set_content_width(400);
        drawing_area.set_content_height(300);

        let curve = Rc::new(RefCell::new(FanCurve::default()));
        let on_changed = Rc::new(RefCell::new(None));
        let active_point_idx = Rc::new(RefCell::new(None));

        let widget = Self {
            drawing_area,
            curve,
            on_changed,
            active_point_idx,
        };

        widget.setup_drawing();
        widget.setup_gestures();
        widget
    }

    fn setup_drawing(&self) {
        let curve = self.curve.clone();

        self.drawing_area
            .set_draw_func(move |_area, cr, width, height| {
                let width = width as f64;
                let height = height as f64;
                let padding = 40.0;
                let graph_width = width - 2.0 * padding;
                let graph_height = height - 2.0 * padding;

                // Background
                cr.set_source_rgb(0.15, 0.15, 0.15);
                let _ = cr.paint();

                if graph_width <= 0.0 || graph_height <= 0.0 {
                    return;
                }

                // Grid
                cr.set_source_rgb(0.3, 0.3, 0.3);
                cr.set_line_width(0.5);

                // Vertical grid lines (temperature)
                for i in 0..=10 {
                    let x = padding + (i as f64 / 10.0) * graph_width;
                    cr.move_to(x, padding);
                    cr.line_to(x, height - padding);
                }

                // Horizontal grid lines (fan %)
                for i in 0..=10 {
                    let y = padding + (i as f64 / 10.0) * graph_height;
                    cr.move_to(padding, y);
                    cr.line_to(width - padding, y);
                }
                let _ = cr.stroke();

                // Draw curve
                cr.set_source_rgb(0.2, 0.6, 1.0);
                cr.set_line_width(2.0);

                let curve_borrow = curve.borrow();
                let points = &curve_borrow.points;
                if !points.is_empty() {
                    let first = &points[0];
                    let x = padding + (first.temperature as f64 / 100.0) * graph_width;
                    let y = height - padding - (first.fan_percent as f64 / 100.0) * graph_height;
                    cr.move_to(x, y);

                    for point in points.iter().skip(1) {
                        let x = padding + (point.temperature as f64 / 100.0) * graph_width;
                        let y =
                            height - padding - (point.fan_percent as f64 / 100.0) * graph_height;
                        cr.line_to(x, y);
                    }
                    let _ = cr.stroke();

                    // Draw points
                    cr.set_source_rgb(1.0, 1.0, 1.0);
                    for point in points {
                        let x = padding + (point.temperature as f64 / 100.0) * graph_width;
                        let y =
                            height - padding - (point.fan_percent as f64 / 100.0) * graph_height;
                        cr.arc(x, y, 6.0, 0.0, 2.0 * std::f64::consts::PI);
                        let _ = cr.fill();
                    }
                }

                // Labels
                cr.set_source_rgb(0.7, 0.7, 0.7);
                cr.select_font_face(
                    "Sans",
                    gtk4::cairo::FontSlant::Normal,
                    gtk4::cairo::FontWeight::Normal,
                );
                cr.set_font_size(10.0);

                // X-axis labels (temperature)
                for i in 0..=5 {
                    let temp = i * 20;
                    let x = padding + (temp as f64 / 100.0) * graph_width;
                    let text = format!("{}°C", temp);
                    if let Ok(extents) = cr.text_extents(&text) {
                        cr.move_to(x - extents.width() / 2.0, height - padding + 15.0);
                        let _ = cr.show_text(&text);
                    }
                }

                // Y-axis labels (fan %)
                for i in 0..=5 {
                    let percent = i * 20;
                    let y = height - padding - (percent as f64 / 100.0) * graph_height;
                    let text = format!("{}%", percent);
                    if let Ok(extents) = cr.text_extents(&text) {
                        cr.move_to(padding - extents.width() - 5.0, y + extents.height() / 2.0);
                        let _ = cr.show_text(&text);
                    }
                }
            });
    }

    fn setup_gestures(&self) {
        let drag = GestureDrag::new();
        self.drawing_area.add_controller(drag.clone());

        let curve = self.curve.clone();
        let active_point_idx = self.active_point_idx.clone();
        let drag_dirty = Rc::new(Cell::new(false));

        // When drag starts, find the closest point
        let curve_clone = curve.clone();
        let active_point_clone = active_point_idx.clone();
        let drag_dirty_begin = drag_dirty.clone();
        drag.connect_drag_begin(move |gesture, start_x, start_y| {
            drag_dirty_begin.set(false);
            let width = gesture.widget().width() as f64;
            let height = gesture.widget().height() as f64;
            let padding = 40.0;
            let graph_width = width - 2.0 * padding;
            let graph_height = height - 2.0 * padding;

            if graph_width <= 0.0 || graph_height <= 0.0 {
                *active_point_clone.borrow_mut() = None;
                return;
            }

            let curve_read = curve_clone.borrow();
            let mut closest_idx = None;
            let mut min_dist = 400.0; // max distance threshold to grab a point (20px radius)

            for (i, p) in curve_read.points.iter().enumerate() {
                let px = padding + (p.temperature as f64 / 100.0) * graph_width;
                let py = height - padding - (p.fan_percent as f64 / 100.0) * graph_height;
                let dist = (start_x - px).powi(2) + (start_y - py).powi(2);
                if dist < min_dist {
                    min_dist = dist;
                    closest_idx = Some(i);
                }
            }

            *active_point_clone.borrow_mut() = closest_idx;
        });

        // When dragging, update its coordinates keeping constraints
        let curve_clone = curve.clone();
        let active_point_clone = active_point_idx.clone();
        let drag_dirty_update = drag_dirty.clone();
        drag.connect_drag_update(move |gesture, offset_x, offset_y| {
            let idx = match *active_point_clone.borrow() {
                Some(idx) => idx,
                None => return,
            };

            let (start_x, start_y) = gesture.start_point().unwrap_or((0.0, 0.0));
            let current_x = start_x + offset_x;
            let current_y = start_y + offset_y;

            let width = gesture.widget().width() as f64;
            let height = gesture.widget().height() as f64;
            let padding = 40.0;
            let graph_width = width - 2.0 * padding;
            let graph_height = height - 2.0 * padding;

            if graph_width <= 0.0 || graph_height <= 0.0 {
                return;
            }

            let mut curve_mut = curve_clone.borrow_mut();
            let num_points = curve_mut.points.len();
            if idx >= num_points {
                return;
            }

            let min_t = if idx > 0 {
                curve_mut.points[idx - 1].temperature.saturating_add(1)
            } else {
                0
            };
            let max_t = if idx < num_points - 1 {
                curve_mut.points[idx + 1]
                    .temperature
                    .saturating_sub(1)
                    .min(100)
            } else {
                100
            };

            if min_t > max_t {
                return;
            }

            let new_t = (((current_x - padding) / graph_width * 100.0).round() as i32)
                .clamp(min_t as i32, max_t as i32) as u8;
            let new_p = ((100.0 - (current_y - padding) / graph_height * 100.0).round() as i32)
                .clamp(0, 100) as u8;

            curve_mut.points[idx].temperature = new_t;
            curve_mut.points[idx].fan_percent = new_p;
            drag_dirty_update.set(true);

            gesture.widget().queue_draw();
        });

        let curve_end = curve.clone();
        let on_changed_end = self.on_changed.clone();
        drag.connect_drag_end(move |_, _, _| {
            let had_active = active_point_idx.borrow_mut().take().is_some();
            let was_dirty = drag_dirty.replace(false);
            if had_active && was_dirty {
                let curve_snapshot = curve_end.borrow().clone();
                if let Some(ref cb) = *on_changed_end.borrow() {
                    cb(curve_snapshot);
                }
            }
        });
    }

    pub fn get_widget(&self) -> &DrawingArea {
        &self.drawing_area
    }

    pub fn set_curve(&mut self, curve: FanCurve) {
        *self.curve.borrow_mut() = curve;
        self.drawing_area.queue_draw();
    }

    pub fn get_curve(&self) -> FanCurve {
        self.curve.borrow().clone()
    }

    pub fn connect_changed<F>(&self, callback: F)
    where
        F: Fn(FanCurve) + 'static,
    {
        *self.on_changed.borrow_mut() = Some(Box::new(callback));
    }
}

impl Default for FanCurveWidget {
    fn default() -> Self {
        Self::new()
    }
}
