//! Counts the instructions that Cerno's slow paths run, under Callgrind (#233). Each benchmark
//! makes its own files in a temp folder under `target/tmp` (D-20). The test plan's "Benchmarks"
//! section says how to run them and how to read the result.
//!
//! Callgrind runs a program's threads one at a time, and threads that wait on each other make the
//! counts differ between runs. So each benchmark runs in a rayon pool of one thread, which is the
//! benchmark's own thread. The develop, the colour conversion and rawler then run their parallel
//! loops on it, and the app's code stays as it is.
//!
//! Valgrind runs on Linux alone, so on other systems this program does nothing.

fn main() {
    #[cfg(target_os = "linux")]
    linux::run();
}

#[cfg(target_os = "linux")]
mod linux {
    use std::hint::black_box;
    use std::path::PathBuf;

    use cerno_core::{
        Mark, Photo, Size, develop_picture, make_thumbnail, pair, read_sidecar, scan_tree,
        shot_details, sort_time, write_mark,
    };
    use cerno_test_files::{camera_jpeg, camera_jpeg_of, developable_raf_of, raf};
    use gungraun::prelude::*;
    use rayon::{ThreadPool, ThreadPoolBuilder};
    use tempfile::TempDir;

    /// The folders and photos in the scanned tree. A tree with subfolders reads each photo's time,
    /// as the scan does to sort them (D-32).
    const FOLDERS: usize = 3;
    const PHOTOS_EACH: usize = 20;

    /// The camera JPEG's size. Its FlashPix preview is half as big, which is close to an X100VI's
    /// 1,280 px preview, so the thumbnail is scaled down as for a real photo.
    const JPEG_SIZE: (usize, usize) = (2400, 1600);

    /// The raw that the develop benchmark develops. rawler cuts it to 600 × 400 px, which keeps a
    /// run under Callgrind to a few seconds.
    const RAW_SIZE: (u16, u16) = (720, 412);

    /// What each benchmark is given: the photo or folder it works on, the temp folder that holds
    /// it, and the pool it runs in. The temp folder goes in the teardown, so deleting it isn't
    /// counted.
    struct Files<T> {
        work: T,
        _dir: TempDir,
        pool: ThreadPool,
    }

