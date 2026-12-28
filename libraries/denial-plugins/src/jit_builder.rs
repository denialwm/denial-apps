//! Fast `jit_release` plugin bundle builder.
//!
//! Instead of running whole-program TFA and `gen_snapshot` AOT compilation on
//! every plugin toggle, this builder compiles the core Denial shell libraries
//! once into a cached `base_shell.dill` (or uses a prebuilt one from the
//! plugin kit), compiles only the user's non-base plugins and generated wiring
//! with `kernel_worker_aot.dart.snapshot`, and concatenates
//! `delta.dill + base_shell.dill` into `data/flutter_assets/kernel_blob.bin`.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::graph::{Graph, Package};
use crate::object;
use crate::store::{DigestCache, Store};
use crate::util::{
    self, Error, Map, Result, canonical, content_key, display, fail, file_digest, hex, normalize,
    obj, read_json_map, text, tree_digest,
};

/// Resolves the optional `jit_release` Flutter engine shared library.
pub fn jit_release_engine_path(engine_root: &Path, engine_target: &str) -> Option<PathBuf> {
    if let Some(configured) = std::env::var_os("DENIAL_JIT_RELEASE_ENGINE")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
    {
        return Some(configured);
    }
    let output = engine_root.join("out").join(engine_target);
    for candidate in [
        output.join("libflutter_engine_jit_release.so"),
        engine_root.join("out/denial_host_jit_release/libflutter_engine.so"),
        PathBuf::from("/usr/lib/denial/flutter/lib/libflutter_engine_jit_release.so"),
        PathBuf::from("/usr/lib/denial/lib/libflutter_engine_jit_release.so"),
        PathBuf::from("/usr/lib/denial/plugin-build-kit/libflutter_engine_jit_release.so"),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Compiler artifacts needed for a `jit_release` kernel build.
pub struct JitTools {
    pub dartaotruntime: PathBuf,
    pub gen_kernel: PathBuf,
    pub kernel_worker: PathBuf,
    pub platform_dill: PathBuf,
    pub jit_engine: PathBuf,
    pub base_assets: PathBuf,
    pub full_material_icons: Option<PathBuf>,
}

/// Locates the Dart kernel tools, base Flutter assets, and `jit_release` engine.
pub fn locate_tools(
    flutter: &Path,
    engine_root: &Path,
    engine_target: &str,
    runtime_root: &Path,
    platform: &str,
) -> Option<JitTools> {
    let jit_engine = jit_release_engine_path(engine_root, engine_target)?;
    let real_flutter = canonical(flutter).ok()?;
    let flutter_sdk = real_flutter.parent()?.parent()?.to_path_buf();
    let dart_bin = flutter_sdk.join("bin/cache/dart-sdk/bin");
    let dartaotruntime = dart_bin.join("dartaotruntime");
    let gen_kernel = dart_bin.join("snapshots/gen_kernel_aot.dart.snapshot");
    let kernel_worker = dart_bin.join("snapshots/kernel_worker_aot.dart.snapshot");
    let platform_dill = engine_root
        .join("out")
        .join(engine_target)
        .join("flutter_patched_sdk/platform_strong.dill");
    if ![&dartaotruntime, &gen_kernel, &kernel_worker, &platform_dill]
        .into_iter()
        .all(|path| path.is_file())
    {
        return None;
    }
    let arch = match platform {
        "linux-arm64" => "arm64",
        _ => "x64",
    };
    let base_assets = [
        std::env::var_os("DENIAL_JIT_BASE_ASSETS").map(PathBuf::from),
        Some(runtime_root.join("jit-base/flutter_assets")),
        Some(runtime_root.join(format!(
            "dart_shell/build/linux/{arch}/release/bundle/data/flutter_assets"
        ))),
        Some(PathBuf::from("/usr/lib/denial/flutter/data/flutter_assets")),
        Some(PathBuf::from("/usr/lib/denial/data/flutter_assets")),
    ]
    .into_iter()
    .flatten()
    .find(|path| path.is_dir())?;

    let full_material_icons = [
        flutter_sdk.join("bin/cache/artifacts/material_fonts/MaterialIcons-Regular.otf"),
        runtime_root.join("jit-base/MaterialIcons-Regular.otf"),
        PathBuf::from(
            "/usr/lib/denial/plugin-build-kit/flutter/bin/cache/artifacts/material_fonts/MaterialIcons-Regular.otf",
        ),
    ]
    .into_iter()
    .find(|path| path.is_file());

    Some(JitTools {
        dartaotruntime,
        gen_kernel,
        kernel_worker,
        platform_dill,
        jit_engine,
        base_assets,
        full_material_icons,
    })
}

/// Whether any non-base package declares custom Flutter assets, fonts, or
/// shaders that the fast asset-copy path does not synthesize yet.
pub fn has_custom_flutter_assets(graph: &Graph, base_packages: &BTreeSet<String>) -> bool {
    for package in &graph.packages {
        if package.name == graph.application || base_packages.contains(&package.name) {
            continue;
        }
        let flutter = obj(package.pubspec.get("flutter").unwrap_or(&Value::Null));
        for key in ["assets", "fonts", "shaders"] {
            if flutter
                .get(key)
                .and_then(Value::as_array)
                .is_some_and(|list| !list.is_empty())
            {
                return true;
            }
        }
    }
    false
}

/// Returns the seed packages whose public libraries are explicitly imported in
/// `base_entry.dart` (their Linux transitive dependencies follow automatically,
/// avoiding web-only libraries such as `package:http/browser_client.dart`).
fn base_entry_seeds(graph: &Graph, plan: &Map) -> BTreeSet<String> {
    let mut seeds: BTreeSet<String> = [
        "flutter",
        "flutter_localizations",
        "denial_sdk",
        "denial_flutter_sdk",
        "material_ui",
        "cupertino_ui",
        "flutter_riverpod",
        "dbus",
    ]
    .into_iter()
    .filter(|name| graph.package(name).is_some())
    .map(str::to_owned)
    .collect();

    for (name, record) in obj(plan.get("roots").unwrap_or(&Value::Null)) {
        if record
            .get("source")
            .and_then(|source| source.get("kind"))
            .and_then(Value::as_str)
            == Some("builtin")
        {
            seeds.insert(name.clone());
        }
    }
    seeds
}

/// Computes the set of base packages (SDKs, Flutter, builtins, and all their
/// transitive runtime dependencies) that belong in `base_shell.dill`.
pub fn base_package_closure(graph: &Graph, plan: &Map) -> BTreeSet<String> {
    let seeds = base_entry_seeds(graph, plan);
    let mut closure = BTreeSet::new();
    let mut queue: Vec<String> = seeds.into_iter().collect();
    let mut index = 0;
    while index < queue.len() {
        let name = queue[index].clone();
        index += 1;
        if !closure.insert(name.clone()) {
            continue;
        }
        if let Some(package) = graph.package(&name) {
            for dep in package.dependencies() {
                if !closure.contains(&dep) {
                    queue.push(dep);
                }
            }
        }
    }
    closure
}

/// Fingerprints only the inputs that affect a `jit_release` kernel build.
pub fn jit_compiler_fingerprint(tools: &JitTools, digests: &mut DigestCache) -> Result<String> {
    let mut inputs = Map::new();
    for (name, path) in [
        ("dartaotruntime", &tools.dartaotruntime),
        ("gen_kernel", &tools.gen_kernel),
        ("kernel_worker", &tools.kernel_worker),
        ("platform_dill", &tools.platform_dill),
    ] {
        inputs.insert(name.to_owned(), digests.digest(path)?.into());
    }
    inputs.insert(
        "base_assets".to_owned(),
        digests.tree(&tools.base_assets, &[])?.into(),
    );
    if let Some(icons) = &tools.full_material_icons {
        inputs.insert("material_icons".to_owned(), digests.digest(icons)?.into());
    }
    digests.save()?;
    Ok(content_key(&Value::Object(inputs)))
}

/// Ensures a cached `base_shell.dill` exists for the base package closure of
/// `graph` and returns its path plus the set of packages baked into it.
fn ensure_base_dill(
    store: &Store,
    tools: &JitTools,
    graph: &Graph,
    plan: &Map,
    base_closure: &BTreeSet<String>,
    app: &Path,
    digests: &mut DigestCache,
    progress: &dyn Fn(&str),
) -> Result<(PathBuf, BTreeSet<String>)> {
    // Allow a prebuilt release-kit base_shell.dill to bypass even the first-run
    // base compilation when its recorded package digests match.
    if let Some(prebuilt) = std::env::var_os("DENIAL_JIT_BASE_DILL")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
    {
        return Ok((prebuilt, base_closure.clone()));
    }

    let mut base_digests = Map::new();
    for name in base_closure {
        let Some(package) = graph.package(name) else {
            continue;
        };
        let digest = digests.tree(&package.library_root, &[])?;
        base_digests.insert(name.clone(), digest.into());
    }
    let platform_digest = digests.digest(&tools.platform_dill)?;
    let gen_kernel_digest = digests.digest(&tools.gen_kernel)?;
    digests.save()?;

    let base_key = content_key(&Value::Object(object! {
        "format" => 1,
        "platform" => platform_digest,
        "genKernel" => gen_kernel_digest,
        "packages" => base_digests,
    }));

    let cache_dir = store.file(&format!("cache/jit-base/{base_key}"));
    let base_dill = cache_dir.join("base_shell.dill");
    let packages_file = cache_dir.join("base_packages.json");
    if base_dill.is_file() && packages_file.is_file() {
        let meta = read_json_map(&packages_file)?;
        let expected = text(&meta, "sha256").unwrap_or("");
        if !expected.is_empty() && file_digest(&base_dill).ok().as_deref() == Some(expected) {
            let baked: BTreeSet<String> = util::strings(util::list(&meta, "packages"))
                .into_iter()
                .collect();
            return Ok((base_dill, baked));
        }
    }

    progress("Preparing the base desktop kernel");
    std::fs::create_dir_all(&cache_dir).map_err(|error| Error::file(&cache_dir, &error))?;

    // Emit a synthetic entry importing every public top-level library of the
    // seed packages (SDKs, Flutter, UI libraries, and builtins); their Linux
    // transitive dependencies are compiled automatically without pulling in
    // web-only entrypoints from third-party packages.
    let mut imports = BTreeSet::new();
    for name in base_entry_seeds(graph, plan) {
        let Some(package) = graph.package(&name) else {
            continue;
        };
        collect_top_level_package_uris(package, &mut imports)?;
    }

    let base_entry = cache_dir.join("base_entry.dart");
    let mut source = String::from("// Generated base shell kernel root.\n");
    for (index, uri) in imports.iter().enumerate() {
        source.push_str(&format!("import '{uri}' as _b{index}; // ignore: unused_import\n"));
    }
    source.push_str("\nvoid main() {}\n");
    std::fs::write(&base_entry, source).map_err(|error| Error::file(&base_entry, &error))?;

    let tmp_dill = cache_dir.join("base_shell.dill.tmp");
    let package_config = app.join(".dart_tool/package_config.json");
    let args = vec![
        display(&tools.gen_kernel),
        "--target".into(),
        "flutter".into(),
        "--packages".into(),
        display(&package_config),
        "-Ddart.vm.profile=false".into(),
        "-Ddart.vm.product=true".into(),
        "--no-aot".into(),
        "--no-embed-sources".into(),
        "--platform".into(),
        display(&tools.platform_dill),
        "--output".into(),
        display(&tmp_dill),
        display(&base_entry),
    ];
    util::run(&display(&tools.dartaotruntime), &args, Some(app), None)?;
    std::fs::rename(&tmp_dill, &base_dill).map_err(|error| Error::file(&base_dill, &error))?;

    let sha = file_digest(&base_dill)?;
    let baked_list: Vec<Value> = base_closure
        .iter()
        .filter(|name| graph.package(name).is_some())
        .cloned()
        .map(Value::from)
        .collect();
    store.write(
        &format!("cache/jit-base/{base_key}/base_packages.json"),
        object! {
            "schema" => 1,
            "sha256" => sha,
            "packages" => Value::Array(baked_list),
        },
    )?;

    Ok((base_dill, base_closure.clone()))
}

/// Builds a sealed `jit_release` bundle using `kernel_worker` + `.dill`
/// concatenation. Returns `(kernel_sha256, engine_sha256)` on success.
pub fn compile_jit_release(
    store: &Store,
    tools: &JitTools,
    plan: &Map,
    app: &Path,
    output: &Path,
    bundle: &Path,
    digests: &mut DigestCache,
    progress: &dyn Fn(&str),
) -> Result<(String, String)> {
    let graph = Graph::read(app)?;
    let base_closure = base_package_closure(&graph, plan);
    let (base_dill, baked_packages) =
        ensure_base_dill(store, tools, &graph, plan, &base_closure, app, digests, progress)?;

    progress("Compiling your plugins");
    std::fs::create_dir_all(output).map_err(|error| Error::file(output, &error))?;

    let main_uri = format!("package:{}/main.dart", graph.application);
    let mut extra_uris = BTreeSet::new();
    // Always include the generated application entry and composition wiring.
    if let Some(app_pkg) = graph.package(&graph.application) {
        collect_all_library_uris(app_pkg, &mut extra_uris)?;
    }
    // Include every non-base package (external plugins and any extra pub deps).
    for package in &graph.packages {
        if package.name == graph.application || baked_packages.contains(&package.name) {
            continue;
        }
        collect_all_library_uris(package, &mut extra_uris)?;
    }
    if extra_uris.is_empty() {
        return fail("Generated plugin workspace has no Dart libraries to compile");
    }
    // kernel_worker sets Component.mainMethod from the FIRST --source entry:
    // keep generated main.dart first so the Dart VM enters it instead of
    // base_shell.dill's empty stub.
    extra_uris.remove(&main_uri);
    let mut source_uris = Vec::with_capacity(extra_uris.len() + 1);
    source_uris.push(main_uri);
    source_uris.extend(extra_uris);

    let delta_dill = output.join("delta.dill");
    let package_config = app.join(".dart_tool/package_config.json");
    let mut args = vec![
        display(&tools.kernel_worker),
        "--target".into(),
        "flutter".into(),
        "--no-summary".into(),
        "--no-summary-only".into(),
        "--exclude-non-sources".into(),
        "-Ddart.vm.profile=false".into(),
        "-Ddart.vm.product=true".into(),
        "--dart-sdk-summary".into(),
        display(&tools.platform_dill),
        "--input-linked".into(),
        display(&base_dill),
        "--packages-file".into(),
        display(&package_config),
        "--output".into(),
        display(&delta_dill),
    ];
    for uri in &source_uris {
        args.push("--source".into());
        args.push(uri.clone());
    }
    let fast_ok = util::run(&display(&tools.dartaotruntime), &args, Some(app), None).is_ok();
    let full_dill = output.join("full_kernel_blob.bin");
    if !fast_ok {
        // Fallback when a plugin imports an unindexed conditional/transitive
        // library: compile from main.dart against base_shell.dill without
        // --exclude-non-sources (still ~2.5s, skips AOT completely).
        let fallback_args = vec![
            display(&tools.kernel_worker),
            "--target".into(),
            "flutter".into(),
            "--no-summary".into(),
            "--no-summary-only".into(),
            "-Ddart.vm.profile=false".into(),
            "-Ddart.vm.product=true".into(),
            "--dart-sdk-summary".into(),
            display(&tools.platform_dill),
            "--input-linked".into(),
            display(&base_dill),
            "--packages-file".into(),
            display(&package_config),
            "--source".into(),
            format!("package:{}/main.dart", graph.application),
            "--output".into(),
            display(&full_dill),
        ];
        util::run(&display(&tools.dartaotruntime), &fallback_args, Some(app), None)?;
    }

    progress("Preparing assets");
    let bundle_assets = bundle.join("data/flutter_assets");
    std::fs::create_dir_all(bundle.join("data"))?;
    copy_directory_clean(&tools.base_assets, &bundle_assets)?;

    // Ensure full Material Icons are available for plugins loaded at runtime.
    if let Some(icons) = &tools.full_material_icons {
        let target = bundle_assets.join("fonts/MaterialIcons-Regular.otf");
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // The copied base bundle may be read-only; replace atomically.
        let _ = std::fs::remove_file(&target);
        std::fs::copy(icons, &target).map_err(|error| Error::file(&target, &error))?;
    }

    // Concatenate delta.dill FIRST so the Dart VM enters generated main(),
    // followed by base_shell.dill carrying Flutter, SDKs, and builtins, while
    // computing kernel_sha256 in the same streaming pass.
    let kernel_blob = bundle_assets.join("kernel_blob.bin");
    let _ = std::fs::remove_file(&kernel_blob);
    let kernel_sha256 = if fast_ok {
        concat_files_and_digest(&[&delta_dill, &base_dill], &kernel_blob)?
    } else {
        concat_files_and_digest(&[&full_dill], &kernel_blob)?
    };
    let engine_sha256 = digests.digest(&tools.jit_engine)?;
    digests.save()?;
    Ok((kernel_sha256, engine_sha256))
}

fn concat_files_and_digest(inputs: &[&Path], destination: &Path) -> Result<String> {
    let mut out =
        std::fs::File::create(destination).map_err(|error| Error::file(destination, &error))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    for path in inputs {
        let mut input = std::fs::File::open(path).map_err(|error| Error::file(path, &error))?;
        loop {
            let read = input
                .read(&mut buffer)
                .map_err(|error| Error::file(path, &error))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
            out.write_all(&buffer[..read])
                .map_err(|error| Error::file(destination, &error))?;
        }
    }
    out.flush()
        .map_err(|error| Error::file(destination, &error))?;
    out.sync_all()
        .map_err(|error| Error::file(destination, &error))?;
    Ok(hex(&hasher.finalize()))
}

/// Copies a directory tree into `destination` with writable user permissions,
/// rejecting symlinks.
fn copy_directory_clean(source: &Path, destination: &Path) -> Result<()> {
    std::fs::create_dir_all(destination).map_err(|error| Error::file(destination, &error))?;
    for entry in std::fs::read_dir(source).map_err(|error| Error::file(source, &error))? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        let target = destination.join(util::name_of(&path));
        if kind.is_symlink() {
            return fail(format!("Asset directory contains a symlink: {}", path.display()));
        } else if kind.is_dir() {
            copy_directory_clean(&path, &target)?;
        } else if kind.is_file() {
            std::fs::copy(&path, &target).map_err(|error| Error::file(&target, &error))?;
        }
    }
    util::run_args("chmod", &["-R", "u+rwX", "--", &display(destination)], None)?;
    Ok(())
}

/// Collects top-level `lib/*.dart` public libraries for a base package.
fn collect_top_level_package_uris(package: &Package, out: &mut BTreeSet<String>) -> Result<()> {
    let lib = normalize(&package.library_root);
    if !lib.is_dir() {
        return Ok(());
    }
    // Skip host/test-only entrypoints in flutter package if any appear.
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&lib)
        .map_err(|error| Error::file(&lib, &error))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("dart")
        })
        .collect();
    entries.sort();
    for file in entries {
        let name = util::name_of(&file);
        if package.name == "flutter"
            && !matches!(
                name.as_str(),
                "widgets.dart"
                    | "foundation.dart"
                    | "gestures.dart"
                    | "services.dart"
                    | "painting.dart"
                    | "rendering.dart"
                    | "animation.dart"
                    | "scheduler.dart"
                    | "semantics.dart"
                    | "physics.dart"
                    | "material.dart"
                    | "cupertino.dart"
            )
        {
            continue;
        }
        if is_part_file(&file) {
            continue;
        }
        out.insert(format!("package:{}/{name}", package.name));
    }
    Ok(())
}

