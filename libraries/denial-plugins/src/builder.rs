//! Compiling a plan with the installation's Flutter tool and engine
//! compilers, into a fresh, sealed bundle. It never rebuilds Rust or the
//! engine and writes only into its own candidate. A bundle carries no
//! engine: deniald runs every composition on the session's own.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::graph::Graph;
use crate::jit_builder;
use crate::object;
use crate::progress::CompilerProgress;
use crate::store::{DigestCache, Store, validate_id};
use crate::util::{
    self, Error, Map, Result, canonical, content_key, display, fail, file_digest, is_word, obj,
    plain_tree_digest, read_json_map, text,
};

/// A cache hit reuses only output bytes that still match their manifest.
pub fn valid_bundle(bundle: &Path) -> bool {
    let check = || -> Result<bool> {
        let link =
            |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|stat| stat.is_symlink());
        if link(bundle) || bundle.parent().is_some_and(link) || contains_link(bundle) {
            return Ok(false);
        }
        let manifest = read_json_map(&bundle.join("denial-plugin-bundle.json"))?;
        let id = bundle.parent().map(util::name_of).unwrap_or_default();
        if text(&manifest, "id") != Some(id.as_str()) {
            return Ok(false);
        }
        match text(&manifest, "mode") {
            Some("jit_release") => jit_builder::valid_jit_bundle(bundle, &manifest),
            Some("release") => Ok(text(&manifest, "app_sha256")
                == Some(file_digest(&bundle.join("lib/libapp.so"))?.as_str())
                && text(&manifest, "assets_sha256")
                    == Some(plain_tree_digest(&bundle.join("data/flutter_assets"))?.as_str())),
            _ => Ok(false),
        }
    };
    check().unwrap_or(false)
}

fn contains_link(directory: &Path) -> bool {
    let Ok(listing) = std::fs::read_dir(directory) else {
        return false;
    };
    listing.flatten().any(|entry| match entry.file_type() {
        Ok(kind) if kind.is_symlink() => true,
        Ok(kind) if kind.is_dir() => contains_link(&entry.path()),
        _ => false,
    })
}

/// The bundle a build cache entry names, when it is still whole.
fn lookup(store: &Store, key: &str) -> Option<PathBuf> {
    let record = store.read(&format!("cache/builds/{key}.json")).ok()?;
    let id = text(&record, "id")?;
    validate_id(id).ok()?;
    let bundle = store.root.join("candidates").join(id).join("bundle");
    let build = store.read(&format!("candidates/{id}/build.json")).ok()?;
    (text(&build, "cacheKey") == Some(key)
        && text(&build, "bundle") == Some(display(&bundle).as_str())
        && valid_bundle(&bundle))
    .then_some(bundle)
}

/// The compiler inputs, named one by one: never hash a whole engine tree.
pub fn compiler_fingerprint(
    flutter: &Path,
    engine_root: &Path,
    target: &str,
    digests: &mut DigestCache,
) -> Result<String> {
    let real = canonical(flutter)?;
    let sdk = real
        .parent()
        .and_then(Path::parent)
        .unwrap_or(Path::new("/"))
        .to_path_buf();
    let output = engine_root.join("out").join(target);
    let mut inputs = Map::new();
    let mut include = |name: &str, path: &Path, digests: &mut DigestCache| -> Result<()> {
        let digest = if path.is_dir() {
            digests.tree(path, &[])?
        } else if path.is_file() {
            digests.digest(path)?
        } else {
            return fail(format!("Missing compiler cache input: {}", path.display()));
        };
        inputs.insert(name.to_owned(), digest.into());
        Ok(())
    };
    for name in [
        "gen_snapshot",
        "font-subset",
        "impellerc",
        "flutter_patched_sdk",
        "shader_lib",
        "icudtl.dat",
    ] {
        include(&format!("engine/{name}"), &output.join(name), digests)?;
    }
    include("launcher", flutter, digests)?;
    let tool_snapshot = sdk.join("bin/cache/flutter_tools.snapshot");
    if tool_snapshot.is_file() {
        include("tool-snapshot", &tool_snapshot, digests)?;
    }
    include("dart", &sdk.join("bin/cache/dart-sdk/bin/dart"), digests)?;
    include(
        "dart-snapshots",
        &sdk.join("bin/cache/dart-sdk/bin/snapshots"),
        digests,
    )?;
    include("internal", &sdk.join("bin/internal"), digests)?;
    let configuration = sdk.join("packages/flutter_tools/.dart_tool/package_config.json");
    let packages = read_json_map(&configuration)?;
    let folder = configuration
        .parent()
        .unwrap_or(Path::new("/"))
        .to_path_buf();
    for package in util::list(&packages, "packages") {
        let uri = package["rootUri"].as_str().unwrap_or("");
        let root = match uri.strip_prefix("file://") {
            Some(path) => PathBuf::from(path),
            None => util::normalize(&folder.join(uri)),
        };
        // Some tool dependencies hold only data; their resources count too.
        let digest = digests.tree(&root, &[".git", ".dart_tool", "build"])?;
        inputs.insert(
            format!("tool/{}", package["name"].as_str().unwrap_or("")),
            digest.into(),
        );
    }
    digests.save()?;
    Ok(content_key(&Value::Object(inputs)))
}

