//! Each legacy Direct3D device keeps its own state (Wine: dlls/ddraw/device.c d3d_device_init
//! makes every d3d_device a WINED3D_SBT_PRIMARY stateblock; d3d_device_apply_state reapplies it
//! when ddraw->device_last_applied_state is another device). Here one d3d9 device serves every
//! legacy device (issue 537), so the state of the device that used it last lives in d3d9's
//! State and every other device's is parked here, swapped in when that device is next used.
// provenance: wine-informed dlls/ddraw/device.c d3d_device_apply_state

use crate::fxhash::FxHashMap as HashMap;

/// The part of the d3d9 and d3d6 state a device owns: render, texture stage and sampler
/// states, transforms, material, lights, clip planes, viewport and scissor, the ddraw
/// object's lighting model, and d3d6's legacy texture blend.
#[derive(Clone, Default)]
pub struct DevState {
    render_states: Vec<u32>,
    stage_states: Vec<[u32; 33]>,
    sampler_states: Vec<[u32; 14]>,
    transforms: HashMap<u32, [f32; 16]>,
    material: [f32; 17],
    lights: HashMap<u32, ([u32; 26], bool)>,
    clip_planes: crate::d3d9::stateblock::ClipPlanes,
    viewport: [u32; 6],
    scissor: [i32; 4],
    legacy_lighting: bool,
    map_blend: Option<u32>,
    texture_handle: u32,
}

impl DevState {
    /// Take the live state out of d3d9 and d3d6 (left as it was).
    fn save() -> DevState {
        let (map_blend, texture_handle) = {
            let d6 = crate::d3d6::lock();
            (d6.map_blend, d6.texture_handle)
        };
        let st = crate::d3d9::lock();
        DevState {
            render_states: (*st.render_states).clone(),
            stage_states: (*st.stage_states).clone(),
            sampler_states: (*st.sampler_states).clone(),
            transforms: (*st.transforms).clone(),
            material: st.material,
            lights: (*st.lights).clone(),
            clip_planes: st.clip_planes,
            viewport: st.viewport,
            scissor: st.scissor,
            legacy_lighting: st.legacy_lighting,
            map_blend,
            texture_handle,
        }
    }

    /// Make this the live state.
    fn load(self) {
        {
            let mut st = crate::d3d9::lock();
            *st.render_states = self.render_states;
            *st.stage_states = self.stage_states;
            *st.sampler_states = self.sampler_states;
            *st.transforms = self.transforms;
            st.material = self.material;
            *st.lights = self.lights;
            st.clip_planes = self.clip_planes;
            st.viewport = self.viewport;
            st.scissor = self.scissor;
            st.legacy_lighting = self.legacy_lighting;
        }
        let mut d6 = crate::d3d6::lock();
        d6.map_blend = self.map_blend;
        d6.texture_handle = self.texture_handle;
    }
}

/// Make device `id`'s state the live one, parking the previous owner's (Wine:
/// d3d_device_apply_state, when ddraw->device_last_applied_state isn't this device). Every path
/// that reads or writes a device's d3d9 state calls this first.
pub(super) fn use_state(id: u32) {
    use_state_in(&mut super::lock(), id);
}

/// `use_state` for the device whose interface is `this`, under one lock; returns its id (0
/// when `this` isn't a device).
pub(super) fn use_state_of(this: u32) -> u32 {
    let mut st = super::lock();
    let id = match st.objs.get(&this) {
        Some(super::Obj::Device(id, _)) => *id,
        _ => 0,
    };
    use_state_in(&mut st, id);
    id
}

/// `use_state` with d3dim's state already locked (only d3d9's and d3d6's are taken here).
pub(super) fn use_state_in(st: &mut super::State, id: u32) {
    if st.state_owner == id || !st.devices.contains_key(&id) {
        return;
    }
    let owner = std::mem::replace(&mut st.state_owner, id);
    // The outgoing owner's state is kept only while that device lives.
    let live = (owner != 0 && st.devices.contains_key(&owner)).then(DevState::save);
    match st.parked.remove(&id) {
        Some(m) => m.load(),
        // Every device but the owner is parked (create parks the owner before resetting), so
        // only a device whose owner went away gets here: it takes the live state.
        None => log::warn!("d3dim: device {id:#x} has no parked state; it takes the live one"),
    }
    if let Some(live) = live {
        st.parked.insert(owner, live);
    }
}

/// A device is being made: park the live state's owner (its state stays its own) before the
/// new device's fresh state block replaces the live one, and make the new one the owner.
pub(super) fn park_for_new(id: u32) {
    let owner = super::lock().state_owner;
    if owner != 0 && owner != id {
        let live = DevState::save();
        let mut st = super::lock();
        if st.devices.contains_key(&owner) {
            st.parked.insert(owner, live);
        }
    }
    super::lock().state_owner = id;
}

/// A device is gone: its parked state goes with it.
pub(super) fn forget(id: u32) {
    let mut st = super::lock();
    st.parked.remove(&id);
    if st.state_owner == id {
        st.state_owner = 0;
    }
}
