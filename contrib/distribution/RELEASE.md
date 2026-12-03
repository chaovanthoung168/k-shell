K Shell 0.1.9 makes newly installed CLI tools work immediately without reopening
K Shell:

- Resolves global npm / pnpm / bun / `.npmrc` CLI `.cmd` shims and native binaries natively (without invoking `cmd.exe`), including KPM-managed Node tools and `.\` / quoted `"node"` / extensionless targets.
- Refreshes interactive `PATH` from the Windows Registry (`HKLM` and `HKCU`) at startup, before each command, and after each command, expanding registry-defined environment variables (such as `PNPM_HOME` or `BUN_INSTALL`) and updating completion/highlighting immediately.

It also includes everything from v0.1.8 and v0.1.7: the monochrome lightning K / Shell terminal logo (`kshell`), the native `kreq` HTTP client, and K Shell Package Manager (`kpm`) built directly into the downloadable Windows executable. After upgrading, exit any running K Shell session and launch K Shell again. Try:

```text
kshell
kreq --help
kpm list
kpm install
```

KPM manages Node.js, Python, Go, Rust, PHP, Git, and Java (Temurin JDK 17+), with
provider-specific limits explained by `kpm --help`. `kreq` supports HTTP requests,
headers, JSON formatting, response views, and downloads without wrapping curl.

Packaging now checks that both commands and the KPM catalog work in the release
binary and in private installations before publication. The bootstrap installer
also prints the installed version so older downloads can be identified.

Install K Shell on Windows 10/11 x64 from PowerShell:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -Command "irm https://raw.githubusercontent.com/chaovanthoung168/k-shell/main/install.ps1 | iex"
```

Restart your terminal app, then run `kshell`, or select the **K Shell** Windows Terminal profile.

The installer verifies the ZIP's SHA256 checksum, installs for your account, adds the installation folder to your user PATH, and registers a Windows Terminal profile. Administrator access, Rust, WSL, and new fonts are not required. The execution-policy option applies only to the installer process.

For a portable session, download the ZIP and matching `.sha256`, compare with `Get-FileHash`, extract the entire archive, and run `kshell.exe`. To install manually, run the included `Install.ps1 -PathScope User` from PowerShell.

This is an unsigned early Windows x64 release. K Shell supports single commands, native Windows applications, history, completion, themes, and Linux-style utilities. Pipes, shell redirection, variable expansion, and full scripting are still under development. External developer tools are installed separately.
