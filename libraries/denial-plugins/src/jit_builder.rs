//! Fast `jit_release` plugin bundle builder.
//!
//! Instead of running whole-program TFA and `gen_snapshot` AOT compilation on
//! every plugin toggle, this builder compiles the core Denial shell libraries
//! once into a cached read-only `base_shell.dill` (or seeds a prebuilt one
//! from the plugin kit), compiles only the user's non-base plugins and
//! generated wiring with `kernel_worker_aot.dart.snapshot`, and emits either
//! a zero-copy hardlinked split bundle (`base_shell.dill` + `delta.dill` +
//! `kernel_blob.list`) or a concatenated `kernel_blob.bin` fallback.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::graph::{Graph, Package};
use crate::object;
use crate::store::{DigestCache, Store};
use crate::util::{
    self, Error, Map, Result, canonical, content_key, display, fail, file_digest, hex, is_word,
    normalize, obj, read_json_map, text, tree_digest,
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
    [
        output.join("libflutter_engine_jit_release.so"),
        engine_root.join("out/denial_host_jit_release/libflutter_engine.so"),
        PathBuf::from("/usr/lib/denial/flutter/lib/libflutter_engine_jit_release.so"),
        PathBuf::from("/usr/lib/denial/lib/libflutter_engine_jit_release.so"),
        PathBuf::from("/usr/lib/denial/plugin-build-kit/libflutter_engine_jit_release.so"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_file())
}

pub const SPLIT_KERNEL_LIST: &str = "kernel_blob.list";
pub const SPLIT_KERNEL_LIST_CONTENT: &str = "base_shell.dill\ndelta.dill\n";

/// Compiled kernel payload produced for a `jit_release` bundle.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CompiledKernel {
    Single {
        kernel_sha256: String,
    },
    Split {
        base_kernel_sha256: String,
        delta_kernel_sha256: String,
    },
}

/// Compiler artifacts needed for a `jit_release` kernel build.
pub struct JitTools {
    pub dartaotruntime: PathBuf,
    pub dart_sdk_version: String,
    pub gen_kernel: Option<PathBuf>,
    pub kernel_worker: PathBuf,
    pub platform_dill: PathBuf,
    pub jit_engine: PathBuf,
    pub base_assets: PathBuf,
    pub prebuilt_base_dir: Option<PathBuf>,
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
    let dart_sdk = flutter_sdk.join("bin/cache/dart-sdk");
    let dart_bin = dart_sdk.join("bin");
    let dartaotruntime = dart_bin.join("dartaotruntime");
    let gen_kernel_path = dart_bin.join("snapshots/gen_kernel_aot.dart.snapshot");
    let gen_kernel = gen_kernel_path.is_file().then_some(gen_kernel_path);
    let kernel_worker = dart_bin.join("snapshots/kernel_worker_aot.dart.snapshot");
    let platform_dill = engine_root
        .join("out")
        .join(engine_target)
        .join("flutter_patched_sdk/platform_strong.dill");
    if ![&dartaotruntime, &kernel_worker, &platform_dill]
        .into_iter()
        .all(|path| path.is_file())
    {
        return None;
    }
    let prebuilt_base_dir = [
        runtime_root.parent().map(|parent| parent.join("jit-base")),
        Some(runtime_root.join("jit-base")),
        Some(PathBuf::from("/usr/lib/denial/plugin-build-kit/jit-base")),
    ]
    .into_iter()
    .flatten()
    .find(|dir| dir.join("base_shell.dill").is_file() && dir.join("base_packages.json").is_file());
    let has_env_base = std::env::var_os("DENIAL_JIT_BASE_DILL")
        .map(PathBuf::from)
        .is_some_and(|path| path.is_file());
    if gen_kernel.is_none() && prebuilt_base_dir.is_none() && !has_env_base {
        return None;
    }
    let dart_sdk_version = std::fs::read_to_string(dart_sdk.join("version"))
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())?;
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
        dart_sdk_version,
        gen_kernel,
        kernel_worker,
        platform_dill,
        jit_engine,
        base_assets,
        prebuilt_base_dir,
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
    graph.dependency_closure(base_entry_seeds(graph, plan))
}

/// Inputs for compiling a candidate workspace into a `jit_release` bundle.
pub struct JitCompileContext<'a> {
    pub store: &'a Store,
    pub tools: &'a JitTools,
    pub plan: &'a Map,
    pub app: &'a Path,
    pub output: &'a Path,
    pub bundle: &'a Path,
    pub split_kernel: bool,
}

