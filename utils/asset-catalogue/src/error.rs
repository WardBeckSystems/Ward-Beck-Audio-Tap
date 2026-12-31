// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What can go wrong in the catalogue, by what the caller can do about it.

use std::fmt;

/// A failure of the catalogue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The request is wrong. The same request fails again.
    Refused(String),
    /// There is no such asset, entry or file.
    NotFound(String),
    /// Somebody else changed the asset since the caller read it: read it again.
    Conflict(String),
    /// Another program holds the database: try again later.
    Busy,
    /// The database file is damaged, or is not a catalogue. It is left as it is, for a repair or a restore.
    Damaged(String),
    /// A newer program made the database.
    Newer(String),
    /// The disk or the database gave another failure.
    Storage(String),
}

pub type Result<Good> = std::result::Result<Good, Error>;

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Refused(reason) | Error::NotFound(reason) | Error::Conflict(reason) | Error::Storage(reason) => formatter.write_str(reason),
            Error::Busy => formatter.write_str("the catalogue is in use by another program; try again"),
            Error::Damaged(reason) => write!(formatter, "the catalogue is damaged and is left as it is: {reason}"),
            Error::Newer(reason) => write!(formatter, "a newer version made the catalogue: {reason}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Error {
        use rusqlite::ErrorCode;
        match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Error::Busy,
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => Error::Damaged(error.to_string()),
            _ => Error::Storage(error.to_string()),
        }
    }
}

/// Gives a refusal with this reason.
pub(crate) fn refused<Good>(reason: impl Into<String>) -> Result<Good> {
    Err(Error::Refused(reason.into()))
}
