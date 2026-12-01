//! Give memory the system allocator keeps after frees back to the system
//! ([`lightcraft_engine::memory::set_release_hook`]). The platform call lives in
//! `lightcraft-sysmem`, the workspace's only crate allowed `unsafe`.

/// Install the hook.
pub fn install() {
    lightcraft_engine::memory::set_release_hook(release);
    lightcraft_engine::memory::set_urgency_hook(urgency);
}

/// The photo on screen renders ahead of other work, background work after it (macOS QoS), as in
/// the app (headless snapshots, MCP).
fn urgency(background: bool) {
    let _ = lightcraft_sysmem::set_thread_urgency(if background {
        lightcraft_sysmem::Urgency::Background
    } else {
        lightcraft_sysmem::Urgency::Interactive
    });
}

fn release() {
    let _ = lightcraft_sysmem::release_free_memory();
}
