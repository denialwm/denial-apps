//! Planning: a fresh candidate workspace with snapshots of the SDK and the
//! local plugins, Pub's resolution, discovery and the generated shell. A
//! plan is never edited in place.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::available::Available;
use crate::boundary;
use crate::discovery::{
    Discovery, PackageDiscovery, Runner, TypeId, eligible_packages, merge_packages,
    partition_by_package,
};
use crate::generator::Plan;
use crate::graph::Graph;
use crate::object;
use crate::source::{Kind, Repositories, Source};
use crate::store::{DigestCache, Store, validate_id};
use crate::tools::source_identity;
use crate::util::{
    self, Error, Map, Result, canonical, content_key, display, encode, fail, obj, pretty,
    read_json_map, read_yaml_map, relative, text,
};
use crate::version;

/// The contract the application itself needs a provider of.
pub fn shell_application() -> TypeId {
    TypeId {
        library: "package:denial_flutter_sdk/application.dart".into(),
        name: "ShellApplication".into(),
    }
}

/// Folders and files never copied into a snapshot.
const DISPOSABLE: [&str; 6] = [
    ".git",
    ".dart_tool",
    "build",
    ".flutter-plugins",
    ".flutter-plugins-dependencies",
    "pubspec_overrides.yaml",
];

/// Copies a source tree without generated output, refusing links: a link
/// would read mutable inputs from outside.
pub fn copy_source_tree(source: &Path, destination: &Path, source_root: &Path) -> Result<()> {
    std::fs::create_dir_all(destination).map_err(|error| Error::file(destination, &error))?;
    for entry in std::fs::read_dir(source).map_err(|error| Error::file(source, &error))? {
        let entry = entry?;
        let path = entry.path();
        let name = util::name_of(&path);
        let relative = path.strip_prefix(source_root).unwrap_or(&path);
        if [
            "linux/flutter/ephemeral",
            "windows/flutter/ephemeral",
            "macos/Flutter/ephemeral",
        ]
        .iter()
        .any(|skipped| relative == Path::new(skipped))
            || DISPOSABLE.contains(&name.as_str())
        {
            continue;
        }
        let target = destination.join(&name);
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return fail(format!(
                "Source snapshot contains a symlink: {}",
                path.display()
            ));
        } else if kind.is_dir() {
            copy_source_tree(&path, &target, source_root)?;
        } else if kind.is_file() {
            std::fs::copy(&path, &target).map_err(|error| Error::file(&path, &error))?;
        }
    }
    Ok(())
}

/// Path packages copied into a candidate, each once, with dependencies
/// rewritten to the copies. Dependencies come from pubspecs only.
pub struct Snapshot {
    destination: PathBuf,
    overrides: BTreeMap<String, PathBuf>,
    originals: BTreeMap<String, PathBuf>,
    copies: BTreeMap<String, PathBuf>,
}

impl Snapshot {
    pub fn new(destination: PathBuf, overrides: BTreeMap<String, PathBuf>) -> Self {
        Self {
            destination,
            overrides,
            originals: BTreeMap::new(),
            copies: BTreeMap::new(),
        }
    }

