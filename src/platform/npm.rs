//! Native Node/npm CLI launching, without interpreting npm.cmd/npm.ps1.
//! npm itself owns package scripts, including their normal Windows script shell.

use std::{
    ffi::{OsStr, OsString},
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
};

use crate::error::ShellError;

const MAX_SHIM_BYTES: u64 = 16 * 1024;

pub fn is_bare_command(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\', ':']) && Path::new(name).extension().is_none()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageTool {
    Npm,
    Npx,
}

impl PackageTool {
    /// Only bare names use the adapter. Explicit paths and scripts keep the
    /// normal executable policy, including rejection of .cmd/.ps1 files.
    pub fn parse(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("npm") {
            Some(Self::Npm)
        } else if name.eq_ignore_ascii_case("npx") {
            Some(Self::Npx)
        } else {
            None
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Npx => "npx",
        }
    }

    fn script(self) -> &'static str {
        match self {
            Self::Npm => "npm-cli.js",
            Self::Npx => "npx-cli.js",
        }
    }
}

#[derive(Debug)]
pub struct PackageLauncher {
    node: PathBuf,
    cli: PathBuf,
}

impl PackageLauncher {
    pub fn find(tool: PackageTool, cwd: &Path) -> Result<Self, ShellError> {
        let (directories, fallback_node) = search_directories(cwd, None);
        Self::find_in(tool, &directories, fallback_node.as_deref()).ok_or_else(|| ShellError::new(
            format!("{}: Node.js and its npm CLI were not found; install Node.js with npm or add its installation directory to PATH", tool.name()), 127,
        ))
    }

    /// Explicit inputs allow deterministic tests without editing process PATH
    /// or running code to discover the installation. PATH roots win in order.
    pub fn find_in(
        tool: PackageTool,
        directories: &[PathBuf],
        fallback_node: Option<&Path>,
    ) -> Option<Self> {
        for directory in directories {
            let cli = directory.join("node_modules/npm/bin").join(tool.script());
            if !cli.is_file() {
                continue;
            }
            let Some(node) = resolve_node(directory, fallback_node) else {
                continue;
            };
            return Some(Self { node, cli });
        }
        None
    }

    pub fn command(&self, args: &[OsString], cwd: &Path) -> Result<Command, ShellError> {
        node_script_command(&self.node, &self.cli, args, cwd)
    }
}

/// Native launcher for npm-generated global `.cmd` shims. The `.cmd` file is
/// read only as metadata for its `%dp0%`/`%~dp0`-relative target and never
/// passed to `cmd.exe`.
#[derive(Debug, PartialEq, Eq)]
pub enum ShimLauncher {
    Native(PathBuf),
    NodeScript { node: PathBuf, script: PathBuf },
}

#[derive(Debug, PartialEq, Eq)]
enum ParsedShim {
    Native(PathBuf),
    NodeScript { root: PathBuf, script: PathBuf },
}

impl ShimLauncher {
    pub fn find(name: &str, cwd: &Path, extra: Option<&Path>) -> Result<Option<Self>, ShellError> {
        if !is_bare_command(name) {
            return Ok(None);
        }
        let (directories, fallback_node) = search_directories(cwd, extra);
        Self::find_in(name, &directories, fallback_node.as_deref())
    }

    pub fn find_in(
        name: &str,
        directories: &[PathBuf],
        fallback_node: Option<&Path>,
    ) -> Result<Option<Self>, ShellError> {
        if !is_bare_command(name) {
            return Ok(None);
        }
        for directory in directories {
            let shim = directory.join(format!("{name}.cmd"));
            if let Some(parsed) = parse_shim_target(&shim) {
                return match parsed {
                    ParsedShim::Native(executable) => Ok(Some(Self::Native(executable))),
                    ParsedShim::NodeScript { root, script } => {
                        let Some(node) = resolve_node(&root, fallback_node) else {
                            return Err(ShellError::new(
                                format!(
                                    "{name}: Node.js was not found for this npm package; install Node.js or add node.exe to PATH"
                                ),
                                127,
                            ));
                        };
                        Ok(Some(Self::NodeScript { node, script }))
                    }
                };
            }
            if !name.eq_ignore_ascii_case("node")
                && let Some(executable) = find_direct_native(directory, name)
            {
                return Ok(Some(Self::Native(executable)));
            }
        }
        Ok(None)
    }

