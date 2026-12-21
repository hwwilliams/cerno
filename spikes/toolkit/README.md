# UI toolkit spike (D-19)

Throwaway code that runs the same scripted test in egui and iced: scroll 3,000 thumbnails, then step through full-size photos. It is not part of the app. The results are under Findings in [docs/product.md](../../docs/product.md).

- `cargo run --release --bin egui_test -- ../../test-photos`
- `cargo run --release --bin iced_test -- ../../test-photos`
- Set `FRAME=preview` to show the RAF's 4416 × 2944 preview in full view instead of the camera JPEG.

Each app opens a 1600 × 1000 window, runs for about 30 seconds, prints its frame times and memory, and exits. `src/common.rs` holds the photo list, the loader threads and the test script they share.