pub struct BuildRequest<'a> {
    pub engine_root: &'a Path,
    pub engine_target: &'a str,
    pub platform: &'a str,
    /// Whether the running compositor supports `jit_release` bundles.
    pub jit_release_supported: bool,
    /// Whether the running compositor and `jit_release` engine support split
    /// `kernel_blob.list` (`base_shell.dill` + `delta.dill`) bundles.
    pub jit_split_supported: bool,
}

fn requested_jit_mode() -> Option<bool> {
    match std::env::var("DENIAL_PLUGINS_BUILD_MODE").ok().as_deref() {
        Some("jit_release") => Some(true),
        Some("aot") => Some(false),
        _ => None,
    }
}

/// Builds candidate `id`, already planned. Planning and building run back to
/// back under the manager lock, so the plan is not checked again.
pub fn build(
    store: &Store,
    id: &str,
    request: &BuildRequest,
    progress: &dyn Fn(&str),
) -> Result<Map> {
    validate_id(id)?;
    if !["linux-x64", "linux-arm64"].contains(&request.platform) {
        return fail("Unsupported target platform");
    }
    if !is_word(request.engine_target) {
        return fail("Invalid engine target");
    }
    let candidate = store.root.join("candidates").join(id);
    let plan = store.read(&format!("candidates/{id}/plan.json"))?;
    if text(&plan, "status") != Some("planned") || candidate.join("bundle").exists() {
        return fail("This selection was already built; apply it again to build a new one");
    }
    let flutter = PathBuf::from(text(&plan, "flutter").unwrap_or(""));
    let runtime_root = PathBuf::from(text(&plan, "runtimeRoot").unwrap_or(""));
    let output = candidate.join("assembly");
    let app = candidate.join("app");
    let mut digests = DigestCache::new(store);

    let force_jit = requested_jit_mode();
    let allow_jit = match force_jit {
        Some(true) => true,
        Some(false) => false,
        None => request.jit_release_supported,
    };
    let jit_tools = if allow_jit {
        let tools = jit_builder::locate_tools(
            &flutter,
            request.engine_root,
            request.engine_target,
            &runtime_root,
            request.platform,
        );
        match tools {
            Some(tools) => {
                let graph = Graph::read(&app)?;
                let base_closure = jit_builder::base_package_closure(&graph, &plan);
                if jit_builder::has_custom_flutter_assets(&graph, &base_closure) {
                    if force_jit == Some(true) {
                        return fail(
                            "jit_release mode does not yet support plugins with custom Flutter assets/fonts/shaders",
                        );
                    }
                    None
                } else {
                    Some(tools)
                }
            }
            None if force_jit == Some(true) => {
                return fail(
                    "jit_release build requested, but libflutter_engine_jit_release.so or Dart kernel tools are missing",
                );
            }
            None => None,
        }
    } else {
        None
    };

    if let Some(tools) = jit_tools {
        return build_jit_release(
            &JitBuildContext {
                store,
                id,
                request,
                plan: &plan,
                candidate: &candidate,
                app: &app,
                output: &output,
                tools: &tools,
            },
            &mut digests,
            progress,
        );
    }

    progress("Preparing the release compiler");
    // The engine these compilers belong to; deniald compares it with the
    // session's only to explain a start that failed.
    let engine = request
        .engine_root
        .join("out")
        .join(request.engine_target)
        .join("libflutter_engine.so");
    let built_for = if engine.exists() {
        Some(digests.digest(&engine)?)
    } else {
        None
    };
    let cache_key = match text(&plan, "compositionKey") {
        Some(composition) => Some(content_key(&Value::Object(object! {
            "format" => 2,
            "composition" => composition,
            "compiler" => compiler_fingerprint(&flutter, request.engine_root, request.engine_target, &mut digests)?,
            "target" => request.engine_target,
            "platform" => request.platform,
        }))),
        None => None,
    };
    let retained = cache_key.as_deref().and_then(|key| lookup(store, key));
    if retained.is_none() {
        progress("Compiling the generated release shell");
        let jobs = std::thread::available_parallelism().map_or(1, |count| count.get());
        let root = display(request.engine_root);
        let target = request.engine_target;
        let platform = request.platform;
        let arguments: Vec<String> = vec![
            "assemble".into(),
            "--verbose".into(),
            format!("--local-engine-src-path={root}"),
            format!("--local-engine={target}"),
            format!("--local-engine-host={target}"),
            "--suppress-analytics".into(),
            format!(
                "--resource-pool-size={}",
                if jobs > 2 { jobs - 2 } else { 1 }
            ),
            format!("--output={}", display(&output)),
            "-dTargetFile=lib/main.dart".into(),
            "-dBuildMode=release".into(),
            format!("-dTargetPlatform={platform}"),
            "-dDartObfuscation=false".into(),
            "-dTrackWidgetCreation=true".into(),
            "-dTreeShakeIcons=true".into(),
            format!("release_bundle_{platform}_assets"),
        ];
        let mut compiler = CompilerProgress::default();
        let mut observe = |line: &str| {
            if let Some(phase) = compiler.observe(line) {
                progress(phase);
            }
        };
        util::run(
            &display(&flutter),
            &arguments,
            Some(&app),
            Some(&mut observe),
        )?;
    } else {
        progress("Reusing a verified desktop bundle");
    }
    progress("Validating and sealing the new bundle");
    let bundle = candidate.join("bundle");
    std::fs::create_dir_all(bundle.join("lib"))?;
    std::fs::create_dir_all(bundle.join("data"))?;
    let from = retained.clone().unwrap_or_else(|| output.clone());
    std::fs::copy(from.join("lib/libapp.so"), bundle.join("lib/libapp.so"))?;
    let assets = match &retained {
        Some(retained) => retained.join("data/flutter_assets"),
        None => output.join("flutter_assets"),
    };
    util::run_args(
        "cp",
        &[
            "-a",
            "--",
            &display(&assets),
            &display(&bundle.join("data/flutter_assets")),
        ],
        None,
    )?;
    let mut manifest = object! {
        "schema" => 1,
        "flutter_generation" => plan.get("flutterGeneration").cloned().unwrap_or(Value::Null),
        "id" => id,
        "mode" => "release",
        "platform" => request.platform,
    };
    if let Some(engine) = built_for {
        manifest.insert("engine_sha256".into(), engine.into());
    }
    manifest.extend(object! {
        "app_sha256" => file_digest(&bundle.join("lib/libapp.so"))?,
        "assets_sha256" => plain_tree_digest(&bundle.join("data/flutter_assets"))?,
        "framework_revision" => obj(plan.get("flutterVersion").unwrap_or(&Value::Null)).get("frameworkRevision").cloned().unwrap_or(Value::Null),
        "source_identity" => plan.get("sourceIdentity").cloned().unwrap_or(Value::Null),
        "pub_lock_sha256" => file_digest(&app.join("pubspec.lock"))?,
    });
    seal_and_record(&SealContext {
        store,
        id,
        plan: &plan,
        bundle: &bundle,
        manifest,
        cache_key: cache_key.as_deref(),
        retained: retained.as_deref(),
    })
}

