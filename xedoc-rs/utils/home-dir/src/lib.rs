use dirs::home_dir;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;
use xkodr_utils_absolute_path::AbsolutePathBuf;

/// Marker recording that this home was migrated from the legacy Xedoc home.
pub const LEGACY_HOME_MIGRATION_MARKER: &str = ".xkodr-home-migrated-from-xedoc";
const PENDING_HOME_MIGRATION_MARKER: &str = ".xkodr-home-migration-pending";

/// Returns the path to the Xkodr configuration directory, which can be
/// specified by `XKODR_HOME` or the legacy `XEDOC_HOME` environment variable.
/// If neither is set, renames an existing `~/.xedoc` directory to `~/.xkodr`
/// and defaults to `~/.xkodr`.
///
/// - If either environment variable is set, the value must exist and be a
///   directory. The value will be canonicalized and this function will Err
///   otherwise.
/// - If neither variable is set, this function does not verify that the
///   directory exists.
pub fn find_xedoc_home() -> std::io::Result<AbsolutePathBuf> {
    let xkodr_home_env = std::env::var("XKODR_HOME")
        .ok()
        .filter(|val| !val.is_empty());
    let xedoc_home_env = std::env::var("XEDOC_HOME")
        .ok()
        .filter(|val| !val.is_empty());
    find_xedoc_home_from_env(xkodr_home_env.as_deref().or(xedoc_home_env.as_deref()))
}

fn find_xedoc_home_from_env(xedoc_home_env: Option<&str>) -> std::io::Result<AbsolutePathBuf> {
    // Honor the home environment variables when set to allow users
    // (and tests) to override the default location.
    match xedoc_home_env {
        Some(val) => {
            let path = PathBuf::from(val);
            let metadata = std::fs::metadata(&path).map_err(|err| match err.kind() {
                std::io::ErrorKind::NotFound => std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!(
                        "XKODR_HOME or XEDOC_HOME points to {val:?}, but that path does not exist"
                    ),
                ),
                _ => std::io::Error::new(
                    err.kind(),
                    format!("failed to read XKODR_HOME or XEDOC_HOME {val:?}: {err}"),
                ),
            })?;

            if !metadata.is_dir() {
                Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "XKODR_HOME or XEDOC_HOME points to {val:?}, but that path is not a directory"
                    ),
                ))
            } else {
                let canonical = path.canonicalize().map_err(|err| {
                    std::io::Error::new(
                        err.kind(),
                        format!("failed to canonicalize XKODR_HOME or XEDOC_HOME {val:?}: {err}"),
                    )
                })?;
                AbsolutePathBuf::from_absolute_path(canonical)
            }
        }
        None => {
            let home = home_dir().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "Could not find home directory",
                )
            })?;
            let legacy = home.join(".xedoc");
            let current = home.join(".xkodr");
            if legacy.is_dir() {
                let marker = legacy.join(PENDING_HOME_MIGRATION_MARKER);
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&marker)
                {
                    Ok(file) => file.sync_all()?,
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                        if !std::fs::metadata(&marker)?.is_file() {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidInput,
                                format!("{} is not a regular file", marker.display()),
                            ));
                        }
                    }
                    Err(err) => return Err(err),
                }

                let backup = match std::fs::symlink_metadata(&current) {
                    Ok(_) => {
                        let timestamp = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_nanos();
                        let mut suffix = 0_u64;
                        let backup = loop {
                            let candidate = home.join(format!(
                                ".xkodr.backup-{timestamp}-{}-{suffix}",
                                std::process::id()
                            ));
                            match std::fs::symlink_metadata(&candidate) {
                                Ok(_) => suffix += 1,
                                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                                    break candidate;
                                }
                                Err(err) => return Err(err),
                            }
                        };
                        std::fs::rename(&current, &backup)?;
                        Some(backup)
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                    Err(err) => return Err(err),
                };

                match std::fs::rename(&legacy, &current) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound && current.is_dir() => {
                        // Another Xkodr process completed the same migration.
                    }
                    Err(err) => {
                        if let Some(backup) = backup {
                            let restore_status = match std::fs::symlink_metadata(&current) {
                                Err(current_err)
                                    if current_err.kind() == std::io::ErrorKind::NotFound =>
                                {
                                    match std::fs::rename(&backup, &current) {
                                        Ok(()) => {
                                            "the previous Xkodr home was restored".to_string()
                                        }
                                        Err(restore_err) => format!(
                                            "the previous Xkodr home remains backed up at {} because restoring it failed: {restore_err}",
                                            backup.display()
                                        ),
                                    }
                                }
                                _ => format!(
                                    "the previous Xkodr home remains backed up at {}",
                                    backup.display()
                                ),
                            };
                            return Err(std::io::Error::new(
                                err.kind(),
                                format!(
                                    "failed to migrate {} to {}: {err}; {restore_status}",
                                    legacy.display(),
                                    current.display()
                                ),
                            ));
                        }
                        return Err(err);
                    }
                }
            }
            AbsolutePathBuf::from_absolute_path(current)
        }
    }
}