/// Fingerprints only the inputs that affect a `jit_release` kernel build.
pub fn jit_compiler_fingerprint(tools: &JitTools, digests: &mut DigestCache) -> Result<String> {
    let mut inputs = Map::new();
    inputs.insert(
        "dart_sdk_version".to_owned(),
        tools.dart_sdk_version.clone().into(),
    );
    for (name, path) in [
        ("dartaotruntime", &tools.dartaotruntime),
        ("kernel_worker", &tools.kernel_worker),
        ("platform_dill", &tools.platform_dill),
    ] {
        inputs.insert(name.to_owned(), digests.digest(path)?.into());
    }
    if let Some(gen_kernel) = &tools.gen_kernel {
        inputs.insert("gen_kernel".to_owned(), digests.digest(gen_kernel)?.into());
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

/// Checks whether a cached or kit-prebuilt `base_packages.json` is compatible
/// with `graph`: same Dart SDK version and `platform_strong.dill`, core SDK
/// packages baked in, and zero digest conflicts with any package present in
/// `graph`. Returns `(expected_sha256, baked_packages)` when compatible.
fn compatible_base_meta(
    meta: &Map,
    dart_sdk_version: &str,
    platform_digest: &str,
    graph: &Graph,
    digests: &mut DigestCache,
) -> Result<Option<(String, BTreeSet<String>)>> {
    if text(meta, "dartSdkVersion") != Some(dart_sdk_version)
        || text(meta, "platformSha256") != Some(platform_digest)
    {
        return Ok(None);
    }
    let expected_sha = text(meta, "sha256").unwrap_or("");
    if expected_sha.is_empty() {
        return Ok(None);
    }
    let Some(pkg_digests) = meta.get("packageDigests").and_then(Value::as_object) else {
        return Ok(None);
    };
    if pkg_digests.is_empty() {
        return Ok(None);
    }
    for core in ["flutter", "denial_sdk", "denial_flutter_sdk"] {
        if graph.package(core).is_some() && !pkg_digests.contains_key(core) {
            return Ok(None);
        }
    }
    let mut baked = BTreeSet::new();
    for package in &graph.packages {
        if package.name == graph.application {
            continue;
        }
        if let Some(baked_digest) = text(pkg_digests, &package.name) {
            if digests.tree(&package.library_root, &[])? != baked_digest {
                return Ok(None);
            }
            baked.insert(package.name.clone());
        }
    }
    Ok(Some((expected_sha.to_owned(), baked)))
}

fn ensure_read_only_file(path: &Path) {
    if let Ok(meta) = std::fs::metadata(path)
        && meta.permissions().mode() & 0o222 != 0
    {
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444));
    }
}

/// Inputs for building a standalone relocatable `jit-base/` directory.
pub struct PrebuildBaseRequest<'a> {
    pub store: &'a Store,
    pub flutter: &'a Path,
    pub engine_root: &'a Path,
    pub engine_target: &'a str,
    pub plan: &'a Map,
    pub app: &'a Path,
    pub output_dir: &'a Path,
}

struct BaseCompiler<'a> {
    dartaotruntime: &'a Path,
    gen_kernel: &'a Path,
    platform_dill: &'a Path,
}

