#![cfg(windows)]

use std::{
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use kshell::platform::npm::{PackageLauncher, PackageTool, ShimLauncher};

mod common;
use common::TempDir;

fn installation(parent: &Path, name: &str) -> PathBuf {
    let root = parent.join(name);
    fs::create_dir_all(root.join("node_modules/npm/bin")).unwrap();
    fs::write(root.join("node.exe"), b"native stand-in, not executed").unwrap();
    for tool in ["npm", "npx"] {
        fs::write(
            root.join(format!("node_modules/npm/bin/{tool}-cli.js")),
            b"fixture",
        )
        .unwrap();
        fs::write(root.join(format!("{tool}.cmd")), b"exit /b 99\r\n").unwrap();
    }
    root
}

#[test]
fn only_bare_package_tool_names_use_the_adapter() {
    assert_eq!(PackageTool::parse("NPM"), Some(PackageTool::Npm));
    assert_eq!(PackageTool::parse("npx"), Some(PackageTool::Npx));
    for name in [
        "npm.cmd",
        "npm.ps1",
        "npm.exe",
        "./npm",
        r".\npm",
        r"C:\nodejs\npm",
        "not-npm",
    ] {
        assert_eq!(PackageTool::parse(name), None, "{name}");
    }
}

#[test]
fn discovery_respects_directory_order_and_requires_each_tools_cli() {
    let temp = TempDir::new();
    let first = installation(temp.path(), "Node first");
    let second = installation(temp.path(), "Node second");
    let directories = [first.clone(), second.clone()];
    let launcher = PackageLauncher::find_in(PackageTool::Npm, &directories, None).unwrap();
    let command = launcher.command(&[], temp.path()).unwrap();
    assert_eq!(command.get_program(), first.join("node.exe"));
    assert_eq!(
        Path::new(command.get_args().next().unwrap()),
        first.join("node_modules/npm/bin/npm-cli.js")
    );
    fs::remove_file(first.join("node_modules/npm/bin/npx-cli.js")).unwrap();
    let launcher = PackageLauncher::find_in(PackageTool::Npx, &directories, None).unwrap();
    assert_eq!(
        launcher.command(&[], temp.path()).unwrap().get_program(),
        second.join("node.exe")
    );
    fs::remove_file(first.join("node_modules/npm/bin/npm-cli.js")).unwrap();
    assert!(PackageLauncher::find_in(PackageTool::Npm, &[first], None).is_none());
}

#[test]
fn global_npm_layout_uses_native_node_fallback_and_prefers_adjacent_node() {
    let temp = TempDir::new();
    let root = installation(temp.path(), "global npm ឯក");
    let fallback = temp.path().join("fallback node.exe");
    fs::write(&fallback, b"not executed").unwrap();
    let launcher = PackageLauncher::find_in(
        PackageTool::Npm,
        std::slice::from_ref(&root),
        Some(&fallback),
    )
    .unwrap();
    assert_eq!(
        launcher.command(&[], temp.path()).unwrap().get_program(),
        root.join("node.exe")
    );
    fs::remove_file(root.join("node.exe")).unwrap();
    assert!(
        PackageLauncher::find_in(PackageTool::Npm, std::slice::from_ref(&root), None).is_none()
    );
    let launcher = PackageLauncher::find_in(
        PackageTool::Npm,
        std::slice::from_ref(&root),
        Some(&fallback),
    )
    .unwrap();
    assert_eq!(
        launcher.command(&[], temp.path()).unwrap().get_program(),
        fallback
    );
    let batch = temp.path().join("node.cmd");
    fs::write(&batch, b"not executed").unwrap();
    assert!(PackageLauncher::find_in(PackageTool::Npm, &[root], Some(&batch)).is_none());
}

#[test]
fn launcher_preserves_native_arguments_cwd_and_limits_path_changes_to_the_child() {
    let temp = TempDir::new();
    let root = installation(temp.path(), "Node tools ឯក & spaces");
    let launcher =
        PackageLauncher::find_in(PackageTool::Npm, std::slice::from_ref(&root), None).unwrap();
    let args: Vec<OsString> = [
        "run",
        "dev",
        "--",
        "a b",
        "",
        "a&b",
        "\"quotes\"",
        r"D:\my project\",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    let original_path = std::env::var_os("PATH");
    let command = launcher.command(&args, temp.path()).unwrap();
    let cli = root.join("node_modules/npm/bin/npm-cli.js");
    let mut received = command.get_args();
    assert_eq!(Path::new(received.next().unwrap()), cli);
    let expected: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
    assert_eq!(received.collect::<Vec<_>>(), expected);
    assert_eq!(command.get_current_dir(), Some(temp.path()));
    let changes: Vec<_> = command.get_envs().collect();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].0, "PATH");
    assert_eq!(
        std::env::split_paths(changes[0].1.unwrap()).next(),
        Some(root)
    );
    assert_eq!(std::env::var_os("PATH"), original_path);
}

