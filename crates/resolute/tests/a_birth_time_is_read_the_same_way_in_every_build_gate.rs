use std::path::{Path, PathBuf};

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("the source folder reads") {
        let path = entry.expect("a source entry").path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn no_product_code_asks_the_standard_library_for_a_birth_time_which_the_release_build_never_has() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    sources(&src, &mut found);
    let reader = src.join("storage/birth.rs");
    assert!(found.len() > 100 && found.contains(&reader), "the control failed: the walk did not reach the product sources ({} files)", found.len());
    let reader_text = std::fs::read_to_string(&reader).unwrap();
    assert!(reader_text.contains("SYS_statx") && reader_text.contains("STATX_BTIME"), "the control failed: the birth-time reader does not ask the kernel through statx");
    let asking: Vec<String> = found
        .iter()
        .filter(|path| **path != reader)
        .filter_map(|path| {
            let text = std::fs::read_to_string(path).unwrap_or_else(|why| panic!("{} could not be read: {why}", path.display()));
            text.lines().enumerate().find(|(_, line)| line.contains(".created()")).map(|(at, _)| format!("{}:{}", path.strip_prefix(&src).unwrap().display(), at + 1))
        })
        .collect();
    assert!(
        asking.is_empty(),
        "these read a birth time through std's created(), which the musl release build does not support, so the shipped binary never sees one; read it with storage::birth::of_path or of_file: {asking:?}"
    );
}