    pub fn copy(&mut self, source: &Path) -> Result<PathBuf> {
        let real = canonical(source)?;
        let mut manifest = read_yaml_map(&real.join("pubspec.yaml"))?;
        let name = text(&manifest, "name").unwrap_or("").to_owned();
        if let Some(replacement) = self.overrides.get(&name).cloned()
            && canonical(&replacement)? != real
        {
            return self.copy(&replacement);
        }
        if let Some(original) = self.originals.get(&name) {
            if *original != real {
                return fail(format!(
                    "Package {name} has conflicting local sources: {} and {}",
                    original.display(),
                    real.display()
                ));
            }
            return Ok(self.copies[&name].clone());
        }
        let target = self.destination.join(&name);
        self.originals.insert(name.clone(), real.clone());
        self.copies.insert(name.clone(), target.clone());
        copy_source_tree(&real, &target, &real)?;
        // Installed sources can be read-only; this private copy is
        // rewritten and receives generated output.
        util::run_args("chmod", &["-R", "u+rwX", "--", &display(&target)], None).map_err(
            |error| Error::new(format!("Cannot prepare writable snapshot {name}: {error}")),
        )?;
        for key in [
            "dev_dependencies",
            "dependency_overrides",
            "workspace",
            "resolution",
        ] {
            manifest.shift_remove(key);
        }
        let mut dependencies = obj(manifest.get("dependencies").unwrap_or(&Value::Null)).clone();
        for (dependency, value) in dependencies.clone() {
            let Some(path) = value.get("path").and_then(Value::as_str) else {
                continue;
            };
            let from = self
                .overrides
                .get(&dependency)
                .cloned()
                .unwrap_or_else(|| util::normalize(&real.join(path)));
            let copied = self.copy(&from)?;
            let mut rewritten = object! {"path" => display(&relative(&copied, &target))};
            if let Some(version) = value.get("version").filter(|version| !version.is_null()) {
                rewritten.insert("version".into(), version.clone());
            }
            dependencies.insert(dependency, Value::Object(rewritten));
        }
        manifest.insert("dependencies".into(), Value::Object(dependencies));
        std::fs::write(
            target.join("pubspec.yaml"),
            pretty(&Value::Object(manifest)),
        )?;
        // A copy never inherits a developer's package configuration, lock or
        // overrides.
        for name in ["pubspec_overrides.yaml", "pubspec.lock"] {
            let _ = std::fs::remove_file(target.join(name));
        }
        Ok(target)
    }
}

/// Whether the saved `selection` asks for the composition `plan` was built
/// from. Built-in plugins move with every release, so their names are the
/// intent; Git and local plugins must keep their source. Resolved Git
/// revisions are plan state, never intent.
pub fn same_composition(selection: &Map, plan: &Map) -> bool {
    let saved = obj(selection.get("roots").unwrap_or(&Value::Null));
    let built = obj(plan.get("roots").unwrap_or(&Value::Null));
    if saved.len() != built.len() {
        return false;
    }
    for (name, value) in saved {
        let Some(used) = built.get(name) else {
            return false;
        };
        let wanted = &value["source"];
        let used = &used["source"];
        if wanted["kind"] == "builtin" && used["kind"] == "builtin" {
            continue;
        }
        let as_map = |value: &Value| Value::Object(obj(value).clone());
        if content_key(&as_map(wanted)) != content_key(&as_map(used)) {
            return false;
        }
    }
    let part =
        |map: &Map, key: &str| Value::Object(obj(map.get(key).unwrap_or(&Value::Null)).clone());
    content_key(&part(selection, "selections")) == content_key(&part(plan, "selections"))
        && content_key(&part(selection, "ordering")) == content_key(&part(plan, "ordering"))
}

pub struct Planner<'a> {
    pub store: &'a Store,
    pub repositories: &'a Repositories,
}

pub struct PlanRequest<'a> {
    /// The installed source template, or a development checkout read as it
    /// is now.
    pub runtime: &'a Path,
    pub flutter: &'a Path,
    /// Given before every Flutter command.
    pub flutter_arguments: &'a [String],
    pub candidate: &'a str,
    pub update: bool,
    /// Plans that earlier candidate's composition, not the saved selection,
    /// for the installed release: its roots, provider choices, Pub lock and
    /// Git revisions. It never fetches newer revisions.
    pub rebuild_of: Option<&'a str>,
    /// `DENIAL_SDK_PATH`: another folder holding the two SDK packages.
    pub sdk_root: Option<&'a Path>,
}