/// Returns the former `~/.xedoc` path when `xkodr_home` was migrated.
pub fn legacy_home_for_migrated_xkodr(xkodr_home: &std::path::Path) -> Option<PathBuf> {
    if xkodr_home.file_name()?.to_str()? != ".xkodr"
        || (!xedoc_home_migration_marker(xkodr_home).is_file()
            && !pending_home_migration_marker(xkodr_home).is_file())
    {
        return None;
    }

    Some(xkodr_home.parent()?.join(".xedoc"))
}

/// Returns the former `~/.xedoc` path when rollout paths still need rebasing.
pub fn legacy_home_migration_pending(xkodr_home: &std::path::Path) -> Option<PathBuf> {
    if xkodr_home.file_name()?.to_str()? != ".xkodr"
        || !pending_home_migration_marker(xkodr_home).is_file()
    {
        return None;
    }

    Some(xkodr_home.parent()?.join(".xedoc"))
}

/// Rebase a path that resolves through the legacy home to its renamed location.
///
/// The path may use a symlink alias that became dangling when the legacy home
/// was renamed. `None` means the path did not resolve through `old_home`.
pub fn rebase_home_migration_path(
    path: &Path,
    old_home: &Path,
    new_home: &Path,
) -> Option<PathBuf> {
    if old_home == new_home || !path.is_absolute() {
        return None;
    }

    let mut roots = vec![(old_home.to_path_buf(), new_home.to_path_buf())];
    if let Ok(canonical_new_home) = new_home.canonicalize()
        && let Some(parent) = canonical_new_home.parent()
    {
        let canonical_old_home = parent.join(".xedoc");
        if !roots
            .iter()
            .any(|(old_root, _)| old_root == &canonical_old_home)
        {
            roots.push((canonical_old_home, canonical_new_home));
        }
    }

    rebase_path_through_symlinks(path, &roots, 0, false)
}

fn rebase_path_through_symlinks(
    path: &Path,
    roots: &[(PathBuf, PathBuf)],
    symlink_depth: usize,
    rebased: bool,
) -> Option<PathBuf> {
    if symlink_depth >= 40 {
        return None;
    }

    let components = path.components().collect::<Vec<_>>();
    let mut resolved = PathBuf::new();
    for (index, component) in components.iter().enumerate() {
        match component {
            Component::Prefix(_) | Component::RootDir => {
                resolved.push(component.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(segment) => {
                let candidate = resolved.join(segment);
                for (old_root, new_root) in roots {
                    if let Ok(relative_path) = candidate.strip_prefix(old_root) {
                        let mut rebased_path = new_root.join(relative_path);
                        for remaining_component in components.iter().skip(index + 1) {
                            rebased_path.push(remaining_component.as_os_str());
                        }
                        return rebase_path_through_symlinks(
                            &rebased_path,
                            roots,
                            symlink_depth,
                            true,
                        );
                    }
                }

                if std::fs::symlink_metadata(&candidate)
                    .is_ok_and(|metadata| metadata.file_type().is_symlink())
                {
                    let target = std::fs::read_link(&candidate).ok()?;
                    let mut expanded_path = if target.is_absolute() {
                        target
                    } else {
                        resolved.join(target)
                    };
                    for remaining_component in components.iter().skip(index + 1) {
                        expanded_path.push(remaining_component.as_os_str());
                    }
                    return rebase_path_through_symlinks(
                        &expanded_path,
                        roots,
                        symlink_depth + 1,
                        rebased,
                    );
                }

                resolved = candidate;
            }
        }
    }

    rebased.then_some(resolved)
}

/// Replaces the pending marker with the persistent migration marker.
pub fn complete_xkodr_home_migration(xkodr_home: &std::path::Path) -> std::io::Result<()> {
    match std::fs::rename(
        pending_home_migration_marker(xkodr_home),
        xedoc_home_migration_marker(xkodr_home),
    ) {
        Ok(()) => Ok(()),
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::NotFound
            ) && xedoc_home_migration_marker(xkodr_home).is_file() =>
        {
            match std::fs::remove_file(pending_home_migration_marker(xkodr_home)) {
                Ok(()) => Ok(()),
                Err(remove_err) if remove_err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(remove_err) => Err(remove_err),
            }
        }
        Err(err) => Err(err),
    }
}

fn xedoc_home_migration_marker(xkodr_home: &std::path::Path) -> PathBuf {
    xkodr_home.join(LEGACY_HOME_MIGRATION_MARKER)
}

fn pending_home_migration_marker(xkodr_home: &std::path::Path) -> PathBuf {
    xkodr_home.join(PENDING_HOME_MIGRATION_MARKER)
}
