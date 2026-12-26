//! Open one external descriptor without following replacements of its resolved path.
use super::{Failure, invalid};
use cap_std::{
    ambient_authority,
    fs::{Dir, File, OpenOptions},
};
use std::{
    io::Read,
    path::{Component, Path, PathBuf},
};

const LIMIT: u64 = 64 * 1024;

pub(super) fn read(input: &Path, checkout: &Path) -> Result<Vec<u8>, Failure> {
    let path = resolve(input, checkout)?;
    let mut bytes = Vec::new();
    open_resolved(&path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid());
    }
    Ok(bytes)
}

fn resolve(input: &Path, checkout: &Path) -> Result<PathBuf, Failure> {
    if !input.symlink_metadata().is_ok_and(|entry| entry.is_file()) {
        return Err(invalid());
    }
    let resolved = input.canonicalize().map_err(|_| invalid())?;
    if resolved.starts_with(checkout) {
        return Err(invalid());
    }
    // Check the supplied path as well as the resolved destination. A checkout path
    // can appear to end outside the checkout when a directory link points out.
    let absolute = std::path::absolute(input).map_err(|_| invalid())?;
    let mut lexical = PathBuf::new();
    for component in absolute.components() {
        if component == Component::ParentDir {
            lexical.pop();
        } else {
            lexical.push(component);
        }
    }
    for parent in lexical.ancestors().skip(1) {
        if parent
            .canonicalize()
            .map_err(|_| invalid())?
            .starts_with(checkout)
        {
            return Err(invalid());
        }
    }
    Ok(resolved)
}

fn open_resolved(path: &Path) -> Result<File, Failure> {
    let parent = path.parent().ok_or_else(invalid)?;
    let name = path.file_name().ok_or_else(invalid)?;
    let anchor = parent.ancestors().last().ok_or_else(invalid)?;
    let relative = parent.strip_prefix(anchor).map_err(|_| invalid())?;
    let mut directory =
        Dir::open_ambient_dir(anchor, ambient_authority()).map_err(|_| invalid())?;

    // Open one component at a time from the held directory. Applying no-follow
    // only to the descriptor leaves a parent symlink replacement unchecked.
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(invalid());
        };
        let file = directory
            .open_with(name, &options(true))
            .map_err(|_| invalid())?;
        if !file
            .metadata()
            .is_ok_and(|entry| entry.is_dir() && plain(&entry))
        {
            return Err(invalid());
        }
        directory = Dir::from_std_file(file.into_std());
    }
    let file = directory
        .open_with(name, &options(false))
        .map_err(|_| invalid())?;
    if !file
        .metadata()
        .is_ok_and(|entry| entry.is_file() && plain(&entry))
    {
        return Err(invalid());
    }
    Ok(file)
}

#[cfg(unix)]
fn options(directory: bool) -> OpenOptions {
    use cap_std::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
    options.read(true).custom_flags(if directory {
        flags | libc::O_DIRECTORY
    } else {
        flags
    });
    options
}

#[cfg(windows)]
fn options(_directory: bool) -> OpenOptions {
    use cap_std::fs::OpenOptionsExt;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS);
    options
}

#[cfg(unix)]
fn plain(entry: &cap_std::fs::Metadata) -> bool {
    !entry.is_symlink()
}

#[cfg(windows)]
fn plain(entry: &cap_std::fs::Metadata) -> bool {
    use cap_std::fs::MetadataExt;
    const REPARSE_POINT: u32 = 0x400;
    entry.file_attributes() & REPARSE_POINT == 0
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn rejects_checkout_paths_even_when_they_resolve_outside()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let checkout = root.join("checkout");
        let operator = root.join("operator");
        fs::create_dir(&checkout)?;
        fs::create_dir(&operator)?;
        fs::write(operator.join("target.json"), b"external")?;
        fs::write(checkout.join("target.json"), b"candidate")?;
        symlink(&operator, checkout.join("external"))?;
        symlink(&checkout, root.join("alias"))?;
        symlink(operator.join("target.json"), root.join("target-link"))?;

        assert_eq!(
            read(&checkout.join("../operator/target.json"), &checkout)
                .map_err(|_| "external target was rejected")?,
            b"external"
        );
        for target in [
            checkout.join("target.json"),
            checkout.join("external/target.json"),
            root.join("alias/target.json"),
            root.join("alias/external/target.json"),
            root.join("target-link"),
        ] {
            assert!(read(&target, &checkout).is_err(), "{}", target.display());
        }
        Ok(())
    }

    #[test]
    fn rejects_replacing_the_validated_leaf_or_parent_with_a_link()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let checkout = root.join("checkout");
        let operator = root.join("operator");
        fs::create_dir(&checkout)?;
        fs::create_dir(&operator)?;
        let candidate = checkout.join("target.json");
        let target = operator.join("target.json");
        fs::write(&candidate, b"candidate")?;
        fs::write(&target, b"external")?;
        let resolved = resolve(&target, &checkout).map_err(|_| "expected valid target")?;

        fs::rename(&target, operator.join("retained.json"))?;
        symlink(&candidate, &target)?;
        assert!(open_resolved(&resolved).is_err());

        fs::rename(&operator, root.join("retained"))?;
        symlink(&checkout, &operator)?;
        assert!(open_resolved(&resolved).is_err());
        Ok(())
    }
}