struct SealContext<'a> {
    store: &'a Store,
    id: &'a str,
    plan: &'a Map,
    bundle: &'a Path,
    manifest: Map,
    cache_key: Option<&'a str>,
    retained: Option<&'a Path>,
}

/// Clears write bits across `root` bottom-up without touching files that are
/// already read-only, so hardlinked `base_shell.dill` inodes keep their ctime.
fn seal_read_only(root: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::symlink_metadata(root).map_err(|error| Error::file(root, &error))?;
    if meta.file_type().is_symlink() {
        return fail(format!("Bundle contains a symlink: {}", root.display()));
    }
    if meta.is_dir() {
        for entry in std::fs::read_dir(root).map_err(|error| Error::file(root, &error))? {
            let entry = entry?;
            seal_read_only(&entry.path())?;
        }
    }
    let mode = meta.permissions().mode();
    if mode & 0o222 != 0 {
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(mode & !0o222))
            .map_err(|error| Error::file(root, &error))?;
    }
    Ok(())
}

/// Writes `denial-plugin-bundle.json`, seals `bundle` read-only, and records
/// the built candidate and cache entry in `store`.
fn seal_and_record(ctx: &SealContext<'_>) -> Result<Map> {
    {
        use std::io::Write;
        let path = ctx.bundle.join("denial-plugin-bundle.json");
        let mut file = std::fs::File::create(&path)?;
        file.write_all(util::pretty(&Value::Object(ctx.manifest.clone())).as_bytes())?;
        file.sync_all()?;
    }
    // deniald loads only a bundle nothing can write to any more.
    seal_read_only(ctx.bundle)?;
    let mut record = object! {
        "id" => ctx.id,
        "status" => "built",
        "bundle" => display(ctx.bundle),
        "manifest" => ctx.manifest.clone(),
    };
    if let Some(key) = ctx.cache_key {
        record.insert("cacheKey".into(), key.into());
    }
    if let Some(retained) = ctx.retained {
        record.insert(
            "reusedFrom".into(),
            retained
                .parent()
                .map(util::name_of)
                .unwrap_or_default()
                .into(),
        );
    }
    ctx.store
        .write(&format!("candidates/{}/build.json", ctx.id), record)?;
    let mut built = ctx.plan.clone();
    built.insert("status".into(), "built".into());
    ctx.store
        .write(&format!("candidates/{}/plan.json", ctx.id), built)?;
    if let Some(key) = ctx.cache_key {
        ctx.store.write(
            &format!("cache/builds/{key}.json"),
            object! {"id" => ctx.id},
        )?;
    }
    Ok(object! {
        "id" => ctx.id,
        "bundle" => display(ctx.bundle),
        "manifest" => ctx.manifest.clone(),
        "reused" => ctx.retained.is_some(),
    })
}