/// Runs `gen_kernel_aot.dart.snapshot` over the public libraries of
/// `base_entry_seeds(graph, plan)` and writes a read-only `base_shell.dill`.
fn compile_base_dill(
    compiler: &BaseCompiler<'_>,
    app: &Path,
    graph: &Graph,
    plan: &Map,
    entry_path: &Path,
    destination: &Path,
) -> Result<()> {
    let mut imports = BTreeSet::new();
    for name in base_entry_seeds(graph, plan) {
        let Some(package) = graph.package(&name) else {
            continue;
        };
        collect_top_level_package_uris(package, &mut imports)?;
    }

    if let Some(parent) = entry_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| Error::file(parent, &error))?;
    }
    let mut source = String::from("// Generated base shell kernel root.\n");
    for (index, uri) in imports.iter().enumerate() {
        source.push_str(&format!(
            "import '{uri}' as _b{index}; // ignore: unused_import\n"
        ));
    }
    source.push_str("\nvoid main() {}\n");
    std::fs::write(entry_path, source).map_err(|error| Error::file(entry_path, &error))?;

    let parent = destination
        .parent()
        .ok_or_else(|| Error::new("Invalid base_shell.dill destination"))?;
    std::fs::create_dir_all(parent).map_err(|error| Error::file(parent, &error))?;
    let tmp_dill = parent.join(format!("base_shell.{}.tmp", std::process::id()));
    let package_config = app.join(".dart_tool/package_config.json");
    let args = vec![
        display(compiler.gen_kernel),
        "--target".into(),
        "flutter".into(),
        "--packages".into(),
        display(&package_config),
        "-Ddart.vm.profile=false".into(),
        "-Ddart.vm.product=true".into(),
        "--no-aot".into(),
        "--no-embed-sources".into(),
        "--platform".into(),
        display(compiler.platform_dill),
        "--output".into(),
        display(&tmp_dill),
        display(entry_path),
    ];
    util::run(&display(compiler.dartaotruntime), &args, Some(app), None)?;
    // Keep base_shell.dill read-only so candidate bundles can hardlink it safely.
    std::fs::set_permissions(&tmp_dill, std::fs::Permissions::from_mode(0o444))
        .map_err(|error| Error::file(&tmp_dill, &error))?;
    std::fs::rename(&tmp_dill, destination).map_err(|error| Error::file(destination, &error))?;
    Ok(())
}

/// Compiles a standalone relocatable `jit-base/` directory containing
/// `base_shell.dill`, schema 2 `base_packages.json`, and any cached
/// per-package discovery entries from `store/cache/discovery-pkg/`.
/// Used by packagers so first-run plugin apply needs zero base kernel
/// compilation and zero builtin discovery.
pub fn prebuild_base_dir(
    request: &PrebuildBaseRequest<'_>,
    progress: &dyn Fn(&str),
) -> Result<Map> {
    let real_flutter = canonical(request.flutter)?;
    let flutter_sdk = real_flutter
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| Error::new("Invalid Flutter launcher path"))?;
    let dart_sdk = flutter_sdk.join("bin/cache/dart-sdk");
    let dart_bin = dart_sdk.join("bin");
    let dartaotruntime = dart_bin.join("dartaotruntime");
    let gen_kernel = dart_bin.join("snapshots/gen_kernel_aot.dart.snapshot");
    let platform_dill = request
        .engine_root
        .join("out")
        .join(request.engine_target)
        .join("flutter_patched_sdk/platform_strong.dill");
    for required in [&dartaotruntime, &gen_kernel, &platform_dill] {
        if !required.is_file() {
            return fail(format!(
                "Missing Dart kernel compiler input: {}",
                required.display()
            ));
        }
    }
    let dart_sdk_version = std::fs::read_to_string(dart_sdk.join("version"))
        .map_err(|error| Error::file(&dart_sdk.join("version"), &error))?
        .trim()
        .to_owned();
    if dart_sdk_version.is_empty() {
        return fail("Dart SDK version file is empty");
    }

    let graph = Graph::read(request.app)?;
    let base_closure = base_package_closure(&graph, request.plan);
    let mut digests = DigestCache::new(request.store);
    let mut base_digests = Map::new();
    for name in &base_closure {
        let Some(package) = graph.package(name) else {
            continue;
        };
        let digest = digests.tree(&package.library_root, &[])?;
        base_digests.insert(name.clone(), digest.into());
    }
    let platform_digest = digests.digest(&platform_dill)?;
    digests.save()?;

    let base_key = content_key(&Value::Object(object! {
        "format" => 2,
        "dartSdkVersion" => dart_sdk_version.clone(),
        "platform" => platform_digest.clone(),
        "packages" => base_digests.clone(),
    }));

    progress("Preparing the base desktop kernel");
    let base_entry = request.store.file(&format!(
        "cache/prebuild-base-entry.{}.dart",
        std::process::id()
    ));
    let base_dill = request.output_dir.join("base_shell.dill");
    let compile_result = compile_base_dill(
        &BaseCompiler {
            dartaotruntime: &dartaotruntime,
            gen_kernel: &gen_kernel,
            platform_dill: &platform_dill,
        },
        request.app,
        &graph,
        request.plan,
        &base_entry,
        &base_dill,
    );
    let _ = std::fs::remove_file(&base_entry);
    compile_result?;

    let sha = file_digest(&base_dill)?;
    let baked_list: Vec<Value> = base_digests.keys().cloned().map(Value::from).collect();
    let metadata = object! {
        "schema" => 2,
        "baseKey" => base_key,
        "dartSdkVersion" => dart_sdk_version,
        "platformSha256" => platform_digest,
        "sha256" => sha,
        "packages" => Value::Array(baked_list),
        "packageDigests" => base_digests,
    };
    std::fs::write(
        request.output_dir.join("base_packages.json"),
        format!("{}\n", util::pretty(&Value::Object(metadata.clone()))),
    )?;

    let discovery_src = request.store.file("cache/discovery-pkg");
    let mut discovery_count = 0usize;
    if discovery_src.is_dir() {
        let discovery_dst = request.output_dir.join("discovery-pkg");
        std::fs::create_dir_all(&discovery_dst)?;
        for entry in std::fs::read_dir(&discovery_src)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_file()
                && path.extension().and_then(|ext| ext.to_str()) == Some("json")
            {
                std::fs::copy(&path, discovery_dst.join(util::name_of(&path)))?;
                discovery_count += 1;
            }
        }
    }

    Ok(object! {
        "output" => display(request.output_dir),
        "basePackages" => metadata,
        "discoveryFiles" => discovery_count as u64,
    })
}