#[test]
fn shell_dispatches_both_tools_through_native_node_and_rejects_explicit_wrappers() {
    let temp = TempDir::new();
    let root = installation(temp.path(), "Node CLI fixture");
    // The native Rust test harness accepts a nonmatching CLI-path test filter
    // and --list, so the wrapper's exit 99 can never masquerade as success.
    fs::copy(std::env::current_exe().unwrap(), root.join("node.exe")).unwrap();
    for tool in ["npm", "npx"] {
        let output = Command::new(env!("CARGO_BIN_EXE_kshell"))
            .args(["-c", &format!("{tool} --list")])
            .env("PATH", &root)
            .env("PATHEXT", ".CMD;.EXE")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("0 tests"));
        for suffix in ["cmd", "ps1"] {
            let output = Command::new(env!("CARGO_BIN_EXE_kshell"))
                .args(["-c", &format!("{tool}.{suffix} --version")])
                .env("PATH", &root)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(126));
        }
    }
}

#[test]
fn native_npm_executable_still_wins_before_the_adapter() {
    let temp = TempDir::new();
    let root = installation(temp.path(), "Node");
    fs::copy(env!("CARGO_BIN_EXE_kshell"), root.join("npm.exe")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_kshell"))
        .args(["-c", "npm -c 'echo native executable'"])
        .env("PATH", root)
        .env("PATHEXT", ".CMD;.EXE")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"native executable\n");
}

#[test]
fn installed_npm_runs_a_fixture_package_script_with_arguments_cwd_and_exit_status() {
    let temp = TempDir::new();
    let Ok(launcher) = PackageLauncher::find(PackageTool::Npm, temp.path()) else {
        eprintln!("Node.js/npm not installed; skipping offline npm integration test");
        return;
    };
    let node = launcher
        .command(&[], temp.path())
        .unwrap()
        .get_program()
        .to_owned();
    assert!(
        kshell::interactive::completion::native_commands(temp.path())
            .iter()
            .any(|name| name == "npm")
    );
    fs::write(temp.path().join("package.json"), r#"{"name":"kshell-offline-probe","version":"1.0.0","private":true,"scripts":{"probe":"node probe.cjs"}}"#).unwrap();
    fs::write(
        temp.path().join("probe.cjs"),
        r#"
        require('node:fs').writeFileSync('probe-cwd.txt', process.cwd());
        console.log('ARGS=' + JSON.stringify(process.argv.slice(2)));
        if (process.argv[2] === '--fail') process.exit(37);
    "#,
    )
    .unwrap();
    let userconfig = temp.path().join("user.npmrc");
    let globalconfig = temp.path().join("global.npmrc");
    fs::write(&userconfig, b"").unwrap();
    fs::write(&globalconfig, b"").unwrap();
    let shell = |input: &str| {
        Command::new(env!("CARGO_BIN_EXE_kshell"))
            .args(["-c", input])
            .current_dir(temp.path())
            .env("PATH", Path::new(&node).parent().unwrap())
            .env("PATHEXT", ".CMD;.EXE")
            .env("npm_config_cache", temp.path().join("cache"))
            .env("npm_config_userconfig", &userconfig)
            .env("npm_config_globalconfig", &globalconfig)
            .env("npm_config_update_notifier", "false")
            .env("npm_config_offline", "true")
            .output()
            .unwrap()
    };
    let output = shell("npm run probe -- 'hello world' 'ឯក'");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("ARGS=[\"hello world\",\"ឯក\"]"));
    let cwd = fs::read_to_string(temp.path().join("probe-cwd.txt")).unwrap();
    assert_eq!(
        Path::new(&cwd).canonicalize().unwrap(),
        temp.path().canonicalize().unwrap()
    );
    assert_eq!(shell("npm run probe -- --fail").status.code(), Some(37));
    for command in ["npm --version", "npx --version"] {
        if command.starts_with("npx")
            && PackageLauncher::find(PackageTool::Npx, temp.path()).is_err()
        {
            continue;
        }
        let output = shell(command);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .trim()
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.')
        );
    }
}

