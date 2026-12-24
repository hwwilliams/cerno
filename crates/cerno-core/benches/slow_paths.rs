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
    use std::io;
    use std::path::{Path, PathBuf};

    use cerno_core::{
        Folder, Mark, Photo, Picture, Size, develop_picture, make_thumbnail, pair, read_sidecar,
        scan_tree, shot_details, sort_time, write_mark,
    };
    use cerno_test_files::{camera_jpeg, camera_jpeg_of, camera_raf, developable_raf_of, raf};
    use gungraun::prelude::*;
    use jiff::Timestamp;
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
    /// it, and the pool it runs in. Each benchmark hands it back for the teardown, so deleting the
    /// folder isn't counted.
    struct Files<T> {
        work: T,
        _dir: TempDir,
        pool: ThreadPool,
    }

    /// Writes each named file to a new temp folder under `target/tmp`, which is on disk. `work`
    /// picks what the benchmark works on from the folder and the files' paths.
    fn files<'a, N: AsRef<Path>, T>(
        names: impl IntoIterator<Item = (N, &'a [u8])>,
        work: impl FnOnce(&Path, Vec<PathBuf>) -> T,
    ) -> Files<T> {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("the folder is made");
        let write = |(name, bytes): (N, &[u8])| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().expect("a file has a folder"))
                .expect("the subfolder is made");
            std::fs::write(&path, bytes).expect("the file is written");
            path
        };
        let paths = names.into_iter().map(write).collect();
        let pool = ThreadPoolBuilder::new().num_threads(1).use_current_thread();
        Files {
            work: work(dir.path(), paths),
            _dir: dir,
            pool: pool.build().expect("the pool starts"),
        }
    }

    /// The photo made of `names`, each a file name and its bytes.
    fn photo(names: &[(&str, &[u8])]) -> Files<Photo> {
        files(names.iter().copied(), |_, paths| {
            let [photo] = <[Photo; 1]>::try_from(pair(paths)).expect("the files make one photo");
            photo
        })
    }

    fn teardown<T>(files: Files<T>) {
        drop(files);
    }

    fn tree() -> Files<PathBuf> {
        let (jpeg, raf) = (camera_jpeg(), camera_raf());
        let (jpeg, raf) = (jpeg.as_slice(), raf.as_slice());
        let names = (0..FOLDERS).flat_map(|folder| {
            (0..PHOTOS_EACH).flat_map(move |n| {
                let base = format!("shoot-{folder}/DSCF{n:04}");
                [(format!("{base}.JPG"), jpeg), (format!("{base}.RAF"), raf)]
            })
        });
        files(names, |dir, _| dir.to_owned())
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
        photo(&[
            ("DSCF0001.JPG", &camera_jpeg()),
            ("DSCF0001.RAF", &camera_raf()),
        ])
    }

    fn developable() -> Files<Photo> {
        let (w, h) = RAW_SIZE;
        photo(&[("DSCF0001.RAF", &developable_raf_of(w, h))])
    }

    // gungraun counts the instructions run inside any function whose name holds
    // `__gungraun_wrapper_mod`, which is where it puts each benchmark. Entering another such function
    // turns the count off until it returns. A closure written in a benchmark puts the benchmark's
    // name into the generic functions it's passed to, such as rayon's, so the benchmarks pass named
    // functions to `Files::run` instead. gungraun takes no doc comments on a benchmark.

    #[library_benchmark]
    #[bench::pairs(setup = tree, teardown = teardown)]
    fn scan(files: Files<PathBuf>) -> Files<PathBuf> {
        let times = black_box(files.run(scan_and_sort));
        assert_eq!(times.len(), FOLDERS * PHOTOS_EACH);
        files
    }

    #[library_benchmark]
    #[bench::jpeg(setup = jpeg, teardown = teardown)]
    #[bench::raf_preview(setup = raf_with_preview, teardown = teardown)]
    fn thumbnail(files: Files<Photo>) -> Files<Photo> {
        black_box(files.run(make_thumbnail)).expect("the thumbnail is made");
        files
    }

    #[library_benchmark]
    #[bench::pair(setup = pair_of_files, teardown = teardown)]
    fn details(files: Files<Photo>) -> Files<Photo> {
        black_box(files.run(shot_details)).expect("the details are read");
        files
    }

    #[library_benchmark]
    #[bench::new(setup = pair_of_files, teardown = teardown)]
    fn sidecar(files: Files<Photo>) -> Files<Photo> {
        let read = black_box(files.run(mark_twice));
        assert_eq!(read, Some(Mark::Delete));
        files
    }

    #[library_benchmark]
    #[bench::sharpened(setup = developable, teardown = teardown)]
    fn develop(files: Files<Photo>) -> Files<Photo> {
        black_box(files.run(develop_sharpened)).expect("the raw develops");
        files
    }

    impl<T> Files<T> {
        /// Gives what `work` gives for this photo or folder, run in the one-thread pool.
        fn run<R: Send>(&self, work: fn(&T) -> R) -> R
        where
            T: Sync,
        {
            self.pool.install(|| work(black_box(&self.work)))
        }
    }

    /// Scans the tree, then reads each photo's sort time. The app reads the times on several
    /// threads, and this reads them one after another.
    #[expect(
        clippy::ptr_arg,
        reason = "`Files::run` hands over the folder as it holds it"
    )]
    fn scan_and_sort(root: &PathBuf) -> Vec<Timestamp> {
        let tree = scan_tree(root).expect("the tree is read");
        let mut photos = Vec::new();
        all_photos(&tree, &mut photos);
        photos.into_iter().map(sort_time).collect()
    }

    fn all_photos<'a>(folder: &'a Folder, out: &mut Vec<&'a Photo>) {
        out.extend(folder.photos());
        for child in folder.children() {
            all_photos(child, out);
        }
    }

    /// Writes a new sidecar, reads it back, then changes the mark in it. Gives the mark read back.
    fn mark_twice(photo: &Photo) -> Option<Mark> {
        write_mark(photo, Some(&Mark::Delete)).expect("the mark is written");
        let (read, _) = read_sidecar(photo).expect("the sidecar is read");
        let to = Mark::Move("./picks".to_owned());
        write_mark(photo, Some(&to)).expect("the mark is changed");
        read
    }

    fn develop_sharpened(photo: &Photo) -> io::Result<Picture> {
        develop_picture(photo, Size::long_side(u32::from(RAW_SIZE.0)), true)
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