/// Ensures a cached read-only `base_shell.dill` exists for the base package
/// closure of `graph` and returns `(path, sha256, baked_packages)`.
fn ensure_base_dill(
    ctx: &JitCompileContext<'_>,
    graph: &Graph,
    base_closure: &BTreeSet<String>,
    digests: &mut DigestCache,
    progress: &dyn Fn(&str),
) -> Result<(PathBuf, String, BTreeSet<String>)> {
    let (store, tools, plan, app) = (ctx.store, ctx.tools, ctx.plan, ctx.app);
    // Allow an explicit override for testing or custom prebuilt kernels.
    if let Some(prebuilt) = std::env::var_os("DENIAL_JIT_BASE_DILL")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
    {
        let sha = digests.digest(&prebuilt)?;
        return Ok((prebuilt, sha, base_closure.clone()));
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
    digests.save()?;

    // Architecture-independent key so a prebuilt base_shell.dill compiled on
    // the x86_64 packager matches directly on aarch64 devices.
    let base_key = content_key(&Value::Object(object! {
        "format" => 2,
        "dartSdkVersion" => tools.dart_sdk_version.clone(),
        "platform" => platform_digest.clone(),
        "packages" => base_digests.clone(),
    }));

    // 1. Exact cache hit on this base_key.
    let cache_dir = store.file(&format!("cache/jit-base/{base_key}"));
    let base_dill = cache_dir.join("base_shell.dill");
    let packages_file = cache_dir.join("base_packages.json");
    if base_dill.is_file() && packages_file.is_file() {
        let meta = read_json_map(&packages_file)?;
        if let Some((expected, baked)) = compatible_base_meta(
            &meta,
            &tools.dart_sdk_version,
            &platform_digest,
            graph,
            digests,
        )? {
            if digests.digest(&base_dill).ok().as_deref() == Some(expected.as_str()) {
                ensure_read_only_file(&base_dill);
                return Ok((base_dill, expected, baked));
            }
        } else {
            // Backwards compatibility for schema 1 cache entries written before
            // packageDigests existed: exact base_key already matched all inputs.
            let expected = text(&meta, "sha256").unwrap_or("");
            if !expected.is_empty() && digests.digest(&base_dill).ok().as_deref() == Some(expected)
            {
                ensure_read_only_file(&base_dill);
                let baked: BTreeSet<String> = util::strings(util::list(&meta, "packages"))
                    .into_iter()
                    .collect();
                return Ok((base_dill, expected.to_owned(), baked));
            }
        }
    }

    // 2. Reuse any compatible cached superset/base (e.g. after toggling a
    // builtin off or on without changing SDK/dependency versions).
    if let Ok(listing) = std::fs::read_dir(store.file("cache/jit-base")) {
        let mut best: Option<(usize, PathBuf, String, BTreeSet<String>)> = None;
        for entry in listing.flatten() {
            let dir = entry.path();
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let cand_dill = dir.join("base_shell.dill");
            let cand_meta_path = dir.join("base_packages.json");
            if !cand_dill.is_file() || !cand_meta_path.is_file() {
                continue;
            }
            let Ok(meta) = read_json_map(&cand_meta_path) else {
                continue;
            };
            let Some((expected, baked)) = compatible_base_meta(
                &meta,
                &tools.dart_sdk_version,
                &platform_digest,
                graph,
                digests,
            )?
            else {
                continue;
            };
            if digests.digest(&cand_dill).ok().as_deref() != Some(expected.as_str()) {
                continue;
            }
            let score = baked.len();
            if best
                .as_ref()
                .is_none_or(|(best_score, ..)| score > *best_score)
            {
                best = Some((score, cand_dill, expected, baked));
            }
        }
        if let Some((_, cand_dill, expected, baked)) = best {
            ensure_read_only_file(&cand_dill);
            digests.save()?;
            return Ok((cand_dill, expected, baked));
        }
    }

    // 3. Seed from a prebuilt kit jit-base/ directory if compatible (supports
    // both exact match and builtin-subset match against a full-builtin kit).
    if let Some(prebuilt_dir) = &tools.prebuilt_base_dir
        && let Some(seeded) = seed_prebuilt_base_dill(
            prebuilt_dir,
            &base_key,
            &tools.dart_sdk_version,
            &platform_digest,
            graph,
            store,
            digests,
        )?
    {
        prune_stale_jit_bases(store, &seeded.key);
        return Ok((seeded.dill, seeded.sha256, seeded.baked));
    }

    let Some(gen_kernel) = &tools.gen_kernel else {
        return fail(
            "Prebuilt base desktop kernel did not match and gen_kernel_aot.dart.snapshot is missing",
        );
    };

    progress("Preparing the base desktop kernel");
    let base_entry = cache_dir.join("base_entry.dart");
    compile_base_dill(
        &BaseCompiler {
            dartaotruntime: &tools.dartaotruntime,
            gen_kernel,
            platform_dill: &tools.platform_dill,
        },
        app,
        graph,
        plan,
        &base_entry,
        &base_dill,
    )?;

    let sha = digests.digest(&base_dill)?;
    digests.save()?;
    let baked_list: Vec<Value> = base_digests.keys().cloned().map(Value::from).collect();
    store.write(
        &format!("cache/jit-base/{base_key}/base_packages.json"),
        object! {
            "schema" => 2,
            "baseKey" => base_key.clone(),
            "dartSdkVersion" => tools.dart_sdk_version.clone(),
            "platformSha256" => platform_digest,
            "sha256" => sha.clone(),
            "packages" => Value::Array(baked_list),
            "packageDigests" => base_digests,
        },
    )?;
    prune_stale_jit_bases(store, &base_key);

    Ok((base_dill, sha, base_closure.clone()))
}

struct SeededBase {
    dill: PathBuf,
    key: String,
    sha256: String,
    baked: BTreeSet<String>,
}

/// Copies a compatible kit-prebuilt `base_shell.dill` into the user's cache so
/// first-run apply skips base kernel compilation and candidate hardlinks stay
/// on the same filesystem.
fn seed_prebuilt_base_dill(
    prebuilt_dir: &Path,
    fallback_key: &str,
    dart_sdk_version: &str,
    platform_digest: &str,
    graph: &Graph,
    store: &Store,
    digests: &mut DigestCache,
) -> Result<Option<SeededBase>> {
    let source_dill = prebuilt_dir.join("base_shell.dill");
    let source_meta = prebuilt_dir.join("base_packages.json");
    if !source_dill.is_file() || !source_meta.is_file() {
        return Ok(None);
    }
    let Ok(meta) = read_json_map(&source_meta) else {
        return Ok(None);
    };
    let (expected_sha, baked) =
        match compatible_base_meta(&meta, dart_sdk_version, platform_digest, graph, digests)? {
            Some(matched) => matched,
            None => {
                // Schema 1 fallback: exact baseKey match.
                let expected = text(&meta, "sha256").unwrap_or("");
                if text(&meta, "baseKey") != Some(fallback_key) || expected.is_empty() {
                    return Ok(None);
                }
                let baked: BTreeSet<String> = util::strings(util::list(&meta, "packages"))
                    .into_iter()
                    .collect();
                (expected.to_owned(), baked)
            }
        };
    let seed_key = text(&meta, "baseKey")
        .filter(|key| is_word(key))
        .unwrap_or(fallback_key)
        .to_owned();
    let cache_dir = store.file(&format!("cache/jit-base/{seed_key}"));
    let destination = cache_dir.join("base_shell.dill");
    std::fs::create_dir_all(&cache_dir).map_err(|error| Error::file(&cache_dir, &error))?;
    let tmp = cache_dir.join(format!("base_shell.{}.tmp", std::process::id()));
    let actual_sha = concat_files_and_digest(&[&source_dill], &tmp)?;
    if actual_sha != expected_sha {
        let _ = std::fs::remove_file(&tmp);
        return Ok(None);
    }
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o444))
        .map_err(|error| Error::file(&tmp, &error))?;
    std::fs::rename(&tmp, &destination).map_err(|error| Error::file(&destination, &error))?;
    let _ = digests.digest(&destination);
    let _ = digests.save();
    let mut stored_meta = meta;
    stored_meta.insert("baseKey".into(), seed_key.clone().into());
    stored_meta.insert("sha256".into(), actual_sha.clone().into());
    store.write(
        &format!("cache/jit-base/{seed_key}/base_packages.json"),
        stored_meta,
    )?;
    Ok(Some(SeededBase {
        dill: destination,
        key: seed_key,
        sha256: actual_sha,
        baked,
    }))
}

