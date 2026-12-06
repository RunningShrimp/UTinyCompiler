//! Package-level `InterfaceDigest` reuse records for `WholeProjectV2` frontends.

use std::collections::BTreeMap;

use crate::cache::{CacheAccess, CacheMode, ModuleReuseEntry};

/// Records package-level `InterfaceDigest` entries for `WholeProjectV2` frontends
/// that produce multi-package interfaces (e.g. `go1/0.3`).
pub(crate) fn record_package_interfaces(
    profile: &str,
    package_interfaces: &BTreeMap<String, (String, String)>,
    cache: &mut CacheAccess<'_>,
) {
    let shared_cache = cache.shared_cache();
    let mode = cache.mode();
    for (mid, (src_digest, iface_digest)) in package_interfaces {
        if mode == CacheMode::Full {
            cache.reuse.modules.misses += 1;
            cache.reuse.modules.entries.push(ModuleReuseEntry {
                module_id: mid.clone(),
                stage: "package",
                reason: "forced_full",
                interface_digest: iface_digest.clone(),
            });
            continue;
        }
        let prev = shared_cache.load_v3_interface(profile, mid);
        let (hit, reason) = match prev {
            Some(ref p) if p.source_digest == *src_digest => (true, "interface_hit"),
            Some(ref p)
                if p.source_digest != *src_digest && p.interface_digest == *iface_digest =>
            {
                cache.reuse.modules.early_cutoffs += 1;
                (false, "early_cutoff_recompiled")
            }
            _ => (false, "new_key"),
        };
        if hit {
            cache.reuse.modules.hits += 1;
        } else {
            cache.reuse.modules.misses += 1;
            shared_cache.store_v3_interface(profile, mid, src_digest, iface_digest);
        }
        cache.reuse.modules.entries.push(ModuleReuseEntry {
            module_id: mid.clone(),
            stage: "package",
            reason,
            interface_digest: iface_digest.clone(),
        });
    }
    if mode == CacheMode::Default && !package_interfaces.is_empty() {
        shared_cache.enforce_v3_quota();
    }
}