#[test]
fn npm_global_native_shim_dispatches_directly_and_rejects_explicit_cmd() {
    let temp = TempDir::new();
    let npm_dir = temp.path().join("appdata/npm");
    let target = npm_dir.join("node_modules/@opencode/cli/bin/opencode.exe");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_kshell"), &target).unwrap();
    fs::write(
        npm_dir.join("opencode.cmd"),
        "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\"%dp0%\\node_modules\\@opencode\\cli\\bin\\opencode.exe\"   %*\r\n",
    )
    .unwrap();

    // Discovered via APPDATA/npm even when APPDATA/npm is not on PATH.
    let output = Command::new(env!("CARGO_BIN_EXE_kshell"))
        .args(["-c", "opencode -c 'echo opencode shim ok'"])
        .env("APPDATA", temp.path().join("appdata"))
        .env("PATH", temp.path())
        .env("PATHEXT", ".CMD;.EXE")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"opencode shim ok\n");

    // Explicit .cmd invocation stays rejected per policy.
    let explicit = Command::new(env!("CARGO_BIN_EXE_kshell"))
        .args(["-c", "opencode.cmd --version"])
        .env("APPDATA", temp.path().join("appdata"))
        .env("PATH", &npm_dir)
        .output()
        .unwrap();
    assert_eq!(explicit.status.code(), Some(126));

    // Native executable on PATH takes precedence over the .cmd shim.
    let path_dir = temp.path().join("native-bin");
    fs::create_dir_all(&path_dir).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_kshell"), path_dir.join("opencode.exe")).unwrap();
    let native = Command::new(env!("CARGO_BIN_EXE_kshell"))
        .args(["-c", "opencode -c 'echo native path wins'"])
        .env("APPDATA", temp.path().join("appdata"))
        .env(
            "PATH",
            format!("{};{}", path_dir.display(), npm_dir.display()),
        )
        .env("PATHEXT", ".CMD;.EXE")
        .output()
        .unwrap();
    assert!(native.status.success());
    assert_eq!(native.stdout, b"native path wins\n");
}