/// Keeps the active `base_shell.dill` cache entry and at most one previous
/// entry; older hardlinked inodes remain alive until their candidates are pruned.
pub fn prune_stale_jit_bases(store: &Store, keep_key: &str) {
    let base_root = store.file("cache/jit-base");
    let Ok(listing) = std::fs::read_dir(&base_root) else {
        return;
    };
    let mut others: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for entry in listing.flatten() {
        let path = entry.path();
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        if util::name_of(&path) == keep_key {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        others.push((modified, path));
    }
    others.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    for (_, stale) in others.into_iter().skip(1) {
        util::remove_tree(&stale);
    }
}

/// Builds a sealed `jit_release` bundle using `kernel_worker`, preferring
/// zero-copy hardlinked split pieces (`base_shell.dill` + `delta.dill` +
/// `kernel_blob.list`) when supported and falling back to concatenated
/// `kernel_blob.bin`. Returns `(kernel, engine_sha256)` on success.
pub fn compile_jit_release(
    ctx: &JitCompileContext<'_>,
    digests: &mut DigestCache,
    progress: &dyn Fn(&str),
) -> Result<(CompiledKernel, String)> {
    let (tools, plan, app, output, bundle) = (ctx.tools, ctx.plan, ctx.app, ctx.output, ctx.bundle);
    let graph = Graph::read(app)?;
    let base_closure = base_package_closure(&graph, plan);
    let (base_dill, base_sha256, baked_packages) =
        ensure_base_dill(ctx, &graph, &base_closure, digests, progress)?;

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
        util::run(
            &display(&tools.dartaotruntime),
            &fallback_args,
            Some(app),
            None,
        )?;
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

    let kernel_blob = bundle_assets.join("kernel_blob.bin");
    let _ = std::fs::remove_file(&kernel_blob);
    let kernel = if fast_ok && ctx.split_kernel {
        let base_target = bundle_assets.join("base_shell.dill");
        let _ = std::fs::remove_file(&base_target);
        if std::fs::hard_link(&base_dill, &base_target).is_ok() {
            let delta_target = bundle_assets.join("delta.dill");
            let delta_sha256 = concat_files_and_digest(&[&delta_dill], &delta_target)?;
            std::fs::write(
                bundle_assets.join(SPLIT_KERNEL_LIST),
                SPLIT_KERNEL_LIST_CONTENT,
            )?;
            CompiledKernel::Split {
                base_kernel_sha256: base_sha256,
                delta_kernel_sha256: delta_sha256,
            }
        } else {
            CompiledKernel::Single {
                kernel_sha256: concat_files_and_digest(&[&delta_dill, &base_dill], &kernel_blob)?,
            }
        }
    } else if fast_ok {
        CompiledKernel::Single {
            kernel_sha256: concat_files_and_digest(&[&delta_dill, &base_dill], &kernel_blob)?,
        }
    } else {
        CompiledKernel::Single {
            kernel_sha256: concat_files_and_digest(&[&full_dill], &kernel_blob)?,
        }
    };
    let engine_sha256 = digests.digest(&tools.jit_engine)?;
    digests.save()?;
    Ok((kernel, engine_sha256))
}

/// Copies a cached `flutter_assets` tree into a new candidate, hardlinking
/// read-only `base_shell.dill` instead of duplicating 55 MiB on disk.
pub fn copy_assets_preserving_base_link(source: &Path, destination: &Path) -> Result<()> {
    std::fs::create_dir_all(destination).map_err(|error| Error::file(destination, &error))?;
    for entry in std::fs::read_dir(source).map_err(|error| Error::file(source, &error))? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        let name = util::name_of(&path);
        let target = destination.join(&name);
        if kind.is_symlink() {
            return fail(format!(
                "Asset directory contains a symlink: {}",
                path.display()
            ));
        } else if kind.is_dir() {
            copy_assets_preserving_base_link(&path, &target)?;
        } else if kind.is_file() {
            if name == "base_shell.dill" && std::fs::hard_link(&path, &target).is_ok() {
                continue;
            }
            std::fs::copy(&path, &target).map_err(|error| Error::file(&target, &error))?;
        }
    }
    Ok(())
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
            return fail(format!(
                "Asset directory contains a symlink: {}",
                path.display()
            ));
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
            if let Some(after_of) = trimmed.strip_prefix("of")
                && after_of.starts_with(|c: char| c.is_ascii_whitespace() || c == '\'' || c == '"')
            {
                return true;
            }
        }
        return false;
    }
    false
}