struct JitBuildContext<'a> {
    store: &'a Store,
    id: &'a str,
    request: &'a BuildRequest<'a>,
    plan: &'a Map,
    candidate: &'a Path,
    app: &'a Path,
    output: &'a Path,
    tools: &'a jit_builder::JitTools,
}

fn build_jit_release(
    ctx: &JitBuildContext<'_>,
    digests: &mut DigestCache,
    progress: &dyn Fn(&str),
) -> Result<Map> {
    progress("Preparing the release compiler");
    let use_split = ctx.request.jit_split_supported;
    let cache_key = match text(ctx.plan, "compositionKey") {
        Some(composition) => Some(content_key(&Value::Object(object! {
            "format" => 6,
            "mode" => "jit_release",
            "split" => use_split,
            "composition" => composition,
            "compiler" => jit_builder::jit_compiler_fingerprint(ctx.tools, digests)?,
            "platform" => ctx.request.platform,
        }))),
        None => None,
    };
    let retained = cache_key.as_deref().and_then(|key| lookup(ctx.store, key));
    let bundle = ctx.candidate.join("bundle");
    let (kernel, engine_sha256) = if let Some(retained) = &retained {
        progress("Reusing a verified desktop bundle");
        let dst_assets = bundle.join("data/flutter_assets");
        std::fs::create_dir_all(bundle.join("data"))?;
        jit_builder::copy_assets_preserving_base_link(
            &retained.join("data/flutter_assets"),
            &dst_assets,
        )?;
        let retained_manifest = read_json_map(&retained.join("denial-plugin-bundle.json"))?;
        let kernel = if let Some(base_sha) = text(&retained_manifest, "base_kernel_sha256")
            && dst_assets.join(jit_builder::SPLIT_KERNEL_LIST).is_file()
        {
            jit_builder::CompiledKernel::Split {
                base_kernel_sha256: base_sha.to_owned(),
                delta_kernel_sha256: file_digest(&dst_assets.join("delta.dill"))?,
            }
        } else {
            jit_builder::CompiledKernel::Single {
                kernel_sha256: file_digest(&dst_assets.join("kernel_blob.bin"))?,
            }
        };
        let engine_sha = digests.digest(&ctx.tools.jit_engine)?;
        digests.save()?;
        (kernel, engine_sha)
    } else {
        jit_builder::compile_jit_release(
            &jit_builder::JitCompileContext {
                store: ctx.store,
                tools: ctx.tools,
                plan: ctx.plan,
                app: ctx.app,
                output: ctx.output,
                bundle: &bundle,
                split_kernel: use_split,
            },
            digests,
            progress,
        )?
    };
    progress("Validating and sealing the new bundle");
    let is_split = matches!(kernel, jit_builder::CompiledKernel::Split { .. });
    let mut manifest = object! {
        "schema" => 1,
        "flutter_generation" => ctx.plan.get("flutterGeneration").cloned().unwrap_or(Value::Null),
        "id" => ctx.id,
        "mode" => "jit_release",
        "platform" => ctx.request.platform,
        "engine_sha256" => engine_sha256,
    };
    match kernel {
        jit_builder::CompiledKernel::Single { kernel_sha256 } => {
            manifest.insert("kernel_sha256".into(), kernel_sha256.into());
        }
        jit_builder::CompiledKernel::Split {
            base_kernel_sha256,
            delta_kernel_sha256,
        } => {
            manifest.insert("base_kernel_sha256".into(), base_kernel_sha256.into());
            manifest.insert("delta_kernel_sha256".into(), delta_kernel_sha256.into());
        }
    }
    manifest.extend(object! {
        "assets_sha256" => jit_builder::jit_assets_digest(&bundle.join("data/flutter_assets"), is_split)?,
        "framework_revision" => obj(ctx.plan.get("flutterVersion").unwrap_or(&Value::Null)).get("frameworkRevision").cloned().unwrap_or(Value::Null),
        "source_identity" => ctx.plan.get("sourceIdentity").cloned().unwrap_or(Value::Null),
        "pub_lock_sha256" => file_digest(&ctx.app.join("pubspec.lock"))?,
    });
    seal_and_record(&SealContext {
        store: ctx.store,
        id: ctx.id,
        plan: ctx.plan,
        bundle: &bundle,
        manifest,
        cache_key: cache_key.as_deref(),
        retained: retained.as_deref(),
    })
}

