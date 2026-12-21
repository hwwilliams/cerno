# Imaging spike (O-05)

Throwaway code that times JPEG and RAF decoding, resizing and encoding on the sample files. It is not part of the app. The results are under Findings in [docs/product.md](../../docs/product.md).

- `cargo run --release --bin imaging -- ../../test-photos` times each step per file.
- `cargo run --release --bin throughput -- ../../test-photos` counts 512 px thumbnails per second with every core busy.
- `cargo run --release --bin raf_look -- <file.raf> <out.jpg>` develops one RAF with rawler, to compare with the camera JPEG.
- `libraw/time_libraw.c` times LibRaw. Build it with `cc -O2 -o time_libraw libraw/time_libraw.c $(pkg-config --cflags --libs libraw)`.
