// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Whether a runner and its server are on the same machine.

use sha2::{Digest, Sha256};

/// Names the machine until it restarts: a hash of the ID that Linux makes up
/// for each start. All containers of a machine have the same one, as they share
/// its kernel, and a virtual machine has its own. So it tells apart just what
/// matters: where a job would be if it broke out of its container. Nothing on
/// other systems, where no server runs.
#[must_use]
pub fn this_machine() -> Option<String> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let hash = Sha256::digest(format!("slath machine\n{}", id.trim()));
    Some(hash.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn a_machine_has_one_name() {
        let name = super::this_machine().unwrap();
        assert_eq!(name.len(), 64);
        assert_eq!(super::this_machine(), Some(name));
    }
}
