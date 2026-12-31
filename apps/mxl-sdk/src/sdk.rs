// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The official MXL (Media eXchange Layer) SDK (Software Development Kit): libmxl, loaded one time, and one SDK instance for each domain.
//!
//! Every call is the SDK's own call (MXL-SDK/rust/mxl over the C API (Application Programming Interface)).
//!
//! Why a separate file: the load of libmxl and the instances are one job. The MXL reader (reader.rs) and the MXL
//! writer (writer.rs) use them. This file re-exports the functions of reader.rs and writer.rs that lib.rs calls
//! (`sdk::compare`, `sdk::reader`, `sdk::start` …). Unix only.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub use crate::reader::{compare, reader};
pub use crate::writer::{start, writer_flows, writer_switched};

/// The loaded libmxl API. Why: all SDK calls take it.
type Api = Arc<mxl::MxlApi>;

/// The result of the one load of libmxl: the API (or none), its path, the error and the version.
/// Why: the status shows why the SDK did not load.
struct Loaded {
    api: Option<Api>,
    path: String,
    error: String,
    version: String,
}

/// Loads libmxl at the first call (from the first path of `candidates` that loads) and logs the result.
///
/// Why: the Tap builds and runs without libmxl. The load is at run time and occurs only one time.
fn loaded() -> &'static Loaded {
    static LOADED: OnceLock<Loaded> = OnceLock::new();
    LOADED.get_or_init(|| {
        let mut tried = Vec::new();
        for path_candidate in candidates() {
            match mxl::load_api(&path_candidate) {
                Ok(api) => {
                    let version = mxl::get_version(&api).map(|version_details| version_details.full).unwrap_or_default();
                    let path = path_candidate.to_string_lossy().into_owned();
                    wbs_log::information("MXL", &format!("MXL SDK loaded: libmxl {version} ({path})"));
                    return Loaded { api: Some(api), path, error: String::new(), version };
                }
                Err(error) => tried.push(format!("{}: {error}", path_candidate.display())),
            }
        }
        let error = if tried.is_empty() { "no libmxl found".into() } else { tried.join("; ") };
        wbs_log::warn("MXL", &format!("MXL SDK not loaded ({error}); build it with linux/build-mxl-sdk.sh"));
        Loaded { api: None, path: String::new(), error, version: String::new() }
    })
}

/// Gives the paths where libmxl can be, in this order: WBS_MXL_SO (alone, when it is set), the SDK's own build,
/// the folder of the Tap (and its lib/), /opt/mxl/lib, the search of the system's dynamic loader.
///
/// Why: the user can set the library with WBS_MXL_SO. Else the Tap finds the usual builds.
fn candidates() -> Vec<PathBuf> {
    let name = format!("{}mxl{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX);
    let mut paths = Vec::new();
    if let Ok(path_text) = std::env::var("WBS_MXL_SO") {
        if !path_text.is_empty() {
            return vec![PathBuf::from(path_text)];
        }
    }
    paths.push(mxl::config::get_mxl_so_path());
    if let Some(folder) = std::env::current_exe().ok().and_then(|executable| executable.parent().map(Path::to_path_buf)) {
        paths.push(folder.join(&name));
        paths.push(folder.join("lib").join(&name));
    }
    paths.push(PathBuf::from("/opt/mxl/lib").join(&name));
    paths.retain(|path_text| path_text.exists());
    paths.push(PathBuf::from(name)); // The dynamic loader's own search.
    paths
}

/// Gives the libmxl API, or None when it did not load. Why: the reader, the writer and lib.rs check it.
pub fn api() -> Option<Api> {
    loaded().api.clone()
}

/// Gives the load error (empty when libmxl loaded). Why: the NO SDK messages show it.
pub fn load_error() -> String {
    loaded().error.clone()
}

/// Gives the SDK part of GET /api/mxlsdk: loaded, version, path, error, source. Why: the face shows it.
pub fn describe() -> Value {
    let loaded_library = loaded();
    json!({
        "loaded": loaded_library.api.is_some(),
        "version": loaded_library.version,
        "path": loaded_library.path,
        "error": loaded_library.error,
        "source": "github.com/dmf-mxl/mxl (MXL-SDK)",
    })
}

// ─── The instances: one for each domain folder ───


/// Gives the SDK instance of a domain folder. It makes the instance at the first call and keeps it.
///
/// Why: the SDK works through one instance for each domain. The reader and the writer share them.
pub(crate) fn instance(domain_folder: &Path) -> Option<mxl::MxlInstance> {
    static INSTANCES: OnceLock<Mutex<HashMap<PathBuf, mxl::MxlInstance>>> = OnceLock::new();
    let mut instances = INSTANCES.get_or_init(Default::default).lock().unwrap_or_else(|error| error.into_inner());
    if let Some(instance) = instances.get(domain_folder) {
        return Some(instance.clone_handle());
    }
    match mxl::MxlInstance::new(api()?, &domain_folder.to_string_lossy(), "") {
        Ok(instance) => {
            let handle = instance.clone_handle();
            instances.insert(domain_folder.to_path_buf(), instance);
            Some(handle)
        }
        Err(error) => {
            wbs_log::warn("MXL", &format!("MXL SDK: no instance for {} ({error})", domain_folder.display()));
            None
        }
    }
}

/// Gives a second handle to the same SDK instance. Why: the map keeps one handle, and the caller gets another.
trait CloneHandle {
    fn clone_handle(&self) -> Self;
}
impl CloneHandle for mxl::MxlInstance {
    /// Gives a clone of the instance handle. Why: see `CloneHandle`.
    fn clone_handle(&self) -> Self {
        self.clone()
    }
}

/// Finds the domain folder that holds `<flow_id>.mxl-flow` under the MXL root (at most two levels down).
///
/// Why: the MXL reader must open a flow in its own domain, and the flow id does not give the domain.
pub(crate) fn domain_of(flow_id: &str) -> Option<PathBuf> {
    let want = format!("{flow_id}.mxl-flow");
    let root = PathBuf::from(wbs_common::shared_memory_base());
    let mut folders = vec![root];
    for _depth in 0..2 {
        let mut next = Vec::new();
        for folder in folders {
            if folder.join(&want).is_dir() {
                return Some(folder);
            }
            if let Ok(entries) = std::fs::read_dir(&folder) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() && path.extension().is_none_or(|extension| extension != "mxl-flow") {
                        next.push(path);
                    }
                }
            }
        }
        folders = next;
    }
    None
}
