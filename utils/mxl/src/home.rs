// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The home domain and the flow registry: where this Tap's flows are, and how a plugin finds a flow by its id.
//!
//! Why a separate file: finding a flow is a different job from writing it (write.rs). The MXL (Media eXchange Layer) application gives the
//! finder (`provide_home`) when it plugs in. Without the finder, a plugin still gets the default home (the shared memory base
//! and the engine's domain) and the flows registered here. Thus no plugin depends on the MXL application.
//! lib.rs re-exports all items. Users: every plugin (`wbs_mxl::engine()`), apps/mxl (`provide_home`), the racks
//! (`register_flow`).

use super::*;

/// The flows that another application writes (for example the module outputs of the FILTERS and DYNAMICS racks).
///
/// Why: after registration, the engine lists, meters and finds these flows like its own flows.
#[doc(hidden)]
pub static REGISTERED: Mutex<Vec<Arc<MxlFlow>>> = Mutex::new(Vec::new());

/// Makes `flow` one of the engine's flows. A registered flow with the same id is replaced.
///
/// Why: a rack module's output must show in the router and the meters like an engine flow.
pub fn register_flow(flow: Arc<MxlFlow>) {
    let mut registered = REGISTERED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    registered.retain(|registered_flow| registered_flow.flow_id != flow.flow_id);
    registered.push(flow);
}

/// Removes a registered flow (its writer stopped). The caller closes the flow.
///
/// Why: a stopped module output must go out of the lists.
pub fn unregister_flow(flow_id: &str) {
    REGISTERED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).retain(|registered_flow| registered_flow.flow_id != flow_id);
}

/// Gives a copy of the list of registered flows. Why: the engine and `Home` add them to their lists.
pub fn registered_flows() -> Vec<Arc<MxlFlow>> {
    REGISTERED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
}

/// The questions about the home domain that the MXL application answers.
///
/// Why: the plugins must find flows without a dependency on the MXL application. The application implements this
/// trait and gives it with `provide_home`.
pub trait Locate: Send + Sync {
    /// Gives the shared memory base folder. Why: all domains are under it.
    fn shm_base_dir(&self) -> String;
    /// Gives the id of the engine's domain. Why: new flows go into it.
    fn domain_id(&self) -> String;
    /// Gives one of the engine's own flows (or a registered flow). Why: a module reads it by its id.
    fn flow(&self, flow_id: &str) -> Option<Arc<MxlFlow>>;
    /// Gives a flow that another writer owns (another domain, another process). Why: a module can read it too.
    fn external_flow(&self, flow_id: &str) -> Option<ExtFlow>;
    /// Gives every domain and flow under the shared memory base (the scan of /api/mxl). Why: the pages list them.
    fn scan_all_domains(&self) -> Value;
    /// Gives the ids of the engine's own flows. Why: the pickers list them.
    fn flow_ids(&self) -> Vec<String>;
}

/// The finder that the MXL application gave. Empty when the application is not in the build.
static LOCATE: OnceLock<Box<dyn Locate>> = OnceLock::new();

/// Sets the finder. The MXL application calls it one time, when it plugs in. A second call has no effect.
///
/// Why: `Home` answers with the application's engine when the application is in the build.
pub fn provide_home(locate: Box<dyn Locate>) {
    let _ = LOCATE.set(locate);
}

/// The home domain, as every plugin asks for it: `wbs_mxl::engine().domain_id()`, `.flow(id)` …
///
/// Why: one handle that works with and without the MXL application.
pub struct Home;

/// Gives the home domain: a shell-library handle. The MXL application answers behind it when it is in the build.
///
/// Why: the plugins call `engine()` as they called the engine of the MXL application before the split.
pub fn engine() -> &'static Home {
    &Home
}

impl Home {
    /// Gives the shared memory base folder (the default when there is no finder). Why: see `Locate::shm_base_dir`.
    pub fn shm_base_dir(&self) -> String {
        LOCATE.get().map(|locate| locate.shm_base_dir()).unwrap_or_else(util::shm_base)
    }
    /// Gives the engine's domain id (`ENGINE_DOMAIN_ID` when there is no finder). Why: see `Locate::domain_id`.
    pub fn domain_id(&self) -> String {
        LOCATE.get().map(|locate| locate.domain_id()).unwrap_or_else(|| ENGINE_DOMAIN_ID.to_string())
    }
    /// Gives an engine flow by its id (a registered flow when there is no finder). Why: see `Locate::flow`.
    pub fn flow(&self, flow_id: &str) -> Option<Arc<MxlFlow>> {
        match LOCATE.get() {
            Some(locate) => locate.flow(flow_id),
            None => registered_flows().into_iter().find(|registered_flow| registered_flow.flow_id == flow_id),
        }
    }
    /// Gives an external flow by its id (None when there is no finder). Why: see `Locate::external_flow`.
    pub fn external_flow(&self, flow_id: &str) -> Option<ExtFlow> {
        LOCATE.get().and_then(|locate| locate.external_flow(flow_id))
    }
    /// Gives the ids of the engine's flows (the registered flows when there is no finder). Why: see `Locate::flow_ids`.
    pub fn flow_ids(&self) -> Vec<String> {
        match LOCATE.get() {
            Some(locate) => locate.flow_ids(),
            None => registered_flows().iter().map(|registered_flow| registered_flow.flow_id.clone()).collect(),
        }
    }
    /// Gives the scan of all domains (null when there is no finder). Why: see `Locate::scan_all_domains`.
    pub fn scan_all_domains(&self) -> Value {
        LOCATE.get().map(|locate| locate.scan_all_domains()).unwrap_or(Value::Null)
    }
}
