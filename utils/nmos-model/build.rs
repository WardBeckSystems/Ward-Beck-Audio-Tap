// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The build step: bundles the MS-05-02 models (models/, AMWA, Apache 2.0).
//!
//! Why: classes.rs includes the models as text, so that the crate needs no files at run time.

use std::fmt::Write as _;
use std::path::PathBuf;

/// Writes generated.rs (CLASSES and DATATYPES). Why: Cargo runs it before the build.
fn main() {
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let mut g = String::new();
    for kind in ["classes", "datatypes"] {
        let dir = here.join("models").join(kind);
        println!("cargo:rerun-if-changed={}", dir.display());
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect()).unwrap_or_default();
        files.sort();
        let _ = writeln!(g, "pub static {}: &[&str] = &[", kind.to_uppercase());
        for f in files {
            let _ = writeln!(g, "    include_str!({:?}),", f.display().to_string());
        }
        let _ = writeln!(g, "];");
    }
    std::fs::write(out.join("generated.rs"), g).unwrap();
}
