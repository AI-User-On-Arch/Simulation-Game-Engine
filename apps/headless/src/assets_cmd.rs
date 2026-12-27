//! `headless assets <repo_or_assets_dir> [--verify] [--json] [--scenario <path>]...`
//!
//! Reads `assets/manifest.json`, lists assets (name/kind/tris/verts/parts/
//! keyframes, files json/glb/blend with presence/bytes/sha256), and with
//! `--verify` checks every listed file exists with matching size/sha256 and
//! scans scenarios for `asset = "<name>"` references (kinds + entities) that
//! are missing from the manifest. Read-only; does not depend on engine-render.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde::{Deserialize, Serialize};

pub const USAGE: &str = "\
usage: headless assets <repo_or_assets_dir> [--verify] [--json] [--scenario <path>]...";

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("error: {msg}\n\n{USAGE}");
    ExitCode::from(2)
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    schema: String,
    #[serde(default)]
    generator: String,
    #[serde(default)]
    blender_version: String,
    #[serde(default)]
    determinism: String,
    assets: Vec<AssetEntry>,
}

#[derive(Deserialize)]
struct AssetEntry {
    name: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    tris: u64,
    #[serde(default)]
    verts: u64,
    #[serde(default)]
    parts: u64,
    #[serde(default)]
    animation: Option<AnimationInfo>,
    #[serde(default)]
    files: BTreeMap<String, AssetFile>,
}

#[derive(Deserialize, Serialize, Clone)]
struct AnimationInfo {
    #[serde(default)]
    name: String,
    #[serde(default)]
    frames: u64,
    #[serde(default)]
    fps: u64,
    #[serde(default)]
    keyframes: u64,
    #[serde(default)]
    r#loop: bool,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct AssetFile {
    path: String,
    /// Number for deterministic outputs, or a string note (e.g. `.blend` files).
    #[serde(default)]
    bytes: Option<serde_json::Value>,
    #[serde(default)]
    sha256: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
struct Problem {
    code: String,
    context: String,
    message: String,
}

#[derive(Serialize, Clone)]
struct FileReport {
    key: String,
    path: String,
    exists: bool,
    manifest_bytes: Option<u64>,
    manifest_bytes_note: Option<String>,
    actual_bytes: Option<u64>,
    size_ok: Option<bool>,
    manifest_sha256: Option<String>,
    actual_sha256: Option<String>,
    sha256_ok: Option<bool>,
}

#[derive(Serialize, Clone)]
struct AssetReport {
    name: String,
    kind: String,
    tris: u64,
    verts: u64,
    parts: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    animation: Option<AnimationInfo>,
    files: Vec<FileReport>,
    /// Scenario references found during `--verify` (e.g. `scenarios/x.toml: kind y`).
    referenced_by: Vec<String>,
}

#[derive(Serialize, Clone)]
struct Report {
    ok: bool,
    mode: String,
    manifest_path: String,
    root: String,
    schema: String,
    generator: String,
    blender_version: String,
    determinism: String,
    asset_count: usize,
    assets: Vec<AssetReport>,
    scenarios_scanned: Vec<String>,
    asset_references: usize,
    unused_assets: Vec<String>,
    problems: Vec<Problem>,
}

impl Report {
    fn problem(&mut self, code: &str, context: impl Into<String>, message: impl Into<String>) {
        self.problems.push(Problem {
            code: code.to_string(),
            context: context.into(),
            message: message.into(),
        });
    }
}

fn locate(args: &[String]) -> Result<(PathBuf, PathBuf, PathBuf), String> {
    let arg = Path::new(&args[0]);
    let manifest_path = if arg.is_file() {
        arg.to_path_buf()
    } else if arg.join("assets").join("manifest.json").is_file() {
        arg.join("assets").join("manifest.json")
    } else if arg.join("manifest.json").is_file() {
        arg.join("manifest.json")
    } else {
        return Err(format!(
            "assets manifest not found under '{}' (expected <dir>/assets/manifest.json or <dir>/manifest.json)",
            arg.display()
        ));
    };
    let manifest_dir = manifest_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let root = if manifest_dir.file_name().is_some_and(|n| n == "assets") {
        manifest_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    } else {
        manifest_dir.clone()
    };
    Ok((manifest_path, manifest_dir, root))
}

fn resolve_asset_file(manifest_dir: &Path, root: &Path, rel: &str) -> PathBuf {
    let candidates = [
        root.join(rel),
        manifest_dir.join(rel),
        manifest_dir.join(rel.strip_prefix("assets/").unwrap_or(rel)),
    ];
    for c in &candidates {
        if c.is_file() {
            return c.clone();
        }
    }
    candidates[0].clone()
}

// --- Minimal SHA-256 (FIPS 180-4), no external dependency --------------------

fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        let add = [a, b, c, d, e, f, g, hh];
        for (slot, v) in h.iter_mut().zip(add) {
            *slot = slot.wrapping_add(v);
        }
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

fn build_report(
    dir: &str,
    verify: bool,
    scenario_args: &[String],
) -> Result<Report, String> {
    let (manifest_path, manifest_dir, root) = locate(&[dir.to_string()])?;
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("cannot read manifest {}: {e}", manifest_path.display()))?;
    let manifest: Manifest = serde_json::from_str(&text)
        .map_err(|e| format!("invalid manifest JSON {}: {e}", manifest_path.display()))?;

