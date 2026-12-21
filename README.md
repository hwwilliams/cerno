# Cerno

Cerno is a fast photo browser and culling tool for Linux and macOS (Apple Silicon). It's built for getting through large shoots of JPEG and Fujifilm raw (RAF) files quickly.

Cerno is in early development and has no release yet. The [product page](docs/product.md) says what Cerno does and why. The [UI page](docs/ui.md) covers its views and keys. The work is planned in the [First build milestone](https://github.com/hwwilliams/cerno/milestone/1).

## Build from source

Install Rust, then build and run Cerno on a folder of photos:

```sh
cargo build --release
target/release/cerno <folder>
```

## Licence

Cerno is free software under the GNU General Public License, version 3 or any later version. The full text is in [LICENSE](LICENSE).