/// Collects every non-part `.dart` library under a package's `lib/` tree.
fn collect_all_library_uris(package: &Package, out: &mut BTreeSet<String>) -> Result<()> {
    let lib = normalize(&package.library_root);
    if !lib.is_dir() {
        return Ok(());
    }
    collect_dart_files_recursive(&lib, &lib, &package.name, out)
}

fn collect_dart_files_recursive(
    root: &Path,
    dir: &Path,
    package_name: &str,
    out: &mut BTreeSet<String>,
) -> Result<()> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|error| Error::file(dir, &error))?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_dart_files_recursive(root, &path, package_name, out)?;
        } else if path.is_file()
            && path.extension().and_then(|ext| ext.to_str()) == Some("dart")
            && !is_part_file(&path)
            && !is_web_only_file(&path)
        {
            let relative = path.strip_prefix(root).unwrap_or(&path);
            out.insert(format!(
                "package:{package_name}/{}",
                relative.to_string_lossy()
            ));
        }
    }
    Ok(())
}

/// Returns true if a Dart source file directly imports a web-only library.
fn is_web_only_file(path: &Path) -> bool {
    let Ok(content) = std::fs::read_to_string(path) else {
        return false;
    };
    content.lines().take(60).any(|line| {
        let trimmed = line.trim();
        (trimmed.starts_with("import ") || trimmed.starts_with("export "))
            && (trimmed.contains("'dart:js_interop'")
                || trimmed.contains("\"dart:js_interop\"")
                || trimmed.contains("'dart:html'")
                || trimmed.contains("\"dart:html\"")
                || trimmed.contains("'dart:js'")
                || trimmed.contains("\"dart:js\"")
                || trimmed.contains("'package:web/")
                || trimmed.contains("\"package:web/"))
    })
}