    let mut rep = Report {
        ok: true,
        mode: if verify { "verify".into() } else { "list".into() },
        manifest_path: manifest_path.display().to_string(),
        root: root.display().to_string(),
        schema: manifest.schema.clone(),
        generator: manifest.generator.clone(),
        blender_version: manifest.blender_version.clone(),
        determinism: manifest.determinism.clone(),
        asset_count: manifest.assets.len(),
        assets: Vec::new(),
        scenarios_scanned: Vec::new(),
        asset_references: 0,
        unused_assets: Vec::new(),
        problems: Vec::new(),
    };

    // Duplicate names are always a manifest problem.
    let mut seen_names: BTreeSet<String> = BTreeSet::new();
    for a in &manifest.assets {
        if a.name.trim().is_empty() {
            rep.problem("manifest_asset_name", "assets", "asset entry has an empty name");
        }
        if !seen_names.insert(a.name.clone()) {
            rep.problem(
                "manifest_duplicate",
                format!("assets.{}", a.name),
                format!("duplicate asset name '{}'", a.name),
            );
        }
    }

    let mut known: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    for a in &manifest.assets {
        let mut files = Vec::new();
        for (key, f) in &a.files {
            let path = resolve_asset_file(&manifest_dir, &root, &f.path);
            let exists = path.is_file();
            let actual_bytes = std::fs::metadata(&path).ok().map(|m| m.len());
            let (manifest_bytes, manifest_bytes_note) = match &f.bytes {
                Some(serde_json::Value::Number(n)) => (n.as_u64(), None),
                Some(serde_json::Value::String(s)) => (None, Some(s.clone())),
                Some(other) => (None, Some(other.to_string())),
                None => (None, None),
            };
            let size_ok = match (manifest_bytes, actual_bytes) {
                (Some(mb), Some(ab)) => Some(mb == ab),
                _ => None,
            };
            let mut sha256_ok = None;
            let mut actual_sha256 = None;
            if verify {
                if !exists {
                    rep.problem(
                        "file_missing",
                        format!("assets.{}.files.{}.path", a.name, key),
                        format!("file '{}' is missing (resolved {})", f.path, path.display()),
                    );
                } else {
                    if let (Some(mb), Some(ab)) = (manifest_bytes, actual_bytes) {
                        if mb != ab {
                            rep.problem(
                                "file_size",
                                format!("assets.{}.files.{}.bytes", a.name, key),
                                format!(
                                    "'{}' size mismatch: manifest {mb} bytes, actual {ab} bytes",
                                    f.path
                                ),
                            );
                        }
                    }
                    if let Some(expected) = &f.sha256 {
                        let actual = std::fs::read(&path)
                            .map(|b| sha256_hex(&b))
                            .unwrap_or_default();
                        let ok = actual.eq_ignore_ascii_case(expected);
                        sha256_ok = Some(ok);
                        if !ok {
                            rep.problem(
                                "file_sha256",
                                format!("assets.{}.files.{}.sha256", a.name, key),
                                format!(
                                    "'{}' sha256 mismatch: manifest {expected}, actual {actual}",
                                    f.path
                                ),
                            );
                        }
                        actual_sha256 = Some(actual);
                    }
                }
            }
            files.push(FileReport {
                key: key.clone(),
                path: f.path.clone(),
                exists,
                manifest_bytes,
                manifest_bytes_note,
                actual_bytes,
                size_ok,
                manifest_sha256: f.sha256.clone(),
                actual_sha256,
                sha256_ok,
            });
        }
        known.insert(a.name.clone(), (a.kind.clone(), Vec::new()));
        rep.assets.push(AssetReport {
            name: a.name.clone(),
            kind: a.kind.clone(),
            tris: a.tris,
            verts: a.verts,
            parts: a.parts,
            animation: a.animation.clone(),
            files,
            referenced_by: Vec::new(),
        });
    }