    pub fn parse_shim(shim: &Path, fallback_node: Option<&Path>) -> Option<Self> {
        match parse_shim_target(shim)? {
            ParsedShim::Native(executable) => Some(Self::Native(executable)),
            ParsedShim::NodeScript { root, script } => {
                let node = resolve_node(&root, fallback_node)?;
                Some(Self::NodeScript { node, script })
            }
        }
    }

    pub fn command(&self, args: &[OsString], cwd: &Path) -> Result<Command, ShellError> {
        match self {
            Self::Native(executable) => {
                let mut command = Command::new(executable);
                command.args(args).current_dir(cwd);
                Ok(command)
            }
            Self::NodeScript { node, script } => node_script_command(node, script, args, cwd),
        }
    }
}

pub(crate) fn search_directories(
    cwd: &Path,
    extra: Option<&Path>,
) -> (Vec<PathBuf>, Option<PathBuf>) {
    let mut directories = Vec::new();
    if let Some(directory) = extra {
        push_unique(&mut directories, cwd.join(directory));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            push_unique(&mut directories, cwd.join(directory));
        }
    }
    // node.exe is explicit so discovery does not depend on PATHEXT order.
    let path_node = super::resolve_executable("node.exe", cwd).ok();
    if let Some(directory) = path_node.as_ref().and_then(|node| node.parent()) {
        push_unique(&mut directories, directory.to_path_buf());
    }
    if let Some(prefix) = std::env::var_os("npm_config_prefix").filter(|v| !v.is_empty()) {
        push_unique(&mut directories, cwd.join(prefix));
    }
    if let Some(prefix) = user_npmrc_prefix() {
        push_unique(&mut directories, cwd.join(prefix));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        push_unique(&mut directories, PathBuf::from(appdata).join("npm"));
    }
    if let Some(pnpm_home) = std::env::var_os("PNPM_HOME").filter(|v| !v.is_empty()) {
        push_unique(&mut directories, cwd.join(pnpm_home));
    }
    if let Some(local_appdata) = std::env::var_os("LOCALAPPDATA") {
        let local = PathBuf::from(local_appdata);
        push_unique(&mut directories, local.join("pnpm"));
        push_unique(&mut directories, local.join("Yarn/bin"));
    }
    if let Some(bun_install) = std::env::var_os("BUN_INSTALL").filter(|v| !v.is_empty()) {
        push_unique(&mut directories, cwd.join(bun_install).join("bin"));
    }
    if let Some(home) = super::home_directory() {
        push_unique(&mut directories, PathBuf::from(home).join(".bun/bin"));
    }
    for variable in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(directory) = std::env::var_os(variable) {
            push_unique(&mut directories, PathBuf::from(directory).join("nodejs"));
        }
    }
    let fallback_node = extra
        .map(|directory| directory.join("node.exe"))
        .filter(|node| is_native_exe(node))
        .or(path_node)
        .or_else(|| {
            directories
                .iter()
                .map(|directory| directory.join("node.exe"))
                .find(|node| is_native_exe(node))
        });
    (directories, fallback_node)
}

fn user_npmrc_prefix() -> Option<PathBuf> {
    let npmrc = std::env::var_os("npm_config_userconfig")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| super::home_directory().map(|home| PathBuf::from(home).join(".npmrc")))?;
    let metadata = fs::metadata(&npmrc).ok()?;
    if metadata.len() > MAX_SHIM_BYTES {
        return None;
    }
    let contents = fs::read_to_string(npmrc).ok()?;
    let mut prefix = None;
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(['#', ';']) {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("prefix") {
            let value = value.trim().trim_matches('"').trim_matches('\'').trim();
            if !value.is_empty() {
                prefix = Some(expand_npmrc_prefix(value));
            }
        }
    }
    prefix
}

