//! O-05 spike: develops one RAF with rawler and saves it as a 1600 px JPEG, to compare with the camera JPEG.
//! Usage: raf_look <file.raf> <out.jpg>. Throwaway code.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let raw = rawler::decode_file(&a[1]).unwrap();
    let img = rawler::imgop::develop::RawDevelop::default().develop_intermediate(&raw).unwrap().to_dynamic_image().unwrap();
    img.resize(1600, 1600, image::imageops::FilterType::Lanczos3).to_rgb8().save(&a[2]).unwrap();
}
