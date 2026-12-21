//! D-19 toolkit spike, iced version. Usage: iced_test <folder with RAF+JPG pairs>.
//! Runs the scripted test in `common::Bench`, prints the results and exits. Throwaway code.

use std::{collections::HashMap, path::PathBuf, sync::{Arc, Mutex}, time::Instant};

use iced::widget::{Space, column, container, image, operation, row, scrollable, space};
use iced::{Color, ContentFit, Element, Length, Size, Subscription, Task};
use toolkit::common::{self, Bench, CELL, N, Pool, Samples, Show, THUMB, WIN};

const GRID: &str = "grid";

#[derive(Debug, Clone)]
enum Message { Frame(Instant) }

enum View { Grid(f32), Full(usize) }

struct App {
    bench: Bench,
    thumbs: Pool<image::Handle>,
    frames: Pool<image::Handle>,
    thumb_h: HashMap<usize, image::Handle>,
    frame_h: HashMap<usize, image::Handle>,
    view: View,
}

fn handle(r: common::Rgba) -> image::Handle { image::Handle::from_rgba(r.w, r.h, r.px) }

fn cols() -> usize { ((WIN.0 / CELL).floor() as usize).max(1) }

fn update(app: &mut App, Message::Frame(_): Message) -> Task<Message> {
    for (i, h) in app.thumbs.drain() { app.thumb_h.insert(i, h); }
    for (i, h) in app.frames.drain() { app.frame_h.insert(i, h); }
    match app.bench.frame() {
        Show::Exit => {
            app.bench.report("iced");
            iced::exit()
        }
        Show::Grid { offset } => {
            let rows = N.div_ceil(cols());
            let offset = offset.min(rows as f32 * CELL - WIN.1);
            app.view = View::Grid(offset);
            let (first, last) = ((offset / CELL) as usize, (((offset + WIN.1) / CELL) as usize + 1).min(rows));
            let (mut have, mut visible) = (0, 0);
            for i in first * cols()..(last * cols()).min(N) {
                visible += 1;
                if app.thumb_h.contains_key(&i) { have += 1 } else { app.thumbs.request(i) }
            }
            app.bench.cover(have, visible);
            // Keep about 600 thumbnails near the visible rows. The rest are dropped.
            let centre = (first + last) / 2 * cols();
            let far: Vec<usize> = app.thumb_h.keys().copied().filter(|&i| i.abs_diff(centre) > 300).collect();
            for i in far { app.thumb_h.remove(&i); app.thumbs.forget(i); }
            operation::scroll_to(GRID, operation::AbsoluteOffset { x: 0.0, y: offset })
        }
        Show::Full { index } => {
            for i in common::preload(index) { if !app.frame_h.contains_key(&i) { app.frames.request(i); } }
            let far: Vec<usize> = app.frame_h.keys().copied().filter(|&i| i + 1 < index || i > index + 3).collect();
            for i in far { app.frame_h.remove(&i); app.frames.forget(i); }
            if app.frame_h.contains_key(&index) { app.bench.shown(index); }
            app.view = View::Full(index);
            Task::none()
        }
    }
}

fn bg(c: Color) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| container::Style { background: Some(c.into()), ..Default::default() }
}

fn view(app: &App) -> Element<'_, Message> {
    match app.view {
        View::Grid(offset) => {
            // Only the visible rows are built. Spaces above and below give the scrollable its full height.
            let rows = N.div_ceil(cols());
            let (first, last) = ((offset / CELL) as usize, (((offset + WIN.1) / CELL) as usize + 1).min(rows));
            let mut col = column![Space::new().height(first as f32 * CELL)];
            for r in first..last {
                let mut rw = row![];
                for c in 0..cols() {
                    let i = r * cols() + c;
                    if i >= N { break; }
                    let cell: Element<Message> = match app.thumb_h.get(&i) {
                        Some(h) => image(h.clone()).width(THUMB).height(THUMB).content_fit(ContentFit::Contain).into(),
                        None => container(space()).width(THUMB).height(THUMB).style(bg(Color::from_rgb8(40, 40, 40))).into(),
                    };
                    rw = rw.push(container(cell).width(CELL).height(CELL).center(CELL));
                }
                col = col.push(rw);
            }
            col = col.push(Space::new().height((rows - last) as f32 * CELL));
            scrollable(col).id(GRID).width(Length::Fill).height(Length::Fill).into()
        }
        View::Full(index) => {
            let h = app.frame_h.get(&index).or_else(|| app.thumb_h.get(&index));
            let inner: Element<Message> = match h {
                Some(h) => image(h.clone()).width(Length::Fill).height(Length::Fill).content_fit(ContentFit::Contain).into(),
                None => space().into(),
            };
            container(inner).width(Length::Fill).height(Length::Fill).style(bg(Color::BLACK)).into()
        }
    }
}

fn main() -> iced::Result {
    let t0 = Instant::now();
    let dir = PathBuf::from(std::env::args().nth(1).expect("folder"));
    let s = Arc::new(Samples::find(&dir));
    let threads = std::thread::available_parallelism().unwrap().get();
    let (s1, s2) = (s.clone(), s.clone());
    let thumbs = Pool::new(threads - 2, 512, move |i| handle(common::thumbnail(&s1.raf[i % s1.len()])));
    let frames = Pool::new(3, 8, move |i| handle(if common::use_preview() { common::preview_frame(&s2.raf[i % s2.len()]) } else { common::full_frame(&s2.jpg[i % s2.len()]) }));
    let cell = Mutex::new(Some(App {
        bench: Bench::new(t0), thumbs, frames, thumb_h: HashMap::new(), frame_h: HashMap::new(), view: View::Grid(0.0),
    }));
    iced::application(move || cell.lock().unwrap().take().unwrap(), update, view)
        .subscription(|_| Subscription::batch([iced::window::frames().map(Message::Frame)]))
        .window_size(Size::new(WIN.0, WIN.1))
        .title("iced test")
        .run()
}