fn expand_npmrc_prefix(raw: &str) -> PathBuf {
    let mut expanded = OsString::new();
    let mut rest = raw;
    if rest == "~" {
        if let Some(home) = super::home_directory() {
            return PathBuf::from(home);
        }
    } else if let Some(after_tilde) = rest.strip_prefix("~/").or_else(|| rest.strip_prefix("~\\"))
        && let Some(home) = super::home_directory()
    {
        expanded.push(home);
        expanded.push(std::path::MAIN_SEPARATOR_STR);
        rest = after_tilde;
    }
    while let Some(start) = rest.find("${") {
        expanded.push(&rest[..start]);
        let after_brace = &rest[start + 2..];
        if let Some(end) = after_brace.find('}') {
            let name = &after_brace[..end];
            if !name.is_empty()
                && let Some(value) = std::env::var_os(name).filter(|v| !v.is_empty())
            {
                expanded.push(value);
                rest = &after_brace[end + 1..];
                continue;
            }
            expanded.push("${");
            expanded.push(name);
            expanded.push("}");
            rest = &after_brace[end + 1..];
        } else {
            expanded.push(&rest[start..]);
            rest = "";
        }
    }
    expanded.push(rest);
    #[cfg(windows)]
    {
        let text = expanded.to_string_lossy();
        if text.contains('%') {
            return PathBuf::from(super::expand_env_vars(&text, |name| {
                std::env::var_os(name).filter(|v| !v.is_empty())
            }));
        }
    }
    PathBuf::from(expanded)
}

