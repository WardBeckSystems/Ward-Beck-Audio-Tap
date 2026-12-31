// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The folders that may be read and written: only those that the owner named.

use std::path::{Component, Path, PathBuf};

/// The allowed folders. Both lists are empty until the owner names one: then every import is refused.
#[derive(Clone, Debug, Default)]
pub struct Allowed {
    sources: Vec<PathBuf>,
    stores: Vec<PathBuf>,
}

/// Tells whether a path starts at the top and has no `..` in it.
fn is_plain(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|part| part == Component::ParentDir)
}

impl Allowed {
    /// Makes the lists. A folder that is not a whole path from the top is an error.
    pub fn new(sources: Vec<PathBuf>, stores: Vec<PathBuf>) -> Result<Allowed, String> {
        match sources.iter().chain(&stores).find(|folder| !is_plain(folder)) {
            Some(folder) => Err(format!("{}: an allowed folder is a whole path without ..", folder.display())),
            None => Ok(Allowed { sources, stores }),
        }
    }

    pub fn sources(&self) -> &[PathBuf] { &self.sources }
    pub fn stores(&self) -> &[PathBuf] { &self.stores }

    /// Gives the real path of a store. It has to be one of the list, and to be there.
    ///
    /// Why it is never made: the folder of a drive that is not connected would fill the disk of the system.
    pub fn store(&self, asked: &Path) -> Result<PathBuf, String> {
        let store = self.stores.iter().find(|store| store.as_path() == asked).ok_or_else(|| format!("{}: not an allowed store", asked.display()))?;
        let real = store.canonicalize().map_err(|error| format!("{}: {error}", store.display()))?;
        if real.is_dir() { Ok(real) } else { Err(format!("{}: not a folder", store.display())) }
    }

    /// Gives the real path of a source file or folder. It has to be inside an allowed source folder, with no link on the
    /// way, and outside every store.
    pub fn source(&self, asked: &Path) -> Result<PathBuf, String> {
        let refuse = |why: &str| Err(format!("{}: {why}", asked.display()));
        if !is_plain(asked) {
            return refuse("a source is a whole path without ..");
        }
        let Some((root, inside)) = self.sources.iter().find_map(|root| Some((root, asked.strip_prefix(root).ok()?))) else {
            return refuse("not in an allowed source folder");
        };
        let real_root = root.canonicalize().map_err(|error| format!("{}: {error}", root.display()))?;
        let real = asked.canonicalize().map_err(|error| format!("{}: {error}", asked.display()))?;
        // `join` with nothing would add a slash.
        let expected = if inside.as_os_str().is_empty() { real_root } else { real_root.join(inside) };
        if real != expected {
            return refuse("there is a link on the way, and links are not followed");
        }
        if self.is_in_store(&real) {
            return refuse("it is in a store already");
        }
        Ok(real)
    }

    fn is_in_store(&self, real: &Path) -> bool {
        self.stores.iter().filter_map(|store| store.canonicalize().ok()).any(|store| real.starts_with(store))
    }
}
