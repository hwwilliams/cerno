//! Harnesses that all draw with one graphics device, for the library tests and the tests in this
//! folder. The device starts with the first test that draws, and it never stops. With a device for
//! each test, a test could crash while it drew: on Linux, the Vulkan loader frees parts of its list
//! of devices as another one starts or stops, while a test that draws looks through that list
//! (#402).

use std::sync::{Arc, OnceLock};

use eframe::egui::mutex::RwLock;
use eframe::egui_wgpu::{RenderState, Renderer, RendererOptions};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use egui_kittest::{Harness, HarnessBuilder, LazyRenderer};

/// Starts a harness. Use it in place of the harness's own ways to start, which clippy refuses
/// (`clippy.toml`). A harness that never draws starts no device.
pub fn builder<State>() -> HarnessBuilder<State> {
    #[expect(clippy::disallowed_methods, reason = "it gets the shared device here")]
    Harness::builder().renderer(LazyRenderer::new(renderer))
}

/// A renderer with textures of its own, on the shared device.
fn renderer() -> WgpuTestRenderer {
    static SHARED: OnceLock<RenderState> = OnceLock::new();
    let options = RendererOptions::PREDICTABLE;
    let shared = SHARED.get_or_init(|| create_render_state(default_wgpu_setup(), options));
    let renderer = Renderer::new(&shared.device, shared.target_format, options);
    // Not `WgpuSetup::Existing`, which has the loader list the devices again.
    WgpuTestRenderer::from_render_state(RenderState {
        renderer: Arc::new(RwLock::new(renderer)),
        ..shared.clone()
    })
}