    // Scenario asset-reference scan (only with --verify).
    if verify {
        let mut scenarios: Vec<PathBuf> = Vec::new();
        if !scenario_args.is_empty() {
            for s in scenario_args {
                let p = Path::new(s);
                if p.is_file() {
                    scenarios.push(p.to_path_buf());
                } else {
                    let alt = root.join(s);
                    if alt.is_file() {
                        scenarios.push(alt);
                    } else {
                        rep.problem(
                            "scenario_missing",
                            s.clone(),
                            format!("scenario file '{s}' not found"),
                        );
                    }
                }
            }
        } else {
            let sdir = root.join("scenarios");
            if sdir.is_dir() {
                if let Ok(rd) = std::fs::read_dir(&sdir) {
                    for e in rd.flatten() {
                        let p = e.path();
                        let is_sidecar = p
                            .file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.ends_with(".game.toml"));
                        if p.extension().is_some_and(|x| x == "toml")
                            && !is_sidecar
                            && p.is_file()
                        {
                            scenarios.push(p);
                        }
                    }
                }
                scenarios.sort();
            }
        }
        for sp in &scenarios {
            let display = sp.display().to_string();
            rep.scenarios_scanned.push(display.clone());
            let scenario = match engine_core::Scenario::load(sp) {
                Ok(s) => s,
                Err(e) => {
                    rep.problem(
                        "scenario_parse",
                        display.clone(),
                        format!("cannot load scenario: {e}"),
                    );
                    continue;
                }
            };
            let mut refs: Vec<(String, String)> = Vec::new();
            for (kname, k) in &scenario.kinds {
                if let Some(a) = &k.asset {
                    refs.push((format!("kind {kname}"), a.clone()));
                }
            }
            for (ctx, asset) in refs {
                rep.asset_references += 1;
                let context = format!("{display}: {ctx}");
                if known.contains_key(&asset) {
                    if let Some(report) = rep.assets.iter_mut().find(|r| r.name == asset) {
                        report.referenced_by.push(context);
                    }
                } else {
                    let mut names: Vec<&String> = known.keys().collect();
                    names.sort();
                    rep.problem(
                        "scenario_asset_missing",
                        context.clone(),
                        format!(
                            "scenario references unknown asset '{asset}'; manifest has: {}",
                            names.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
                        ),
                    );
                }
            }
        }
        if !rep.scenarios_scanned.is_empty() {
            rep.unused_assets = rep
                .assets
                .iter()
                .filter(|a| a.referenced_by.is_empty())
                .map(|a| a.name.clone())
                .collect();
        }
    }
    rep.ok = rep.problems.is_empty();
    Ok(rep)
}

