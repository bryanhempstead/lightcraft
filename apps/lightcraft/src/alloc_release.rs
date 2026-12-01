//! Give memory the system allocator keeps after frees back to the system
//! ([`lightcraft_engine::memory::set_release_hook`]). The platform call lives in
//! `lightcraft-sysmem`, the workspace's only crate allowed `unsafe`.

/// Install the hooks (memory release, thread urgency).
pub fn install() {
    lightcraft_engine::memory::set_release_hook(release);
    lightcraft_engine::memory::set_urgency_hook(urgency);
}

/// The photo on screen renders ahead of other work, background finders after it (macOS QoS).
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
