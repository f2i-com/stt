use std::{env, fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=src/glue.js");
    // Preserve line breaks, comments and credits. The only multiline literals
    // in this SDK are JavaScript source for the worker and audio worklet.
    let source = fs::read_to_string("src/glue.js").unwrap();
    let glue = source
        .lines()
        .map(str::trim_start)
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(out.join("glue.js"), glue).unwrap();
}