impl Planner<'_> {
    pub fn plan(&self, request: &PlanRequest, progress: &dyn Fn(&str)) -> Result<Map> {
        validate_id(request.candidate)?;
        if let Some(base) = request.rebuild_of {
            validate_id(base)?;
            if request.update {
                return fail(
                    "A rebuild restores the confirmed plugin revisions; update separately",
                );
            }
        }
        let store = self.store;
        let candidate = store.root.join("candidates").join(request.candidate);
        if candidate.exists() {
            return fail("Candidate already exists; plans are never edited in place");
        }
        let selection = store.selection()?;
        let base = match request.rebuild_of {
            Some(base) => Some(store.read(&format!("candidates/{base}/plan.json"))?),
            None => None,
        };
        if base
            .as_ref()
            .is_some_and(|base| !base.get("roots").is_some_and(Value::is_object))
        {
            return fail(
                "The plugins that were running can no longer be rebuilt. Open Plugins and apply your selection again.",
            );
        }
        std::fs::create_dir_all(&candidate)?;
        // What to compose: the saved selection, or the confirmed composition
        // a Denial update left behind.
        let intent = base.as_ref().unwrap_or(&selection);
        let roots = obj(intent.get("roots").unwrap_or(&Value::Null)).clone();
        let selections = obj(intent.get("selections").unwrap_or(&Value::Null)).clone();
        let ordering = obj(intent.get("ordering").unwrap_or(&Value::Null)).clone();
        let runtime_text = display(request.runtime);
        let mut builtins = BTreeMap::new();
        for entry in (Available {
            store,
            repositories: self.repositories,
        })
        .builtins(Some(&runtime_text))?
        {
            builtins.insert(
                text(&entry, "name").unwrap_or("").to_owned(),
                Source::from_json(&entry["source"])?,
            );
        }
        let previous_plan = match request.rebuild_of {
            Some(base) => object! {"id" => base},
            None => store.read("last-plan.json")?,
        };
        let previous_metadata = match text(&previous_plan, "id") {
            Some(id) => store.read(&format!("candidates/{id}/plan.json"))?,
            None => Map::new(),
        };
        let previous_roots = obj(previous_metadata.get("roots").unwrap_or(&Value::Null)).clone();
        let sdk_folder = request
            .sdk_root
            .map(Path::to_path_buf)
            .unwrap_or_else(|| request.runtime.join("packages"));
        let mut sdk_sources = BTreeMap::new();
        for name in ["denial_sdk", "denial_flutter_sdk"] {
            let folder = sdk_folder.join(name);
            let manifest = folder.join("pubspec.yaml");
            if !manifest.exists() || text(&read_yaml_map(&manifest)?, "name") != Some(name) {
                return fail(format!(
                    "SDK source must contain denial_sdk and denial_flutter_sdk packages: {}",
                    request.sdk_root.unwrap_or(request.runtime).display()
                ));
            }
            sdk_sources.insert(name.to_owned(), folder);
        }
        let mut snapshot = Snapshot::new(candidate.join("packages"), sdk_sources.clone());
        progress("Snapshotting the matching runtime and public SDKs");
        let sdk = snapshot.copy(&sdk_sources["denial_sdk"])?;
        let flutter_sdk = snapshot.copy(&sdk_sources["denial_flutter_sdk"])?;
        let app = candidate.join("app");
        std::fs::create_dir_all(&app)?;
        let path_to =
            |target: &Path| Value::Object(object! {"path" => display(&relative(target, &app))});
        let mut dependencies = object! {
            "flutter" => object! {"sdk" => "flutter"},
            "denial_sdk" => path_to(&sdk),
            "denial_flutter_sdk" => path_to(&flutter_sdk),
        };
        let mut resolved_roots = Map::new();
        for (name, previous) in &roots {
            let mut source = Source::from_json(&previous["source"])?;
            if source.kind == Kind::Builtin {
                // A built-in comes back by name, from the installed release.
                source = match builtins.get(name) {
                    Some(installed) => installed.clone(),
                    None => {
                        return fail(format!(
                            "{name} is not provided by this installed runtime; remove it or choose another plugin"
                        ));
                    }
                };
            }
            let retained = match previous_roots.get(name) {
                Some(prior) if encode(&prior["source"]) == encode(&previous["source"]) => {
                    prior["revision"].as_str().map(str::to_owned)
                }
                _ => previous["revision"].as_str().map(str::to_owned),
            };
            progress(&format!("Resolving {name}"));
            let pinned = if request.update || source.kind != Kind::Git {
                None
            } else {
                retained.as_deref()
            };
            let resolved = self.repositories.resolve(&source, pinned)?;
            if &resolved.name != name {
                return fail(format!(
                    "{name} now declares {}; select it explicitly as a new package",
                    resolved.name
                ));
            }
            resolved_roots.insert(name.clone(), Value::Object(resolved.to_json()));
            if source.kind == Kind::Git {
                dependencies.insert(
                    name.clone(),
                    Value::Object(object! {"git" => object! {
                        "url" => source.location.clone(),
                        "path" => source.path.clone(),
                        "ref" => resolved.revision.clone(),
                    }}),
                );
            } else {
                let copied = snapshot.copy(Path::new(&resolved.directory))?;
                dependencies.insert(name.clone(), path_to(&copied));
            }
        }
        let sdk_manifest = read_yaml_map(&flutter_sdk.join("pubspec.yaml"))?;
        let manifest = object! {
            "name" => "denial_generated_shell",
            "publish_to" => "none",
            "version" => "0.0.0",
            "environment" => sdk_manifest.get("environment").cloned().unwrap_or(Value::Null),
            "dependencies" => dependencies,
            "flutter" => object! {"uses-material-design" => true},
            "dependency_overrides" => object! {
                "denial_sdk" => path_to(&sdk),
                "denial_flutter_sdk" => path_to(&flutter_sdk),
            },
        };
        std::fs::write(
            app.join("pubspec.yaml"),
            pretty(&Value::Object(manifest.clone())),
        )?;
        if !request.update
            && let Some(id) = text(&previous_plan, "id")
        {
            let old = store.file(&format!("candidates/{id}/app/pubspec.lock"));
            if old.exists() {
                std::fs::copy(&old, app.join("pubspec.lock"))?;
            }
        }
        progress("Resolving packages with Pub");
        let flutter = display(request.flutter);
        resolve_pub(
            request.flutter,
            request.flutter_arguments,
            &app,
            request.update,
        )?;
        let graph = Graph::read(&app)?;
        boundary::validate(&graph)?;
        validate_sdk_constraints(
            &graph,
            &[("denial_sdk", &sdk), ("denial_flutter_sdk", &flutter_sdk)],
        )?;
        // Each resolved package is read once for planning, discovery reuse
        // and build provenance. A new workspace path is not new input.
        let mut digests = DigestCache::new(store);
        let mut package_digests = Map::new();
        for package in &graph.packages {
            if package.name == graph.application {
                continue;
            }
            let digest = if util::is_within(&candidate, &package.root) {
                util::plain_tree_digest(&package.root)?
            } else {
                digests.tree(&package.root, &[])?
            };
            package_digests.insert(package.name.clone(), digest.into());
        }
        let configuration = read_json_map(&app.join(".dart_tool/package_config.json"))?;
        let mut languages = Map::new();
        for item in util::list(&configuration, "packages") {
            if let Some(name) = item["name"].as_str()
                && graph.package(name).is_some()
            {
                languages.insert(
                        name.to_owned(),
                        Value::Object(object! {
                            "languageVersion" => item.get("languageVersion").cloned().unwrap_or(Value::Null),
                            "packageUri" => item.get("packageUri").cloned().unwrap_or(Value::Null),
                        }),
                    );
            }
        }
        let runner = Runner::new(request.runtime, request.flutter, store.file("cache"))?;
        let sdk_path = runner.sdk();
        let script_identity = runner.identity()?;
        let sdk_version = std::fs::read_to_string(sdk_path.join("version"))
            .map_err(|error| Error::file(&sdk_path, &error))?;
        let sdk_libraries = digests.tree(&sdk_path.join("lib"), &[])?;
        let discovery_key = content_key(&Value::Object(object! {
            "format" => 4,
            "script" => script_identity.clone(),
            "packages" => package_digests.clone(),
            "languages" => languages.clone(),
            "chains" => graph.chains.iter().map(|(name, chain)| (name.clone(), Value::from(chain.clone()))).collect::<Map>(),
            "sdkVersion" => sdk_version.clone(),
            "sdkLibraries" => sdk_libraries.clone(),
        }));
        digests.save()?;
        let cached = store
            .read(&format!("cache/discovery/{discovery_key}.json"))
            .ok()
            .and_then(|record| record.get("discovery").cloned())
            .and_then(|value| Discovery::from_json(&value).ok());
        let discovery = match cached {
            Some(discovery) => {
                progress("Reusing checked plugin contributions");
                discovery
            }
            None => discover_with_package_cache(
                store,
                &runner,
                &graph,
                &DiscoveryInputs {
                    runtime: request.runtime,
                    script_identity: &script_identity,
                    sdk_version: &sdk_version,
                    sdk_libraries: &sdk_libraries,
                    package_digests: &package_digests,
                    languages: &languages,
                    discovery_key: &discovery_key,
                },
                progress,
            )?,
        };
        for root in roots.keys() {
            if !discovery.plugins.contains(root) {
                return fail(format!(
                    "{root} contains no resolved @Plugin contribution library"
                ));
            }
        }
        let chosen: BTreeMap<String, String> = selections
            .iter()
            .map(|(key, value)| (key.clone(), value.as_str().unwrap_or("").to_owned()))
            .collect();
        let ordered: BTreeMap<String, Vec<String>> = ordering
            .iter()
            .map(|(key, value)| {
                (
                    key.clone(),
                    util::strings(value.as_array().map(Vec::as_slice).unwrap_or(&[])),
                )
            })
            .collect();
        let generated =
            Plan::resolve(&discovery, &chosen, &ordered, &[shell_application()])?.generate();
        let lib = app.join("lib");
        std::fs::create_dir_all(&lib)?;
        std::fs::write(lib.join("composition.g.dart"), &generated.source)?;
        let main = format!(
            "import 'package:denial_flutter_sdk/shell.dart';\nimport 'composition.g.dart' as composition;\nFuture<void> main() async {{\n  await runDenialShell(shell: composition.{}.single.createShell());\n}}\n",
            generated
                .contracts
                .get(&shell_application())
                .cloned()
                .unwrap_or_default()
        );
        std::fs::write(lib.join("main.dart"), &main)?;
        let marker = request.runtime.join(".denial-ui-source.json");
        let generation = if marker.exists() {
            read_json_map(&marker)?
                .get("flutter_generation")
                .cloned()
                .unwrap_or(Value::Null)
        } else {
            let compositor =
                std::fs::read_to_string(request.runtime.join("compositor/core/src/lib.rs"))
                    .unwrap_or_default();
            compositor
                .split("FLUTTER_ENGINE_ABI: &str = \"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .map_or(Value::Null, Value::from)
        };
        let lock = request
            .runtime
            .join("prebuilt/flutter-engine/SOURCE_LOCK.json");
        let flutter_version = read_flutter_version(request.flutter, request.flutter_arguments)?;
        let unchanged = base
            .as_ref()
            .is_none_or(|base| same_composition(&selection, base));
        let mut metadata = object! {
            "flutterGeneration" => generation,
            "id" => request.candidate,
            // A rebuild of what is saved leaves nothing pending; a different
            // saved selection stays pending for Apply.
            "selectionRevision" => if unchanged { selection.get("revision").cloned().unwrap_or(Value::Null) } else { Value::Null },
        };
        if let Some(base) = request.rebuild_of {
            metadata.insert("rebuildOf".into(), base.into());
        }
        metadata.extend(object! {
            "roots" => resolved_roots,
            "selections" => selections.clone(),
            "ordering" => ordering.clone(),
            "discovery" => discovery.to_json(),
            "developmentSdk" => request.sdk_root.is_some(),
        });
        if let Some(sdk_root) = request.sdk_root {
            metadata.insert("sdkOverride".into(), display(sdk_root).into());
        }
        metadata.extend(object! {
            "runtimeRoot" => display(&util::absolute(request.runtime)),
            // What the installed Denial must be for this composition to
            // load: the packaged release, or this checkout.
            "sourceIdentity" => source_identity(request.runtime)?,
        });
        if lock.exists() {
            metadata.insert(
                "engineSourceLock".into(),
                Value::Object(read_json_map(&lock)?),
            );
        }
        metadata.extend(object! {
            "flutter" => flutter.clone(),
            "flutterVersion" => flutter_version.clone(),
            "status" => "planned",
        });
        let composition_key = content_key(&Value::Object(object! {
            "format" => 1,
            "discoveryKey" => discovery_key,
            "manifest" => manifest,
            "lock" => read_yaml_map(&app.join("pubspec.lock"))?,
            "generated" => generated.source.clone(),
            "main" => main,
            "sourceIdentity" => metadata["sourceIdentity"].clone(),
            "engineSourceLock" => metadata.get("engineSourceLock").cloned().unwrap_or(Value::Null),
            "framework" => flutter_version["frameworkRevision"].clone(),
            "selections" => selections,
            "ordering" => ordering,
        }));
        metadata.insert("compositionKey".into(), composition_key.into());
        store.write(
            &format!("candidates/{}/plan.json", request.candidate),
            metadata.clone(),
        )?;
        store.write("last-plan.json", object! {"id" => request.candidate})?;
        Ok(metadata)
    }
}