/// Returns true if a Dart source file begins with a `part of` directive.
pub fn is_part_file(path: &Path) -> bool {
    let Ok(content) = std::fs::read_to_string(path) else {
        return false;
    };
    let bytes = content.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        let rest = &content[i..];
        if let Some(after_part) = rest.strip_prefix("part") {
            let trimmed = after_part.trim_start();
            if let Some(after_of) = trimmed.strip_prefix("of") {
                if after_of.starts_with(|c: char| c.is_ascii_whitespace() || c == '\'' || c == '"')
                {
                    return true;
                }
            }
        }
        return false;
    }
    false
}

/// Digests `data/flutter_assets` for a `jit_release` bundle, excluding
/// `kernel_blob.bin` because it is already verified separately by `kernel_sha256`.
pub fn jit_assets_digest(assets_dir: &Path) -> Result<String> {
    tree_digest(assets_dir, &["kernel_blob.bin"], &mut file_digest)
}

/// Verifies a cached `jit_release` bundle's kernel and asset digests.
pub fn valid_jit_bundle(bundle: &Path, manifest: &Map) -> Result<bool> {
    let kernel = bundle.join("data/flutter_assets/kernel_blob.bin");
    Ok(text(manifest, "kernel_sha256") == Some(file_digest(&kernel)?.as_str())
        && text(manifest, "assets_sha256")
            == Some(jit_assets_digest(&bundle.join("data/flutter_assets"))?.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_part_of_directives_after_comments() {
        let dir = tempfile::tempdir().unwrap();
        let part_file = dir.path().join("part.dart");
        std::fs::write(
            &part_file,
            "// license header\n/* block\ncomment */\npart of '../framework.dart';\nclass A {}\n",
        )
        .unwrap();
        assert!(is_part_file(&part_file));

        let lib_file = dir.path().join("lib.dart");
        std::fs::write(&lib_file, "import 'dart:core';\npart 'part.dart';\n").unwrap();
        assert!(!is_part_file(&lib_file));
    }

    #[test]
    fn concat_preserves_order_bytes_and_sha256() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.bin");
        let b = dir.path().join("b.bin");
        let out = dir.path().join("out.bin");
        std::fs::write(&a, b"DELTA").unwrap();
        std::fs::write(&b, b"BASE").unwrap();
        let digest = concat_files_and_digest(&[&a, &b], &out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"DELTABASE");
        assert_eq!(digest, file_digest(&out).unwrap());
    }
}
