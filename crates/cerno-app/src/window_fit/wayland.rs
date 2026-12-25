//! Asks a Wayland system how large a window can be. winit asks too, but egui-winit then sets the size
//! again without the answer. So this asks with a window of its own, which never shows because nothing is
//! drawn in it.

use eframe::egui::{Vec2, vec2};
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::{wl_output, wl_surface};
use smithay_client_toolkit::reexports::client::{Connection, QueueHandle};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::xdg::XdgShell;
use smithay_client_toolkit::shell::xdg::window::{
    DecorationMode, Window, WindowConfigure, WindowDecorations, WindowHandler,
};
use smithay_client_toolkit::{
    delegate_compositor, delegate_output, delegate_registry, delegate_xdg_shell,
    delegate_xdg_window, registry_handlers,
};

use super::BARS;

/// The title bar and the edges that winit draws where the system draws none, in points, rounded up.
const OWN_TITLE_BAR: f32 = 40.0;

/// The largest size for the inside of a window, in points. None when Cerno isn't on Wayland or the
/// system can't be asked, and eframe's own limit then stays.
pub fn room() -> Option<Vec2> {
    // Connecting would use up WAYLAND_SOCKET, which winit needs.
    let on_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty())
        && std::env::var_os("WAYLAND_SOCKET").is_none();
    if !on_wayland {
        return None;
    }
    ask()
        .inspect_err(|e| log::warn!("Can't ask how large the window can be: {e}"))
        .ok()
        .flatten()
}

fn ask() -> Result<Option<Vec2>, Box<dyn std::error::Error>> {
    let connection = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Asking>(&connection)?;
    let handle = queue.handle();
    let mut asking = Asking {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &handle),
        answer: None,
    };
    let compositor = CompositorState::bind(&globals, &handle)?;
    let shell = XdgShell::bind(&globals, &handle)?;
    let surface = compositor.create_surface(&handle);
    // Kept until the answer is there, since dropping it takes the window away.
    let window = shell.create_window(surface, WindowDecorations::RequestServer, &handle);
    window.commit();
    // winit waits for the same answer before its window opens.
    while asking.answer.is_none() {
        queue.blocking_dispatch(&mut asking)?;
    }
    let suggested = asking
        .answer
        .take()
        .and_then(|answer| inside(answer.suggested_bounds, answer.decoration_mode));
    if suggested.is_some() {
        return Ok(suggested);
    }
    // What's known of the screens may come after the answer.
    queue.roundtrip(&mut asking)?;
    Ok(asking.smallest_screen().map(|size| size - vec2(0.0, BARS)))
}

/// The room that the system suggests for what's inside the window. KWin has taken its title bar off
/// already.
fn inside(suggested: Option<(u32, u32)>, title_bar: DecorationMode) -> Option<Vec2> {
    let (width, height) = suggested.filter(|(width, height)| *width > 0 && *height > 0)?;
    let own_bar = match title_bar {
        DecorationMode::Client => OWN_TITLE_BAR,
        DecorationMode::Server => 0.0,
    };
    Some(vec2(width as f32, height as f32 - own_bar))
}

/// What the system has said so far.
struct Asking {
    registry: RegistryState,
    outputs: OutputState,
    answer: Option<WindowConfigure>,
}

impl Asking {
    /// The least width and height of all the screens, in points. Nothing says which screen the window
    /// will open on, so this fits on each of them.
    fn smallest_screen(&self) -> Option<Vec2> {
        let sizes = self.outputs.outputs().filter_map(|output| {
            let (width, height) = self.outputs.info(&output)?.logical_size?;
            Some(vec2(width as f32, height as f32))
        });
        sizes.reduce(Vec2::min)
    }
}

impl WindowHandler for Asking {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {}

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &Window,
        answer: WindowConfigure,
        _: u32,
    ) {
        self.answer = Some(answer);
    }
}

impl OutputHandler for Asking {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

type Surface = wl_surface::WlSurface;

/// Nothing is drawn, so none of this matters here.
impl CompositorHandler for Asking {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Surface, _: i32) {
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &Surface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Surface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &Surface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &Surface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl ProvidesRegistryState for Asking {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState];
}

delegate_compositor!(Asking);
delegate_output!(Asking);
delegate_registry!(Asking);
delegate_xdg_shell!(Asking);
delegate_xdg_window!(Asking);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_bar_that_winit_draws_comes_off_the_suggested_size() {
        let (server, client) = (DecorationMode::Server, DecorationMode::Client);
        let suggested = Some((2648, 1418));
        assert_eq!(inside(suggested, server), Some(vec2(2648.0, 1418.0)));
        assert_eq!(inside(suggested, client), Some(vec2(2648.0, 1378.0)));
    }

    #[test]
    fn no_suggestion_gives_no_size() {
        assert_eq!(inside(None, DecorationMode::Server), None);
        assert_eq!(inside(Some((0, 0)), DecorationMode::Server), None);
    }
}
