//! D-19 toolkit spike, egui version. Usage: egui_test <folder with RAF+JPG pairs>.
//! Runs the scripted test in `common::Bench`, prints the results and exits. Throwaway code.

use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Instant};

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions, Vec2};
use toolkit::common::{self, Bench, CELL, N, Pool, Samples, Show, THUMB, WIN};

fn color_image(r: common::Rgba) -> ColorImage {
    // JPEG pixels are opaque, so premultiplied and unmultiplied are the same.
    ColorImage::from_rgba_premultiplied([r.w as usize, r.h as usize], &r.px)
}

/// Decodes the full camera JPEG straight into egui's pixel type, so no copy is needed afterwards.
fn full_color_image(jpg: &std::path::Path) -> ColorImage {
    use turbojpeg::{Decompressor, Image, PixelFormat};
    let data = std::fs::read(jpg).unwrap();
    let mut d = Decompressor::new().unwrap();
    let h = d.read_header(&data).unwrap();
    let mut px = vec![Color32::BLACK; h.width * h.height];
    let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut px);
    d.decompress(&data, Image { pixels: bytes, width: h.width, pitch: h.width * 4, height: h.height, format: PixelFormat::RGBA }).unwrap();
    ColorImage::new([h.width, h.height], px)
}

struct App {
    bench: Bench,
    thumbs: Pool<ColorImage>,
    frames: Pool<ColorImage>,
    thumb_tex: HashMap<usize, TextureHandle>,
    frame_tex: HashMap<usize, TextureHandle>,
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        ctx.request_repaint();
        let show = self.bench.frame();
        for (i, img) in self.thumbs.drain() {
            self.thumb_tex.insert(i, ctx.load_texture(format!("t{i}"), img, TextureOptions::LINEAR));
        }
        for (i, img) in self.frames.drain() {
            self.frame_tex.insert(i, ctx.load_texture(format!("f{i}"), img, TextureOptions::LINEAR));
        }
        match show {
            Show::Exit => {
                self.bench.report("egui");
                std::process::exit(0);
            }
            Show::Grid { offset } => {
                egui::CentralPanel::default().show(root, |ui| {
                    let cols = ((ui.available_width() / CELL).floor() as usize).max(1);
                    let rows = N.div_ceil(cols);
                    let (mut have, mut visible) = (0, 0);
                    egui::ScrollArea::vertical().vertical_scroll_offset(offset).show_rows(ui, CELL - ui.spacing().item_spacing.y, rows, |ui, range| {
                        let centre = (range.start + range.end) / 2 * cols;
                        for r in range {
                            ui.horizontal(|ui| {
                                for c in 0..cols {
                                    let i = r * cols + c;
                                    if i >= N { break; }
                                    visible += 1;
                                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(THUMB), egui::Sense::hover());
                                    match self.thumb_tex.get(&i) {
                                        Some(t) => {
                                            have += 1;
                                            let s = THUMB / t.resolution()[0].max(t.resolution()[1]) as f32;
                                            let size = Vec2::new(t.resolution()[0] as f32 * s, t.resolution()[1] as f32 * s);
                                            egui::Image::new(t).paint_at(ui, egui::Rect::from_center_size(rect.center(), size));
                                        }
                                        None => {
                                            ui.painter().rect_filled(rect, 4.0, Color32::from_gray(40));
                                            self.thumbs.request(i);
                                        }
                                    }
                                }
                            });
                        }
                        // Keep about 600 thumbnails near the visible rows. The rest are dropped.
                        let far: Vec<usize> = self.thumb_tex.keys().copied().filter(|&i| i.abs_diff(centre) > 300).collect();
                        for i in far { self.thumb_tex.remove(&i); self.thumbs.forget(i); }
                    });
                    self.bench.cover(have, visible);
                });
            }
            Show::Full { index } => {
                for i in common::preload(index) { if !self.frame_tex.contains_key(&i) { self.frames.request(i); } }
                let far: Vec<usize> = self.frame_tex.keys().copied().filter(|&i| i + 1 < index || i > index + 3).collect();
                for i in far { self.frame_tex.remove(&i); self.frames.forget(i); }
                egui::CentralPanel::default().frame(egui::Frame::NONE.fill(Color32::BLACK)).show(root, |ui| {
                    let tex = self.frame_tex.get(&index).map(|t| (t, true)).or_else(|| self.thumb_tex.get(&index).map(|t| (t, false)));
                    if let Some((t, full)) = tex {
                        let avail = ui.available_size();
                        let s = (avail.x / t.resolution()[0] as f32).min(avail.y / t.resolution()[1] as f32);
                        let size = Vec2::new(t.resolution()[0] as f32 * s, t.resolution()[1] as f32 * s);
                        egui::Image::new(t).paint_at(ui, egui::Rect::from_center_size(ui.max_rect().center(), size));
                        if full { self.bench.shown(index); }
                    }
                });
            }
        }
    }
}

fn main() -> eframe::Result {
    let t0 = Instant::now();
    let dir = PathBuf::from(std::env::args().nth(1).expect("folder"));
    let s = Arc::new(Samples::find(&dir));
    let threads = std::thread::available_parallelism().unwrap().get();
    let (s1, s2) = (s.clone(), s.clone());
    let thumbs = Pool::new(threads - 2, 512, move |i| color_image(common::thumbnail(&s1.raf[i % s1.len()])));
    let frames = Pool::new(3, 8, move |i| if common::use_preview() { color_image(common::preview_frame(&s2.raf[i % s2.len()])) } else { full_color_image(&s2.jpg[i % s2.len()]) });
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([WIN.0, WIN.1]).with_title("egui test"),
        ..Default::default()
    };
    eframe::run_native("egui test", opts, Box::new(move |_| Ok(Box::new(App {
        bench: Bench::new(t0), thumbs, frames, thumb_tex: HashMap::new(), frame_tex: HashMap::new(),
    }))))
}
