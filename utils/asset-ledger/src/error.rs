// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What can go wrong with the ledger. Every refusal and every failure is one of these: nothing is dropped without a word.

/// The result of the calls of this crate.
pub type Result<Output> = std::result::Result<Output, Error>;

/// A refusal or a failure.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// The entry is wrong. Nothing was written.
    Refused(String),
    /// Another program holds the ledger or the scrub. Nothing was written.
    Busy(String),
    /// The disk refused. The entry may be missing or half written; the next entry says so.
    Storage(String),
}

impl Error {
    /// Gives the failure of a file operation, with the file that it was about.
    pub(crate) fn storage(path: &std::path::Path, error: &std::io::Error) -> Error {
        Error::Storage(format!("{}: {error}", path.display()))
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        let (Error::Refused(reason) | Error::Busy(reason) | Error::Storage(reason)) = self;
        formatter.write_str(reason)
    }
}

impl std::error::Error for Error {}
