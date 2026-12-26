//! Harnesses that draw with one graphics device between them, for the library tests and the tests
//! in this folder. The device starts with the first test that draws, and it never stops. With a
//! device for each test, a test could crash while it drew: on Linux, the Vulkan loader frees parts
//! of its list of devices as another one starts or stops, while a test that draws looks through
//! that list (#402).
//!
//! On a Mac, each test that draws still has a device of its own. There's no such list there, and
//! wgpu's Metal code can take a device for lost when two threads draw with it at once.

#![expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "every other harness comes from here"
)]

use std::sync::{Arc, OnceLock};

use eframe::egui::mutex::RwLock;
use eframe::egui_wgpu::{RenderState, Renderer, RendererOptions};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use egui_kittest::{Harness, HarnessBuilder, LazyRenderer};

/// Starts a harness. Use it in place of the harness's own ways to start, which clippy refuses
/// (`clippy.toml`). A harness that never draws starts no device.
pub fn builder<State>() -> HarnessBuilder<State> {
    Harness::builder().renderer(LazyRenderer::new(renderer))
}

/// A renderer with textures of its own, on the shared device unless this is a Mac.
fn renderer() -> WgpuTestRenderer {
    static SHARED: OnceLock<RenderState> = OnceLock::new();
    if cfg!(target_os = "macos") {
        return WgpuTestRenderer::new();
    }
    let options = RendererOptions::PREDICTABLE;
    let shared = SHARED.get_or_init(|| create_render_state(default_wgpu_setup(), options));
    let renderer = Renderer::new(&shared.device, shared.target_format, options);
    // Not `WgpuSetup::Existing`, which has the loader list the devices again.
    WgpuTestRenderer::from_render_state(RenderState {
        renderer: Arc::new(RwLock::new(renderer)),
        ..shared.clone()
    })
}
