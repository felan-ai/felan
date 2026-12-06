use crate::{Error, Result, ownership::DaemonOwnership, target};
use std::{io::ErrorKind, os::unix::fs::MetadataExt, path::Path};

pub(super) fn prepare(owner: &DaemonOwnership, directory: &Path) -> Result<()> {
    let path = owner.assert_owns_path(directory)?;
    for (depth, parent) in path.ancestors().enumerate() {
        match parent.symlink_metadata() {
            Ok(_) if depth == 0 => return Ok(()),
            Ok(stat) => {
                let pins = target::pins(parent, Some(owner.target().uid()))?;
                if stat.mode() & 0o022 != 0 {
                    return Err(Error::new(
                        "unsafe_path",
                        "New session directories require a parent that other accounts cannot write to.",
                    ));
                }
                target::check(&pins)?;
                felan_store::prepare_control_directory(owner, &path)?;
                return Ok(());
            }
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
    }
    Err(Error::new(
        "unsafe_path",
        "Session directory has no existing parent.",
    ))
}