/// Digests `data/flutter_assets` for a `jit_release` bundle, excluding kernel
/// binaries that are already verified separately by `kernel_sha256` or
/// `base_kernel_sha256` + `delta_kernel_sha256`.
pub fn jit_assets_digest(assets_dir: &Path, split: bool) -> Result<String> {
    let ignored: &[&str] = if split {
        &["base_shell.dill", "delta.dill"]
    } else {
        &["kernel_blob.bin"]
    };
    tree_digest(assets_dir, ignored, &mut file_digest)
}

/// Verifies a cached `jit_release` bundle's kernel and asset digests.
pub fn valid_jit_bundle(bundle: &Path, manifest: &Map) -> Result<bool> {
    let assets = bundle.join("data/flutter_assets");
    if let (Some(base_expected), Some(delta_expected)) = (
        text(manifest, "base_kernel_sha256"),
        text(manifest, "delta_kernel_sha256"),
    ) {
        let list_ok = std::fs::read_to_string(assets.join(SPLIT_KERNEL_LIST))
            .ok()
            .as_deref()
            == Some(SPLIT_KERNEL_LIST_CONTENT);
        return Ok(list_ok
            && file_digest(&assets.join("base_shell.dill"))?.as_str() == base_expected
            && file_digest(&assets.join("delta.dill"))?.as_str() == delta_expected
            && text(manifest, "assets_sha256")
                == Some(jit_assets_digest(&assets, true)?.as_str()));
    }
    let kernel = assets.join("kernel_blob.bin");
    Ok(
        text(manifest, "kernel_sha256") == Some(file_digest(&kernel)?.as_str())
            && text(manifest, "assets_sha256") == Some(jit_assets_digest(&assets, false)?.as_str()),
    )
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

    #[test]
    fn valid_jit_bundle_checks_split_pieces_and_rejects_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("bundle");
        let assets = bundle.join("data/flutter_assets");
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::write(assets.join("base_shell.dill"), b"BASE").unwrap();
        std::fs::write(assets.join("delta.dill"), b"DELTA").unwrap();
        std::fs::write(assets.join(SPLIT_KERNEL_LIST), SPLIT_KERNEL_LIST_CONTENT).unwrap();
        std::fs::write(assets.join("AssetManifest.json"), b"{}").unwrap();

        let manifest = object! {
            "mode" => "jit_release",
            "base_kernel_sha256" => file_digest(&assets.join("base_shell.dill")).unwrap(),
            "delta_kernel_sha256" => file_digest(&assets.join("delta.dill")).unwrap(),
            "assets_sha256" => jit_assets_digest(&assets, true).unwrap(),
        };
        assert!(valid_jit_bundle(&bundle, &manifest).unwrap());

        std::fs::write(assets.join("delta.dill"), b"TAMPERED").unwrap();
        assert!(!valid_jit_bundle(&bundle, &manifest).unwrap());

        std::fs::write(assets.join("delta.dill"), b"DELTA").unwrap();
        std::fs::write(
            assets.join(SPLIT_KERNEL_LIST),
            "delta.dill\nbase_shell.dill\n",
        )
        .unwrap();
        assert!(!valid_jit_bundle(&bundle, &manifest).unwrap());
    }

    #[test]
    fn seed_prebuilt_base_dill_reuses_superset_and_rejects_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("state"));
        let mut digests = DigestCache::new(&store);

        let pkg_root = |name: &str, body: &str| {
            let root = dir.path().join("pkgs").join(name);
            let lib = root.join("lib");
            std::fs::create_dir_all(&lib).unwrap();
            std::fs::write(lib.join(format!("{name}.dart")), body).unwrap();
            Package {
                name: name.to_owned(),
                root,
                library_root: lib,
                pubspec: Map::new(),
            }
        };
        let flutter = pkg_root("flutter", "class Widget {}");
        let sdk = pkg_root("denial_sdk", "class Plugin {}");
        let fsdk = pkg_root("denial_flutter_sdk", "class Shell {}");
        let bar = pkg_root("denial_bar", "class Bar {}");
        let extra = pkg_root("my_plugin", "class Extra {}");

        let prebuilt = dir.path().join("kit/jit-base");
        std::fs::create_dir_all(&prebuilt).unwrap();
        std::fs::write(prebuilt.join("base_shell.dill"), b"PREBUILT-BASE").unwrap();
        let base_sha = file_digest(&prebuilt.join("base_shell.dill")).unwrap();

        let pkg_digests = object! {
            "flutter" => digests.tree(&flutter.library_root, &[]).unwrap(),
            "denial_sdk" => digests.tree(&sdk.library_root, &[]).unwrap(),
            "denial_flutter_sdk" => digests.tree(&fsdk.library_root, &[]).unwrap(),
            "denial_bar" => digests.tree(&bar.library_root, &[]).unwrap(),
            "denial_clock" => "unused-disabled-builtin-digest",
        };
        std::fs::write(
            prebuilt.join("base_packages.json"),
            util::pretty(&Value::Object(object! {
                "schema" => 2,
                "baseKey" => "prebuiltkey1",
                "dartSdkVersion" => "3.11.0",
                "platformSha256" => "plat123",
                "sha256" => base_sha.clone(),
                "packages" => Value::Array(pkg_digests.keys().cloned().map(Value::from).collect()),
                "packageDigests" => pkg_digests,
            })),
        )
        .unwrap();

        // Subset of builtins + an external plugin not in base: should match and seed.
        let graph = Graph {
            application: "app".into(),
            packages: vec![
                flutter.clone(),
                sdk.clone(),
                fsdk.clone(),
                bar.clone(),
                extra.clone(),
            ],
            chains: std::collections::BTreeMap::new(),
        };
        let seeded = seed_prebuilt_base_dill(
            &prebuilt,
            "fallback",
            "3.11.0",
            "plat123",
            &graph,
            &store,
            &mut digests,
        )
        .unwrap()
        .expect("superset prebuilt base should match");
        assert_eq!(seeded.key, "prebuiltkey1");
        assert_eq!(seeded.sha256, base_sha);
        assert!(seeded.baked.contains("denial_bar"));
        assert!(!seeded.baked.contains("my_plugin"));
        assert_eq!(
            std::fs::metadata(&seeded.dill)
                .unwrap()
                .permissions()
                .mode()
                & 0o222,
            0
        );

        // Changing a baked package's contents must reject the prebuilt base.
        std::fs::write(bar.library_root.join("denial_bar.dart"), "class BarV2 {}").unwrap();
        let mut fresh_digests = DigestCache::new(&store);
        let conflict = seed_prebuilt_base_dill(
            &prebuilt,
            "fallback",
            "3.11.0",
            "plat123",
            &graph,
            &store,
            &mut fresh_digests,
        )
        .unwrap();
        assert!(conflict.is_none());
    }

    #[test]
    fn prune_stale_jit_bases_keeps_active_and_one_previous() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("state"));
        for key in ["old1", "old2", "recent", "active"] {
            let p = store.file(&format!("cache/jit-base/{key}/base_shell.dill"));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, key.as_bytes()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        prune_stale_jit_bases(&store, "active");
        assert!(store.file("cache/jit-base/active").is_dir());
        let remaining: usize = std::fs::read_dir(store.file("cache/jit-base"))
            .unwrap()
            .count();
        assert_eq!(remaining, 2);
    }
}
