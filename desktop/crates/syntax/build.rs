use std::fmt::Write;
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    let grammars = manifest.join("grammars");
    println!("cargo::rerun-if-changed={}", grammars.display());
    let mut names: Vec<String> = std::fs::read_dir(&grammars)
        .expect("crates/syntax/grammars exists; write it with desktop/parity/corpus/write-shiki.ts")
        .map(|entry| {
            entry
                .expect("a readable grammars entry")
                .file_name()
                .into_string()
                .expect("a UTF-8 grammar file name")
        })
        .filter_map(|file| file.strip_suffix(".json").map(str::to_owned))
        .collect();
    names.sort();
    let mut table = String::from("pub(crate) static GRAMMARS: &[(&str, &str)] = &[\n");
    for name in &names {
        let path = grammars.join(format!("{name}.json"));
        writeln!(
            table,
            "    ({name:?}, include_str!({:?})),",
            path.display().to_string()
        )
        .expect("writing to a String");
    }
    table.push_str("];\n");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    std::fs::write(out.join("grammars.rs"), table).expect("OUT_DIR is writable");
}