#[test]
fn npm_global_node_script_shims_resolve_safely_and_reject_arbitrary_cmd_files() {
    let temp = TempDir::new();
    let npm_dir = temp.path().join("npm");
    let node_dir = temp.path().join("nodejs");
    fs::create_dir_all(&npm_dir).unwrap();
    fs::create_dir_all(&node_dir).unwrap();
    let fallback_node = node_dir.join("node.exe");
    fs::write(&fallback_node, b"not executed").unwrap();

    // Modern cmd-shim Node.js wrapper (like authgate.cmd).
    let js_script = npm_dir.join("node_modules/authgate-cli/bin/authgate.js");
    fs::create_dir_all(js_script.parent().unwrap()).unwrap();
    fs::write(&js_script, b"console.log('ok');").unwrap();
    fs::write(
        npm_dir.join("authgate.cmd"),
        "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\authgate-cli\\bin\\authgate.js\" %*\r\n",
    )
    .unwrap();
    let launcher = ShimLauncher::find_in(
        "authgate",
        std::slice::from_ref(&npm_dir),
        Some(&fallback_node),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        launcher,
        ShimLauncher::NodeScript {
            node: fallback_node.clone(),
            script: js_script.clone(),
        }
    );
    let command = launcher
        .command(&[OsString::from("--version")], temp.path())
        .unwrap();
    assert_eq!(command.get_program(), fallback_node);
    let args: Vec<&OsStr> = command.get_args().collect();
    assert_eq!(args.len(), 2);
    assert_eq!(Path::new(args[0]), js_script);
    assert_eq!(args[1], OsStr::new("--version"));

    // Legacy %~dp0 template with inline node.exe and .mjs script.
    let mjs_script = npm_dir.join("node_modules/legacy-cli/bin/cli.mjs");
    fs::create_dir_all(mjs_script.parent().unwrap()).unwrap();
    fs::write(&mjs_script, b"console.log('legacy');").unwrap();
    fs::write(
        npm_dir.join("legacy.cmd"),
        "@IF EXIST \"%~dp0\\node.exe\" (\r\n  \"%~dp0\\node.exe\"  \"%~dp0\\node_modules\\legacy-cli\\bin\\cli.mjs\" %*\r\n) ELSE (\r\n  node  \"%~dp0\\node_modules\\legacy-cli\\bin\\cli.mjs\" %*\r\n)\r\n",
    )
    .unwrap();
    assert_eq!(
        ShimLauncher::find_in(
            "legacy",
            std::slice::from_ref(&npm_dir),
            Some(&fallback_node)
        )
        .unwrap(),
        Some(ShimLauncher::NodeScript {
            node: fallback_node.clone(),
            script: mjs_script,
        })
    );

    // Unsafe or non-shim .cmd files must never be resolved or executed.
    let outside = temp.path().join("outside.exe");
    fs::write(&outside, b"never").unwrap();
    fs::write(npm_dir.join("plain.cmd"), "@echo off\r\necho hello\r\n").unwrap();
    fs::write(
        npm_dir.join("escape.cmd"),
        "@SET dp0=%~dp0\r\n\"%dp0%\\..\\outside.exe\" %*\r\n",
    )
    .unwrap();
    fs::write(
        npm_dir.join("absolute.cmd"),
        format!("@SET dp0=%~dp0\r\n\"{}\" %*\r\n", outside.display()),
    )
    .unwrap();
    for bad in ["plain", "escape", "absolute"] {
        assert_eq!(
            ShimLauncher::find_in(bad, std::slice::from_ref(&npm_dir), Some(&fallback_node))
                .unwrap(),
            None,
            "{bad}"
        );
        let output = Command::new(env!("CARGO_BIN_EXE_kshell"))
            .args(["-c", bad])
            .env("PATH", &npm_dir)
            .env("PATHEXT", ".CMD;.EXE")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(127), "{bad}");
    }
}