/// Every package's SDK constraints hold for the SDK snapshot; overrides
/// never bypass them.
fn validate_sdk_constraints(graph: &Graph, sdks: &[(&str, &Path)]) -> Result<()> {
    for package in &graph.packages {
        let dependencies = obj(package.pubspec.get("dependencies").unwrap_or(&Value::Null));
        for (sdk, folder) in sdks {
            let requested = match dependencies.get(*sdk) {
                Some(Value::String(constraint)) => Some(constraint.clone()),
                Some(Value::Object(spec)) => text(spec, "version").map(str::to_owned),
                _ => None,
            };
            let Some(requested) = requested else { continue };
            let version_text = text(&read_yaml_map(&folder.join("pubspec.yaml"))?, "version")
                .unwrap_or("")
                .to_owned();
            let version = version::parse_version(&version_text)?;
            if !version::allows(&requested, &version)? {
                return fail(format!(
                    "{} requires {sdk} {requested}; selected SDK is {version}. Overrides cannot bypass API constraints.",
                    package.name
                ));
            }
        }
    }
    Ok(())
}

/// Resolves the generated workspace's Pub graph. When not explicitly updating,
/// invokes the SDK's `dart pub get --offline` directly (skipping the `flutter`
/// CLI wrapper and network round-trips), falling back to online `flutter pub`
/// whenever a dependency is not yet in the local pub cache.
fn resolve_pub(
    flutter: &Path,
    flutter_arguments: &[String],
    app: &Path,
    update: bool,
) -> Result<()> {
    if !update && let Some(flutter_root) = flutter_sdk_root(flutter) {
        let dart = flutter_root.join("bin/cache/dart-sdk/bin/dart");
        if dart.is_file() {
            let root_text = display(&flutter_root);
            let args = vec!["pub".into(), "get".into(), "--offline".into()];
            let env = [
                ("FLUTTER_ROOT", root_text.as_str()),
                ("PUB_ENVIRONMENT", "flutter_cli:get"),
            ];
            if util::run_env(&display(&dart), &args, Some(app), &env, None).is_ok()
                && app.join(".dart_tool/package_config.json").is_file()
                && app.join("pubspec.lock").is_file()
            {
                return Ok(());
            }
        }
    }
    let flutter = display(flutter);
    let mut arguments = flutter_arguments.to_vec();
    arguments.push("pub".into());
    arguments.push(if update { "upgrade" } else { "get" }.into());
    util::run(&flutter, &arguments, Some(app), None)?;
    Ok(())
}

