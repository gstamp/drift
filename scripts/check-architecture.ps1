# Enforces the dependency and unsafe rules in architecture.md section 5.1.
# Cheap: text searches plus `cargo metadata` and one `cargo tree` on drift-core.
# Runs under -Quick. All rules run before the script fails, so one run lists
# every violation.
#
# Rule 4 (ui code must not call fs:: write functions) is not enforced yet.
# There is no ui/ module: UI code and fs:: write calls share src/*.rs, and many
# calls come from background closures, so a grep would give false answers until
# the module split is done.
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    $failures = [System.Collections.Generic.List[string]]::new()

    function Get-RepoPath([string]$path) {
        [IO.Path]::GetRelativePath((Get-Location).Path, $path).Replace('\', '/')
    }

    function Format-Count([int]$count, [string]$noun) {
        if ($count -eq 1) { "1 $noun" } else { "$count ${noun}s" }
    }

    # Banned in drift-core: any crate named gpui* or gix*, plus exact windows
    # and windows-sys. windows-core and other windows-* transitives are not
    # named here; they are caught through `windows` and `windows-sys`, which
    # pull them in.
    function Test-BannedCrate([string]$name) {
        $name -match '^(gpui|gix)' -or $name -in @('windows', 'windows-sys')
    }

    # Rule 1: src/model/ is shared pure model code and must not name any gpui
    # crate (gpui, gpui_kit, gpui_component, gpui_pre, ...). No comment skip:
    # a `//` line can hide a `/* */` block, and src/model has no gpui today.
    $modelHits = Get-ChildItem src/model -Recurse -Filter *.rs |
        Select-String -Pattern '\bgpui'
    if ($modelHits) {
        foreach ($hit in $modelHits) {
            $failures.Add("model must not use gpui: $(Get-RepoPath $hit.Path):$($hit.LineNumber)")
        }
    } else {
        Write-Output 'architecture: model is gpui-free'
    }

    # Rule 2a: drift-core's manifest, as cargo resolves it, must not declare a
    # banned crate. Reads the `dependencies` array from cargo metadata, so
    # `package = "..."` renames are seen under their real name. Every kind
    # (normal, build, dev) and every target (cfg(unix), cfg(windows), ...) is
    # checked. Dev and build dependencies are banned too: they compile into
    # drift-core's own tests and build script, so a gpui dev-dependency would
    # pull the platform layer into the pure crate.
    $metaRaw = @(cargo metadata --format-version 1 --no-deps --locked 2>&1 | ForEach-Object { "$_" })
    if ($LASTEXITCODE -ne 0) {
        $failures.Add("cargo metadata failed: $($metaRaw -join ' ')")
    } else {
        $meta = (($metaRaw | Where-Object { $_ -match '^\{' }) -join '') | ConvertFrom-Json
        $core = $meta.packages | Where-Object { $_.name -eq 'drift-core' }
        if (-not $core) {
            $failures.Add('cargo metadata has no drift-core package')
        } else {
            $manifest = Get-RepoPath $core.manifest_path
            $manifestHits = @($core.dependencies | Where-Object { Test-BannedCrate $_.name })
            foreach ($dep in $manifestHits) {
                $kind = if ($dep.kind) { $dep.kind } else { 'normal' }
                $target = if ($dep.target) { " for $($dep.target)" } else { '' }
                $failures.Add("drift-core must not depend on $($dep.name) ($kind$target): $manifest")
            }
            if ($manifestHits.Count -eq 0) {
                Write-Output 'architecture: core manifest has no banned dependency (all kinds and targets)'
            }
        }
    }

    # Rule 2b: nothing in drift-core's normal dependency tree may be banned.
    # This catches transitive crates that the manifest does not name. The
    # output must contain the drift-core root line, so an empty or odd result
    # fails rather than passes. `--target all` includes every target's deps, so
    # a banned crate behind [target.'cfg(unix)'] is seen on a Windows host too.
    $tree = @(cargo tree -p drift-core -e normal --prefix none --locked --target all 2>&1 | ForEach-Object { "$_" })
    if ($LASTEXITCODE -ne 0) {
        $failures.Add("cargo tree -p drift-core failed: $($tree -join ' ')")
    } elseif (-not ($tree | Where-Object { $_ -match '^drift-core v' })) {
        $failures.Add("cargo tree -p drift-core returned no 'drift-core v...' line: $($tree -join ' ')")
    } else {
        $crates = $tree | ForEach-Object { if ($_ -match '^([A-Za-z0-9_-]+) v\d') { $matches[1] } }
        $treeHits = @($crates | Where-Object { Test-BannedCrate $_ } | Select-Object -Unique)
        foreach ($name in $treeHits) {
            $failures.Add("drift-core depends on $name (found by cargo tree -p drift-core)")
        }
        if ($treeHits.Count -eq 0) {
            Write-Output 'architecture: core dependency tree has no banned crate'
        }
    }

    # Rule 3: unsafe belongs only in the platform layer (architecture.md 5.1,
    # rule 3). Files under src/platform/ are that layer: they may hold unsafe
    # with no allowlist entry, and the module must deny
    # clippy::undocumented_unsafe_blocks, so every unsafe block there needs a
    # SAFETY comment. Everything else is covered by the ratchet below. The
    # crate is not split yet, so this list records where unsafe lives outside
    # the platform layer, with a count per file. It is a ratchet and must only shrink:
    # a count above its entry fails, and so does a count below it (lower the
    # number so the ratchet tightens). The fix for new unsafe is to move it into
    # a platform module. Raising an entry needs a reason in review.
    # An entry whose file is missing or has no unsafe fails too: remove it.
    # Scanned: src/, crates/ and build.rs. Skipped: top-level vendor/ and target/.
    # Counts are lines matching \bunsafe\b. Regenerate them from the tree with
    # the same scan rather than by hand. From the repo root, in pwsh:
    #   @(Get-ChildItem src, crates -Recurse -Filter *.rs) + @(Get-Item build.rs) | Select-String '\bunsafe\b' | Group-Object Path | ForEach-Object { "'{0}' = {1}" -f $_.Group[0].RelativePath((Get-Location).Path).Replace('\', '/'), $_.Count } | Sort-Object -CaseSensitive
    $unsafeAllowlist = [ordered]@{
        'src/archives.rs' = 4
        'src/cloud_sync.rs' = 8
        'src/directory_watch.rs' = 4
        'src/fs.rs' = 2
        'src/fs/delete.rs' = 7
        'src/fs/directory.rs' = 5
        'src/fs/drives.rs' = 15
        'src/fs/format.rs' = 2
        'src/fs/listing.rs' = 4
        'src/fs/native_path.rs' = 1
        'src/fs/recycle_bin.rs' = 2
        'src/fs/shell_context_menu.rs' = 45
        'src/fs/shell_ops.rs' = 12
        'src/fs/shell_transfer.rs' = 14
        'src/fs/shortcuts.rs' = 3
        'src/fs/volume.rs' = 10
        'src/instance.rs' = 17
        'src/layout_chrome.rs' = 7
        'src/main.rs' = 7
        'src/panels.rs' = 1
        'src/portable_devices/wpd.rs' = 76
        'src/portable_transfer.rs' = 1
        'src/portable_ui.rs' = 1
        'src/preview.rs' = 1
        'src/setup.rs' = 1
        'src/shell_icons.rs' = 11
        'src/shell_integration.rs' = 22
        'src/shell_previews.rs' = 6
        'src/shell_worker.rs' = 2
        'src/shortcut_links.rs' = 1
        'src/tab_transfer.rs' = 14
        'src/taskbar_progress.rs' = 5
        'src/windows_tab_drag.rs' = 18
        'src/zip_create.rs' = 4
    }
    $beforeUnsafe = $failures.Count
    $scanFiles = @(Get-ChildItem src, crates -Recurse -Filter *.rs) + @(Get-Item build.rs) |
        Where-Object { (Get-RepoPath $_.FullName) -notmatch '^(vendor|target)/' }
    $unsafeGroups = $scanFiles | Select-String -Pattern '\bunsafe\b' |
        Group-Object { Get-RepoPath $_.Path } |
        Where-Object { -not $_.Name.StartsWith('src/platform/') }
    $platformMod = 'src/platform/mod.rs'
    if (-not (Test-Path $platformMod) -or
        -not (Select-String -Path $platformMod -Pattern '^#!\[deny\(clippy::undocumented_unsafe_blocks\)\]' -Quiet)) {
        $failures.Add("$platformMod must contain '#![deny(clippy::undocumented_unsafe_blocks)]' so the platform layer's unsafe blocks need SAFETY comments")
    }
    $unsafeCounts = @{}
    foreach ($group in $unsafeGroups) {
        $unsafeCounts[$group.Name] = $group.Count
        if (-not $unsafeAllowlist.Contains($group.Name)) {
            $failures.Add("unsafe outside the allowlist: $($group.Name):$($group.Group[0].LineNumber) ($(Format-Count $group.Count 'line'); move it to a platform module, or add the file to scripts/check-architecture.ps1 with a reason)")
        }
    }
    foreach ($file in $unsafeAllowlist.Keys) {
        $allowed = $unsafeAllowlist[$file]
        $count = if ($unsafeCounts.ContainsKey($file)) { $unsafeCounts[$file] } else { 0 }
        if ($count -eq 0) {
            $failures.Add("allowlist entry has no unsafe (file missing or count 0), remove it from scripts/check-architecture.ps1: $file")
        } elseif ($count -gt $allowed) {
            $failures.Add("$file has $(Format-Count $count 'unsafe line'), allowed $($allowed): move the new unsafe into a platform module, or raise its entry in scripts/check-architecture.ps1 with a reason in review")
        } elseif ($count -lt $allowed) {
            $failures.Add("$file has $(Format-Count $count 'unsafe line'), allowed $($allowed): lower its entry in scripts/check-architecture.ps1 to $count so the ratchet tightens")
        }
    }
    if ($failures.Count -eq $beforeUnsafe) {
        $total = ($unsafeAllowlist.Values | Measure-Object -Sum).Sum
        Write-Output "architecture: unsafe confined to src/platform and $($unsafeAllowlist.Count) allowlisted files ($total lines at ratchet)"
    }

    if ($failures.Count -gt 0) {
        $failures | ForEach-Object { Write-Output "architecture: FAIL $_" }
        throw "Architecture checks failed ($($failures.Count))."
    }
} finally {
    Pop-Location
}
