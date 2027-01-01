//! The key list.

use super::*;

#[test]
fn the_key_list_opened_with_space_stays_open_while_space_is_held() {
    let app = App::new(&egui::Context::default(), None, None);
    let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
    harness.run();
    harness.get_by_label("Keys").focus();
    harness.run();
    // Space goes down and stays down. egui takes each press after the first for a repeat.
    harness.input_mut().events.push(key_down(egui::Key::Space));
    step_until(&mut harness, "the key list", |harness| {
        harness.query_by_label("Done").is_some()
    });
    for _ in 0..5 {
        harness.input_mut().events.push(key_down(egui::Key::Space));
        harness.step();
    }
    assert!(harness.state().key_list.is_open());
    // Let go and pressed again, it presses Done.
    harness
        .input_mut()
        .events
        .push(key_event(egui::Key::Space, false));
    harness.step();
    harness.key_press(egui::Key::Space);
    step_until(&mut harness, "the key list closed", |harness| {
        !harness.state().key_list.is_open()
    });
}