fn find_direct_native(directory: &Path, name: &str) -> Option<PathBuf> {
    let extensions = std::env::var_os("PATHEXT").unwrap_or_else(|| OsString::from(".COM;.EXE"));
    for ext in extensions.to_string_lossy().split(';') {
        if ext.eq_ignore_ascii_case(".exe") || ext.eq_ignore_ascii_case(".com") {
            let candidate = directory.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn push_unique(directories: &mut Vec<PathBuf>, candidate: PathBuf) {
    if !directories.iter().any(|existing| existing == &candidate) {
        directories.push(candidate);
    }
}

fn is_native_exe(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
}

fn resolve_node(directory: &Path, fallback_node: Option<&Path>) -> Option<PathBuf> {
    let adjacent = directory.join("node.exe");
    if is_native_exe(&adjacent) {
        Some(adjacent)
    } else {
        fallback_node
            .filter(|node| is_native_exe(node))
            .map(Path::to_path_buf)
    }
}

fn node_script_command(
    node: &Path,
    script: &Path,
    args: &[OsString],
    cwd: &Path,
) -> Result<Command, ShellError> {
    let directory = node
        .parent()
        .ok_or_else(|| ShellError::new("npm: node.exe has no parent directory", 126))?;
    let inherited: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    let path = std::env::join_paths(std::iter::once(directory.to_path_buf()).chain(inherited))
        .map_err(|error| {
            ShellError::new(format!("npm: cannot prepare Node.js PATH: {error}"), 126)
        })?;
    let mut command = Command::new(node);
    command
        .arg(script)
        .args(args)
        .current_dir(cwd)
        .env("PATH", path);
    Ok(command)
}

fn parse_shim_target(shim: &Path) -> Option<ParsedShim> {
    if !shim
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"))
        || !shim.is_file()
    {
        return None;
    }
    let metadata = fs::metadata(shim).ok()?;
    if metadata.len() > MAX_SHIM_BYTES {
        return None;
    }
    let contents = fs::read_to_string(shim).ok()?;
    let lower = contents.to_ascii_lowercase();
    if !lower.contains("%dp0%") && !lower.contains("%~dp0") {
        return None;
    }
    let invokes_node = lower.contains("node.exe")
        || lower.contains("%_prog%")
        || contents.lines().any(|line| {
            let trimmed = line
                .trim()
                .trim_start_matches('@')
                .trim_start()
                .to_ascii_lowercase();
            trimmed.starts_with("node ")
                || trimmed.starts_with("node\t")
                || trimmed.starts_with("\"node\" ")
                || trimmed.starts_with("\"node\"\t")
        });
    let root = shim.parent()?.to_path_buf();
    let mut native = None;
    let mut script = None;
    for line in contents.lines() {
        let trimmed = line.trim().trim_start_matches('@').trim_start();
        if trimmed.is_empty() || is_control_line(trimmed) {
            continue;
        }
        let Some(mut segments) = quoted_segments(line) else {
            continue;
        };
        segments.extend(
            line.split_whitespace()
                .filter(|token| !token.starts_with('"')),
        );
        for segment in segments {
            let Some(rest) = strip_dp0_prefix(segment) else {
                continue;
            };
            let Some(relative) = safe_relative_path(rest) else {
                continue;
            };
            let ext = relative.extension().and_then(|ext| ext.to_str());
            if ext.is_some_and(|ext| {
                ext.eq_ignore_ascii_case("js")
                    || ext.eq_ignore_ascii_case("cjs")
                    || ext.eq_ignore_ascii_case("mjs")
            }) || (ext.is_none()
                && invokes_node
                && (relative.starts_with("node_modules") || relative.starts_with("global")))
            {
                let candidate = root.join(&relative);
                if candidate.is_file() {
                    script = Some(candidate);
                }
            } else if ext.is_some_and(|ext| {
                ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("com")
            }) {
                let is_node_exe = relative.as_os_str().eq_ignore_ascii_case("node.exe");
                if !is_node_exe {
                    let candidate = root.join(&relative);
                    if candidate.is_file() {
                        native = Some(candidate);
                    }
                }
            }
        }
    }
    if let Some(script) = script {
        Some(ParsedShim::NodeScript { root, script })
    } else {
        native.map(ParsedShim::Native)
    }
}

fn is_control_line(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with(':')
        || lower.starts_with("if ")
        || lower.starts_with("set ")
        || lower.starts_with("goto ")
        || lower.starts_with("call ")
        || lower.starts_with("exit ")
        || lower == "exit"
        || lower.starts_with("echo")
        || lower.starts_with("rem ")
}

fn quoted_segments(line: &str) -> Option<Vec<&str>> {
    let mut parts = line.split('"');
    let _ = parts.next();
    let mut segments = Vec::new();
    while let Some(quoted) = parts.next() {
        parts.next()?;
        segments.push(quoted);
    }
    Some(segments)
}

fn strip_dp0_prefix(segment: &str) -> Option<&str> {
    for prefix in ["%~dp0", "%dp0%"] {
        if segment
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        {
            return Some(segment[prefix.len()..].trim_start_matches(['\\', '/']));
        }
    }
    None
}

fn safe_relative_path(raw: &str) -> Option<PathBuf> {
    if raw.is_empty() || raw.contains([':', '%']) {
        return None;
    }
    let mut relative = PathBuf::new();
    for segment in raw.split(['\\', '/']) {
        if segment == "." {
            continue;
        }
        if segment.is_empty() || segment == ".." {
            return None;
        }
        let mut components = Path::new(segment).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(part)), None) if part == OsStr::new(segment) => {
                relative.push(part);
            }
            _ => return None,
        }
    }
    (!relative.as_os_str().is_empty()).then_some(relative)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_directory_precedes_path_entries_in_search_directories() {
        let cwd = Path::new(".");
        let extra = PathBuf::from(r"C:\kshell-managed-node-probe");
        let (directories, _) = search_directories(cwd, Some(&extra));
        assert_eq!(directories.first(), Some(&extra));
    }
}