/// Reads the Flutter SDK version record directly from
/// `bin/cache/flutter.version.json` when available, avoiding a `flutter
/// --version --machine` subprocess on every apply.
fn read_flutter_version(flutter: &Path, flutter_arguments: &[String]) -> Result<Value> {
    if let Some(flutter_root) = flutter_sdk_root(flutter) {
        let version_file = flutter_root.join("bin/cache/flutter.version.json");
        if version_file.is_file()
            && let Ok(map) = read_json_map(&version_file)
            && text(&map, "frameworkRevision").is_some_and(|rev| !rev.is_empty())
        {
            return Ok(Value::Object(map));
        }
    }
    let mut version_arguments = flutter_arguments.to_vec();
    version_arguments.push("--version".into());
    version_arguments.push("--machine".into());
    serde_json::from_str(&util::run(
        &display(flutter),
        &version_arguments,
        None,
        None,
    )?)
    .map_err(|error| Error::new(format!("Flutter did not say its version: {error}")))
}

fn flutter_sdk_root(flutter: &Path) -> Option<PathBuf> {
    let real = canonical(flutter).ok()?;
    Some(real.parent()?.parent()?.to_path_buf())
}

struct DiscoveryInputs<'a> {
    runtime: &'a Path,
    script_identity: &'a str,
    sdk_version: &'a str,
    sdk_libraries: &'a str,
    package_digests: &'a Map,
    languages: &'a Map,
    discovery_key: &'a str,
}