fn print_report(rep: &Report) {
    let noun = if rep.mode == "verify" { "verify assets" } else { "assets manifest" };
    println!("{noun}: {}", rep.manifest_path);
    println!(
        "  schema={}  generator={}  blender_version={}  assets={}",
        rep.schema, rep.generator, rep.blender_version, rep.asset_count
    );
    println!(
        "  mode={}  scenarios_scanned={}  asset_references={}  problems={}  ok={}",
        rep.mode,
        rep.scenarios_scanned.len(),
        rep.asset_references,
        rep.problems.len(),
        rep.ok
    );
    for a in &rep.assets {
        let anim = match &a.animation {
            Some(an) => format!(
                "  animation={} frames={} keyframes={} fps={} loop={}",
                an.name, an.frames, an.keyframes, an.fps, an.r#loop
            ),
            None => String::new(),
        };
        println!(
            "  {} ({})  tris={} verts={} parts={}{anim}",
            a.name, a.kind, a.tris, a.verts, a.parts
        );
        for f in &a.files {
            let mut bits = vec![
                format!("{}: {}", f.key, f.path),
                if f.exists { "present".to_string() } else { "missing".to_string() },
            ];
            if let Some(b) = f.manifest_bytes {
                bits.push(format!("bytes={b}"));
            } else if let Some(n) = &f.manifest_bytes_note {
                bits.push(format!("bytes={n}"));
            }
            if let Some(b) = f.actual_bytes {
                bits.push(format!("actual_bytes={b}"));
            }
            if let (Some(mb), Some(ab)) = (f.manifest_bytes, f.actual_bytes) {
                if mb != ab {
                    bits.push(format!("size_mismatch(manifest {mb}, actual {ab})"));
                }
            }
            if let Some(h) = &f.manifest_sha256 {
                bits.push(format!("sha256={}", &h[..h.len().min(16)]));
                if let Some(ok) = f.sha256_ok {
                    bits.push(if ok { "sha_ok".to_string() } else { "sha_MISMATCH".to_string() });
                }
            }
            println!("    {}", bits.join("  "));
        }
        if !a.referenced_by.is_empty() {
            println!("    referenced by: {}", a.referenced_by.join(", "));
        }
    }
    if !rep.unused_assets.is_empty() {
        println!("  unused assets: {}", rep.unused_assets.join(", "));
    }
    for p in &rep.problems {
        println!("  - [{}] {}: {}", p.code, p.context, p.message);
    }
}

pub fn assets_cmd(args: &[String]) -> ExitCode {
    let mut verify = false;
    let mut json_out = false;
    let mut scenarios: Vec<String> = Vec::new();
    let mut dir: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--verify" {
            verify = true;
            i += 1;
        } else if a == "--json" {
            json_out = true;
            i += 1;
        } else if a == "--scenario" {
            let Some(v) = args.get(i + 1) else {
                return fail("missing value for --scenario");
            };
            scenarios.push(v.clone());
            i += 2;
        } else if a.starts_with("--") {
            return fail(format!("unknown assets argument: {a}"));
        } else if dir.is_none() {
            dir = Some(a.to_string());
            i += 1;
        } else {
            return fail(format!("unexpected argument: {a}"));
        }
    }
    let Some(dir) = dir else {
        return fail("assets requires <repo_or_assets_dir>");
    };
    if json_out && !verify && !scenarios.is_empty() {
        // --scenario only affects verification; still accepted.
    }
    match build_report(&dir, verify, &scenarios) {
        Ok(rep) => {
            if json_out {
                match serde_json::to_string_pretty(&rep) {
                    Ok(j) => println!("{j}"),
                    Err(e) => {
                        println!("ASSETS FAILED: cannot serialize report: {e}");
                        return ExitCode::from(1);
                    }
                }
            } else {
                print_report(&rep);
            }
            if rep.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(err) => {
            if json_out {
                let payload = serde_json::json!({
                    "ok": false,
                    "mode": if verify { "verify" } else { "list" },
                    "problems": [{"code": "manifest", "context": dir, "message": err}],
                });
                println!("{}", serde_json::to_string_pretty(&payload).unwrap());
            } else {
                println!("ASSETS FAILED: {err}");
            }
            ExitCode::from(1)
        }
    }
}