/// Removes old candidate directories outside `protected_ids` beyond the
/// `keep_recent` newest built candidates, and drops dangling `cache/builds/`
/// pointers. Best-effort: never fails an activation.
pub fn prune_candidates(store: &Store, protected_ids: &BTreeSet<String>, keep_recent: usize) {
    let root = store.root.join("candidates");
    let Ok(listing) = std::fs::read_dir(&root) else {
        return;
    };
    let mut ids: Vec<String> = listing
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| util::name_of(&entry.path()))
        .filter(|id| is_word(id))
        .collect();
    // Candidate IDs begin with a microsecond timestamp: descending sort puts newest first.
    ids.sort_by(|a, b| b.cmp(a));

    let mut kept: BTreeSet<String> = protected_ids.clone();
    let mut recent_kept = 0usize;
    for id in &ids {
        if kept.contains(id) {
            continue;
        }
        let is_built = store
            .read(&format!("candidates/{id}/build.json"))
            .ok()
            .and_then(|record| text(&record, "status").map(str::to_owned))
            .as_deref()
            == Some("built");
        if is_built && recent_kept < keep_recent {
            kept.insert(id.clone());
            recent_kept += 1;
        }
    }

    let mut pruned_any = false;
    for id in &ids {
        if !kept.contains(id) {
            util::remove_tree(&root.join(id));
            pruned_any = true;
        }
    }

    if pruned_any && let Ok(cache_entries) = std::fs::read_dir(store.file("cache/builds")) {
        for entry in cache_entries.flatten() {
            let path = entry.path();
            if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                continue;
            }
            let valid = read_json_map(&path)
                .ok()
                .and_then(|record| text(&record, "id").map(str::to_owned))
                .is_some_and(|id| root.join(&id).is_dir());
            if !valid {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_candidates_preserves_protected_and_recent_built_and_cleans_cache() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("state"));
        for id in ["100-1", "200-1", "300-1", "400-1", "500-1", "600-1"] {
            store
                .write(
                    &format!("candidates/{id}/build.json"),
                    object! {"id" => id, "status" => "built"},
                )
                .unwrap();
            store
                .write(&format!("cache/builds/key-{id}.json"), object! {"id" => id})
                .unwrap();
        }
        // Failed / unbuilt candidate older than newest should be pruned.
        store
            .write(
                "candidates/150-1/plan.json",
                object! {"status" => "planned"},
            )
            .unwrap();

        let protected = BTreeSet::from(["100-1".to_owned(), "200-1".to_owned()]);
        prune_candidates(&store, &protected, 2);

        // Kept: protected (100-1, 200-1) + 2 newest built (600-1, 500-1).
        for kept in ["100-1", "200-1", "500-1", "600-1"] {
            assert!(
                store.root.join("candidates").join(kept).is_dir(),
                "expected {kept} kept"
            );
            assert!(
                store
                    .file(&format!("cache/builds/key-{kept}.json"))
                    .is_file()
            );
        }
        // Pruned: 150-1, 300-1, 400-1.
        for gone in ["150-1", "300-1", "400-1"] {
            assert!(
                !store.root.join("candidates").join(gone).exists(),
                "expected {gone} pruned"
            );
        }
        assert!(!store.file("cache/builds/key-300-1.json").exists());
        assert!(!store.file("cache/builds/key-400-1.json").exists());
    }

    #[test]
    fn pruning_sealed_split_candidate_keeps_shared_base_dill_sealed() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("state"));
        let shared_base = store.file("cache/jit-base/k1/base_shell.dill");
        std::fs::create_dir_all(shared_base.parent().unwrap()).unwrap();
        std::fs::write(&shared_base, b"BASE-KERNEL").unwrap();
        std::fs::set_permissions(&shared_base, std::fs::Permissions::from_mode(0o444)).unwrap();

        for id in ["100-1", "200-1"] {
            let assets = store
                .root
                .join("candidates")
                .join(id)
                .join("bundle/data/flutter_assets");
            std::fs::create_dir_all(&assets).unwrap();
            std::fs::hard_link(&shared_base, assets.join("base_shell.dill")).unwrap();
            std::fs::write(assets.join("delta.dill"), b"DELTA").unwrap();
            seal_read_only(&store.root.join("candidates").join(id).join("bundle")).unwrap();
            store
                .write(
                    &format!("candidates/{id}/build.json"),
                    object! {"id" => id, "status" => "built"},
                )
                .unwrap();
        }
        let before = std::fs::metadata(&shared_base).unwrap();
        assert_eq!(before.permissions().mode() & 0o222, 0);

        let protected = BTreeSet::from(["200-1".to_owned()]);
        prune_candidates(&store, &protected, 0);

        assert!(!store.root.join("candidates/100-1").exists());
        let kept_base = store
            .root
            .join("candidates/200-1/bundle/data/flutter_assets/base_shell.dill");
        let after = std::fs::metadata(&kept_base).unwrap();
        assert_eq!(after.ino(), before.ino());
        assert_eq!(after.permissions().mode() & 0o222, 0);
        assert_eq!(after.mtime(), before.mtime());
        assert_eq!(after.mtime_nsec(), before.mtime_nsec());
    }
}