fn prebuilt_discovery_dirs(runtime: &Path) -> Vec<PathBuf> {
    [
        runtime
            .parent()
            .map(|parent| parent.join("jit-base/discovery-pkg")),
        Some(runtime.join("jit-base/discovery-pkg")),
        Some(PathBuf::from(
            "/usr/lib/denial/plugin-build-kit/jit-base/discovery-pkg",
        )),
    ]
    .into_iter()
    .flatten()
    .filter(|dir| dir.is_dir())
    .collect()
}

/// Resolves typed plugin contributions using a per-package cache so toggling,
/// removing, or reusing unchanged plugins avoids re-running Dart's analyzer.
fn discover_with_package_cache(
    store: &Store,
    runner: &Runner,
    graph: &Graph,
    inputs: &DiscoveryInputs<'_>,
    progress: &dyn Fn(&str),
) -> Result<Discovery> {
    let eligible = eligible_packages(graph)?;
    let seed_dirs = prebuilt_discovery_dirs(inputs.runtime);
    let mut pkg_keys = BTreeMap::new();
    let mut parts: BTreeMap<String, PackageDiscovery> = BTreeMap::new();
    let mut uncached = BTreeSet::new();

    for name in &eligible {
        let closure = graph.dependency_closure([name.clone()]);
        let mut closure_digests = Map::new();
        let mut closure_languages = Map::new();
        for dep in &closure {
            if let Some(digest) = inputs.package_digests.get(dep) {
                closure_digests.insert(dep.clone(), digest.clone());
            }
            if let Some(language) = inputs.languages.get(dep) {
                closure_languages.insert(dep.clone(), language.clone());
            }
        }
        let pkg_key = content_key(&Value::Object(object! {
            "format" => 1,
            "package" => name.clone(),
            "script" => inputs.script_identity,
            "sdkVersion" => inputs.sdk_version,
            "sdkLibraries" => inputs.sdk_libraries,
            "packages" => closure_digests,
            "languages" => closure_languages,
        }));
        let hit = store
            .read(&format!("cache/discovery-pkg/{pkg_key}.json"))
            .ok()
            .and_then(|record| record.get("package").cloned())
            .and_then(|value| PackageDiscovery::from_json(&value).ok())
            .or_else(|| {
                seed_dirs.iter().find_map(|dir| {
                    let record = read_json_map(&dir.join(format!("{pkg_key}.json"))).ok()?;
                    PackageDiscovery::from_json(record.get("package")?).ok()
                })
            });
        pkg_keys.insert(name.clone(), pkg_key);
        match hit {
            Some(part) => {
                parts.insert(name.clone(), part);
            }
            None => {
                uncached.insert(name.clone());
            }
        }
    }

    if uncached.is_empty() {
        progress("Reusing checked plugin contributions");
    } else {
        progress("Discovering typed plugin contributions");
        let fresh = runner.discover_subset(graph, &uncached, progress)?;
        for (name, part) in partition_by_package(&fresh, &uncached) {
            if let Some(pkg_key) = pkg_keys.get(&name) {
                let _ = store.write(
                    &format!("cache/discovery-pkg/{pkg_key}.json"),
                    object! {"package" => part.to_json()},
                );
            }
            parts.insert(name, part);
        }
    }

    let discovery = match merge_packages(&parts, graph.chains.clone()) {
        Ok(merged) => merged,
        Err(_) => {
            progress("Discovering typed plugin contributions");
            runner.discover(graph, progress)?
        }
    };
    store.write(
        &format!("cache/discovery/{}.json", inputs.discovery_key),
        object! {"discovery" => discovery.to_json()},
    )?;
    Ok(discovery)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_cached_flutter_version_without_running_flutter() {
        let dir = tempfile::tempdir().unwrap();
        let flutter = dir.path().join("bin/flutter");
        let version_file = dir.path().join("bin/cache/flutter.version.json");
        std::fs::create_dir_all(version_file.parent().unwrap()).unwrap();
        std::fs::write(&flutter, "#!/bin/sh\nexit 99\n").unwrap();
        std::fs::write(
            &version_file,
            r#"{"frameworkRevision":"abc123","frameworkVersion":"3.50.3"}"#,
        )
        .unwrap();
        let version = read_flutter_version(&flutter, &[]).unwrap();
        assert_eq!(version["frameworkRevision"], "abc123");
    }
}