#[test]
fn npm_extensionless_and_unquoted_shims_plus_prefix_pnpm_bun_and_direct_exe_work() {
    let temp = TempDir::new();
    let npm_prefix = temp.path().join("custom-npm");
    let pnpm_home = temp.path().join("pnpm-home");
    let bun_bin = temp.path().join("bun-home/bin");
    let node_dir = temp.path().join("nodejs");
    fs::create_dir_all(&npm_prefix).unwrap();
    fs::create_dir_all(&pnpm_home).unwrap();
    fs::create_dir_all(&bun_bin).unwrap();
    fs::create_dir_all(&node_dir).unwrap();
    let fallback_node = node_dir.join("node.exe");
    fs::write(&fallback_node, b"not executed").unwrap();

    // Extensionless Node CLI entrypoint (package.json bin without .js suffix).
    let extensionless = npm_prefix.join("node_modules/mycli/bin/mycli");
    fs::create_dir_all(extensionless.parent().unwrap()).unwrap();
    fs::write(&extensionless, b"#!/usr/bin/env node\nconsole.log('ok');").unwrap();
    fs::write(
        npm_prefix.join("mycli.cmd"),
        "@ECHO off\r\nSET dp0=%~dp0\r\nSET \"_prog=node\"\r\n\"%_prog%\"  \"%dp0%\\node_modules\\mycli\\bin\\mycli\" %*\r\n",
    )
    .unwrap();
    assert_eq!(
        ShimLauncher::find_in(
            "mycli",
            std::slice::from_ref(&npm_prefix),
            Some(&fallback_node)
        )
        .unwrap(),
        Some(ShimLauncher::NodeScript {
            node: fallback_node.clone(),
            script: extensionless.clone(),
        })
    );

    // Unquoted %~dp0 script path.
    let unquoted = npm_prefix.join("node_modules/unquoted-cli/bin/cli.cjs");
    fs::create_dir_all(unquoted.parent().unwrap()).unwrap();
    fs::write(&unquoted, b"console.log('unquoted');").unwrap();
    fs::write(
        npm_prefix.join("unquoted.cmd"),
        "@node %~dp0\\node_modules\\unquoted-cli\\bin\\cli.cjs %*\r\n",
    )
    .unwrap();
    assert_eq!(
        ShimLauncher::find_in(
            "unquoted",
            std::slice::from_ref(&npm_prefix),
            Some(&fallback_node)
        )
        .unwrap(),
        Some(ShimLauncher::NodeScript {
            node: fallback_node,
            script: unquoted,
        })
    );

    // Extensionless file outside node_modules/global must not be treated as a Node script.
    fs::write(npm_prefix.join("outside-bin"), b"not a script").unwrap();
    fs::write(
        npm_prefix.join("unsafe-extless.cmd"),
        "@SET \"_prog=node\"\r\n\"%_prog%\" \"%dp0%\\outside-bin\" %*\r\n",
    )
    .unwrap();
    assert_eq!(
        ShimLauncher::find_in("unsafe-extless", std::slice::from_ref(&npm_prefix), None).unwrap(),
        None
    );

    // Direct .exe in PNPM_HOME and BUN_INSTALL/bin + custom npm_config_prefix shim via shell.
    fs::copy(
        env!("CARGO_BIN_EXE_kshell"),
        pnpm_home.join("pnpmdirect.exe"),
    )
    .unwrap();
    fs::copy(env!("CARGO_BIN_EXE_kshell"), bun_bin.join("buntool.exe")).unwrap();
    let native_target = npm_prefix.join("node_modules/prefix-cli/bin/prefixcli.exe");
    fs::create_dir_all(native_target.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_kshell"), &native_target).unwrap();
    fs::write(
        npm_prefix.join("prefixcli.cmd"),
        "@ECHO off\r\nSET dp0=%~dp0\r\n\"%dp0%\\node_modules\\prefix-cli\\bin\\prefixcli.exe\" %*\r\n",
    )
    .unwrap();

    for (cmd, expected) in [
        ("prefixcli -c 'echo prefix ok'", b"prefix ok\n".as_slice()),
        ("pnpmdirect -c 'echo pnpm ok'", b"pnpm ok\n".as_slice()),
        ("buntool -c 'echo bun ok'", b"bun ok\n".as_slice()),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_kshell"))
            .args(["-c", cmd])
            .env("PATH", temp.path())
            .env("PATHEXT", ".CMD;.EXE")
            .env("npm_config_prefix", &npm_prefix)
            .env("PNPM_HOME", &pnpm_home)
            .env("BUN_INSTALL", temp.path().join("bun-home"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{cmd}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, expected);
    }
}

#[test]
fn npmrc_prefix_expansion_dot_segments_quoted_node_and_managed_node_precedence_work() {
    let temp = TempDir::new();
    let home = temp.path().join("home");
    let custom_prefix = home.join("npm-global");
    let var_prefix = temp.path().join("var-prefix");
    let managed_node = temp.path().join("managed-node");
    fs::create_dir_all(&custom_prefix).unwrap();
    fs::create_dir_all(&var_prefix).unwrap();
    fs::create_dir_all(&managed_node).unwrap();
    fs::write(managed_node.join("node.exe"), b"not executed").unwrap();

    // 1. pnpm/cmd-shim `.\` segment + quoted `"node"` extensionless script.
    let pnpm_dir = temp.path().join("pnpm");
    let pnpm_script = pnpm_dir.join("global/5/node_modules/pnpmdot/bin/cli");
    fs::create_dir_all(pnpm_script.parent().unwrap()).unwrap();
    fs::write(&pnpm_script, b"console.log('pnpmdot');").unwrap();
    fs::write(
        pnpm_dir.join("pnpmdot.cmd"),
        "@\"node\" \"%~dp0\\.\\global\\5\\node_modules\\pnpmdot\\bin\\cli\" %*\r\n",
    )
    .unwrap();
    assert_eq!(
        ShimLauncher::find_in(
            "pnpmdot",
            std::slice::from_ref(&pnpm_dir),
            Some(&managed_node.join("node.exe")),
        )
        .unwrap(),
        Some(ShimLauncher::NodeScript {
            node: managed_node.join("node.exe"),
            script: pnpm_script,
        })
    );

    // 2. `.npmrc` `prefix=` supports comments, quotes, last-wins, `~/`, and `${VAR}`.
    let npmrc = temp.path().join("custom.npmrc");
    let tilde_target = custom_prefix.join("node_modules/tilde-pkg/bin/tildetool.exe");
    fs::create_dir_all(tilde_target.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_kshell"), &tilde_target).unwrap();
    fs::write(
        custom_prefix.join("tildetool.cmd"),
        "@ECHO off\r\n\"%~dp0\\node_modules\\tilde-pkg\\bin\\tildetool.exe\" %*\r\n",
    )
    .unwrap();
    fs::write(
        &npmrc,
        "# comment\nprefix = \"~/ignored-first\"\nprefix = '~/npm-global'\n",
    )
    .unwrap();
    let tilde_out = Command::new(env!("CARGO_BIN_EXE_kshell"))
        .args(["-c", "tildetool -c 'echo tilde npmrc ok'"])
        .env("USERPROFILE", &home)
        .env("npm_config_userconfig", &npmrc)
        .env_remove("npm_config_prefix")
        .env("PATH", temp.path())
        .env("PATHEXT", ".CMD;.EXE")
        .output()
        .unwrap();
    assert!(
        tilde_out.status.success(),
        "{}",
        String::from_utf8_lossy(&tilde_out.stderr)
    );
    assert_eq!(tilde_out.stdout, b"tilde npmrc ok\n");

    let var_target = var_prefix.join("node_modules/var-pkg/bin/vartool.exe");
    fs::create_dir_all(var_target.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_kshell"), &var_target).unwrap();
    fs::write(
        var_prefix.join("vartool.cmd"),
        "@ECHO off\r\n\"%~dp0\\node_modules\\var-pkg\\bin\\vartool.exe\" %*\r\n",
    )
    .unwrap();
    fs::write(&npmrc, "prefix=${KSHELL_TEST_NPM_PREFIX}\n").unwrap();
    let var_out = Command::new(env!("CARGO_BIN_EXE_kshell"))
        .args(["-c", "vartool -c 'echo var npmrc ok'"])
        .env("KSHELL_TEST_NPM_PREFIX", &var_prefix)
        .env("npm_config_userconfig", &npmrc)
        .env_remove("npm_config_prefix")
        .env("PATH", temp.path())
        .env("PATHEXT", ".CMD;.EXE")
        .output()
        .unwrap();
    assert!(
        var_out.status.success(),
        "{}",
        String::from_utf8_lossy(&var_out.stderr)
    );
    assert_eq!(var_out.stdout, b"var npmrc ok\n");

    // 3. Managed Node directory resolves shims directly when passed as `extra`.
    let managed_script = managed_node.join("node_modules/shared-cli/bin/cli.js");
    fs::create_dir_all(managed_script.parent().unwrap()).unwrap();
    fs::write(&managed_script, b"managed").unwrap();
    fs::write(
        managed_node.join("sharedcli.cmd"),
        "@\"%~dp0\\node.exe\" \"%~dp0\\node_modules\\shared-cli\\bin\\cli.js\" %*\r\n",
    )
    .unwrap();
    let launcher = ShimLauncher::find("sharedcli", temp.path(), Some(&managed_node))
        .unwrap()
        .unwrap();
    assert_eq!(
        launcher,
        ShimLauncher::NodeScript {
            node: managed_node.join("node.exe"),
            script: managed_script,
        }
    );
}
