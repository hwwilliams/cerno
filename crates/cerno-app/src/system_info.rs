//! The parts of Cerno's system details that only the app knows (D-162): the commit it was built
//! from, and what the window draws with.

use cerno_core::system_info::{Graphics, Window};
use eframe::wgpu;

/// The commit Cerno was built from, as the build script found it. None for a build outside git.
pub fn commit() -> Option<&'static str> {
    Some(env!("CERNO_COMMIT")).filter(|commit| !commit.is_empty())
}

/// What the window draws with: the card that wgpu picked, if the window draws with wgpu, and the
/// scale of each screen.
pub fn window(adapter: Option<&wgpu::AdapterInfo>, screens: Vec<f64>) -> Window {
    Window {
        graphics: adapter.map(|info| {
            let driver = format!("{} {}", info.driver.trim(), info.driver_info.trim());
            // Its debug form has the capitals, as in Vulkan.
            graphics(&info.name, &driver, &format!("{:?}", info.backend))
        }),
        screens,
    }
}

/// The card called `name`, with `driver` and the graphics API `api`. An empty driver is left out.
fn graphics(name: &str, driver: &str, api: &str) -> Graphics {
    let driver = driver.trim();
    Graphics {
        name: name.trim().to_owned(),
        driver: (!driver.is_empty()).then(|| driver.to_owned()),
        api: api.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commit_is_one_word_or_none() {
        // A build from a source tarball has none.
        if let Some(commit) = commit() {
            assert!(
                commit.chars().all(|c| c.is_ascii_alphanumeric()),
                "{commit}"
            );
        }
    }

    #[test]
    fn the_card_has_its_driver_and_api() {
        let card = graphics("NVIDIA GeForce RTX 4070", "NVIDIA 565.77", "Vulkan");
        assert_eq!(card.name, "NVIDIA GeForce RTX 4070");
        assert_eq!(card.driver.as_deref(), Some("NVIDIA 565.77"));
        assert_eq!(card.api, "Vulkan");
        let mac = graphics("Apple M2", "", "Metal");
        assert_eq!((mac.driver, mac.api.as_str()), (None, "Metal"));
        // The window's API comes from the backend's debug form.
        assert_eq!(format!("{:?}", wgpu::Backend::Vulkan), "Vulkan");
        let window = window(None, vec![1.0, 2.0]);
        assert_eq!((window.graphics, window.screens), (None, vec![1.0, 2.0]));
    }
}
