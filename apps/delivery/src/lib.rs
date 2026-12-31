// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Delivery packages on the Tap port: files for a receiver, rendered from recordings and virtual clips to a declared profile,
//! checked, in one folder with a manifest (WardBeckSystems/WBSps.ca-Site-building-tools#159). The crate wbs-delivery-package does the
//! work; this one has the routes and the thread. The packages stay on this computer: nothing is sent.
//!
//! ```text
//! GET  /api/delivery                    {error, profiles: [{name, confirmed_by_owner}], jobs: [{job, state, profile, package,
//!                                       error, faults, files, review_notes}]}, the newest job first
//! GET  /api/delivery?profiles=1         {profiles: […]}: each whole profile, with the document of each value
//! GET  /api/delivery?packages=1         {packages: [{package, uuid, title, made_at, profile}]}
//! GET  /api/delivery?verify=<package>   {is_whole, problems}: reads the whole package again
//! POST /api/delivery {"action": "deliver", "profile", "title", "files": [{"role", "layout", "asset" | "clip", …}], …}   {job}
//!                    {"action": "stop", "job"?}     one job or all; nothing of a stopped package stays
//! ```
//! 400: a wrong request. `WBS_DELIVERY_FOLDER` is the folder of the packages; without it every delivery is refused.
//! `WBS_DELIVERY_PROFILES` is a file with other profiles.
//!
//! A file of a recording whose beds and objects are declared in the asset catalogue gets that declaration as its `audio_model`
//! when the request has none, the profile takes one, and it says what each channel of the layout is (audio_models.rs).
//!
//! A job that made a package has `review_notes`: for each file, how many review notes of its recordings lie in it and how many
//! are open, from `/api/catalogue/notes` (review_notes.rs, WardBeckSystems/WBSps.ca-Site-building-tools#157). Counts only.
//!
//! A recording is found by its UUID (Universally Unique Identifier) with `GET /api/sprockets/asset`, and its metadata with
//! `GET /api/catalogue/ebucore`. Why routes: no plugin uses another one directly.

mod audio_models;
mod desk;
mod plugin;
mod review_notes;

#[cfg(test)]
mod tests;

pub use plugin::plug;
