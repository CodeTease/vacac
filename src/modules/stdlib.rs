use std::path::{Path, PathBuf};

/// Embedded standard-library root. The synthetic directory keeps module paths
/// deterministic and independent of where the compiler binary was installed.
pub(super) const ROOT: &str = "<stdlib>/std/mod.vca";

pub(super) fn files() -> Vec<(PathBuf, &'static str)> {
    [
        ("option.vca", include_str!("../../stdlib/std/option.vca")),
        ("result.vca", include_str!("../../stdlib/std/result.vca")),
        ("str.vca", include_str!("../../stdlib/std/str.vca")),
        ("vec.vca", include_str!("../../stdlib/std/vec.vca")),
        ("math.vca", include_str!("../../stdlib/std/math.vca")),
        ("io.vca", include_str!("../../stdlib/std/io.vca")),
        ("fs.vca", include_str!("../../stdlib/std/fs.vca")),
        ("env.vca", include_str!("../../stdlib/std/env.vca")),
        ("process.vca", include_str!("../../stdlib/std/process.vca")),
        ("cmp.vca", include_str!("../../stdlib/std/cmp.vca")),
        ("hash.vca", include_str!("../../stdlib/std/hash.vca")),
        (
            "collections.vca",
            include_str!("../../stdlib/std/collections.vca"),
        ),
        ("time.vca", include_str!("../../stdlib/std/time.vca")),
        ("random.vca", include_str!("../../stdlib/std/random.vca")),
        ("debug.vca", include_str!("../../stdlib/std/debug.vca")),
        ("gc.vca", include_str!("../../stdlib/std/gc.vca")),
        ("task.vca", include_str!("../../stdlib/std/task.vca")),
        ("thread.vca", include_str!("../../stdlib/std/thread.vca")),
        ("sync.vca", include_str!("../../stdlib/std/sync.vca")),
        ("mod.vca", include_str!("../../stdlib/std/mod.vca")),
    ]
    .into_iter()
    .map(|(path, source)| (Path::new("<stdlib>/std").join(path), source))
    .collect()
}
