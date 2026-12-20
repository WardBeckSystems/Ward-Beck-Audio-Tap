// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The build step: bundles the MS-05-02 models (models/, AMWA (Advanced Media Workflow Association), Apache 2.0).
//!
//! Why: classes.rs includes the models as text, so that the crate needs no files at run time.

use std::fmt::Write as _;
use std::path::PathBuf;

/// Writes generated.rs (CLASSES and DATATYPES). Why: Cargo runs it before the build.
fn main() {
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let mut generated = String::new();
    for kind in ["classes", "datatypes"] {
        let folder = here.join("models").join(kind);
        println!("cargo:rerun-if-changed={}", folder.display());
        let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        let _ = writeln!(generated, "pub static {}: &[&str] = &[", kind.to_uppercase());
        for file in files {
            let _ = writeln!(generated, "    include_str!({:?}),", file.display().to_string());
        }
        let _ = writeln!(generated, "];");
    }
    std::fs::write(out.join("generated.rs"), generated).unwrap();
}