    /// A temp folder under `target/tmp`, which is on disk, with the files written to it, and the
    /// one-thread pool. Setup isn't counted.
    fn files(names: &[(&str, &[u8])]) -> (TempDir, Vec<PathBuf>, ThreadPool) {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("the folder is made");
        let paths = names.iter().map(|(name, bytes)| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().expect("a file has a folder"))
                .expect("the subfolder is made");
            std::fs::write(&path, bytes).expect("the file is written");
            path
        });
        let paths = paths.collect();
        (dir, paths, one_thread())
    }

    fn one_thread() -> ThreadPool {
        let pool = ThreadPoolBuilder::new().num_threads(1).use_current_thread();
        pool.build().expect("the pool starts")
    }

    /// The photo made of `names`, each a file name and its bytes.
    fn photo(names: &[(&str, &[u8])]) -> Files<Photo> {
        let (dir, paths, pool) = files(names);
        let mut photos = pair(paths);
        assert_eq!(photos.len(), 1, "the files make one photo");
        let work = photos.remove(0);
        Files {
            work,
            _dir: dir,
            pool,
        }
    }

    fn teardown<T, U>(done: (Files<T>, U)) {
        drop(done);
    }

    fn tree() -> Files<PathBuf> {
        let (jpeg, raf) = (camera_jpeg(), raf(&camera_jpeg(), Some((400, 300))));
        let mut names = Vec::new();
        for folder in 0..FOLDERS {
            for n in 0..PHOTOS_EACH {
                let base = format!("shoot-{folder}/DSCF{n:04}");
                names.push((format!("{base}.JPG"), jpeg.clone()));
                names.push((format!("{base}.RAF"), raf.clone()));
            }
        }
        let names: Vec<_> = (names.iter())
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        let (dir, _, pool) = files(&names);
        let work = dir.path().to_owned();
        Files {
            work,
            _dir: dir,
            pool,
        }
    }

    fn jpeg() -> Files<Photo> {
        let (w, h) = JPEG_SIZE;
        photo(&[("DSCF0001.JPG", &camera_jpeg_of(w, h))])
    }

    /// A RAF whose preview is the camera JPEG, as an X100VI writes one.
    fn raf_with_preview() -> Files<Photo> {
        let (w, h) = JPEG_SIZE;
        let raf = raf(&camera_jpeg_of(w, h), Some((6240, 4160)));
        photo(&[("DSCF0001.RAF", &raf)])
    }

    fn pair_of_files() -> Files<Photo> {
        let jpeg = camera_jpeg();
        let raf = raf(&jpeg, Some((400, 300)));
        photo(&[("DSCF0001.JPG", &jpeg), ("DSCF0001.RAF", &raf)])
    }

    fn developable() -> Files<Photo> {
        let (w, h) = RAW_SIZE;
        photo(&[("DSCF0001.RAF", &developable_raf_of(w, h))])
    }

    // The scan of a tree of RAF+JPEG pairs, with each photo's sort time. The app reads the times
    // on several threads, and this reads them one after another. gungraun takes no doc comments
    // on a benchmark.
    #[library_benchmark]
    #[bench::pairs(setup = tree, teardown = teardown)]
    fn scan(files: Files<PathBuf>) -> (Files<PathBuf>, usize) {
        let photos = files.pool.install(|| {
            let tree = scan_tree(black_box(&files.work)).expect("the tree is read");
            let photos: Vec<&Photo> = all_photos(&tree, Vec::new());
            let times: Vec<_> = photos.iter().map(|photo| sort_time(photo)).collect();
            black_box(times).len()
        });
        assert_eq!(photos, FOLDERS * PHOTOS_EACH);
        (files, photos)
    }

    fn all_photos<'a>(folder: &'a cerno_core::Folder, mut out: Vec<&'a Photo>) -> Vec<&'a Photo> {
        out.extend(folder.photos());
        folder
            .children()
            .iter()
            .fold(out, |out, child| all_photos(child, out))
    }

    #[library_benchmark]
    #[bench::jpeg(setup = jpeg, teardown = teardown)]
    #[bench::raf_preview(setup = raf_with_preview, teardown = teardown)]
    fn thumbnail(files: Files<Photo>) -> (Files<Photo>, u32) {
        let made = files
            .pool
            .install(|| make_thumbnail(black_box(&files.work)));
        let width = made.expect("the thumbnail is made").width;
        (files, width)
    }

    #[library_benchmark]
    #[bench::pair(setup = pair_of_files, teardown = teardown)]
    fn details(files: Files<Photo>) -> (Files<Photo>, bool) {
        let read = files.pool.install(|| shot_details(black_box(&files.work)));
        let has_iso = read.expect("the details are read").iso.is_some();
        (files, has_iso)
    }

    // Writes a new sidecar, reads it back, then changes the mark in it.
    #[library_benchmark]
    #[bench::new(setup = pair_of_files, teardown = teardown)]
    fn sidecar(files: Files<Photo>) -> (Files<Photo>, bool) {
        let photo = black_box(&files.work);
        let read = files.pool.install(|| {
            write_mark(photo, Some(&Mark::Delete)).expect("the mark is written");
            let read = read_sidecar(photo).expect("the sidecar is read");
            let to = Mark::Move("./picks".to_owned());
            write_mark(photo, Some(&to)).expect("the mark is changed");
            read
        });
        let deleted = read.0 == Some(Mark::Delete);
        (files, deleted)
    }

    #[library_benchmark]
    #[bench::sharpened(setup = developable, teardown = teardown)]
    fn develop(files: Files<Photo>) -> (Files<Photo>, u32) {
        let wanted = Size::long_side(u32::from(RAW_SIZE.0));
        let picture = files
            .pool
            .install(|| develop_picture(black_box(&files.work), wanted, true));
        let width = picture.expect("the raw develops").rgb.width;
        (files, width)
    }

    library_benchmark_group!(
        name = slow_paths,
        benchmarks = [scan, thumbnail, details, sidecar, develop]
    );

    main!(library_benchmark_groups = slow_paths);

    pub fn run() {
        main();
    }
}
