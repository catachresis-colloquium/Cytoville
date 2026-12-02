// SPDX-License-Identifier: AGPL-3.0-or-later
use cytoville_ums::{CytovilleProfile, descriptor};
use serde_json::json;
use std::path::Path;
use ums_profile_sdk::{ProfileCompiler, ProfileGenerator, ProfileImporter, SimulationAdapter};
fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let p = CytovilleProfile;
    let get = |i: usize| {
        args.get(i)
            .map(String::as_str)
            .ok_or("Missing argument".to_string())
    };
    match get(1)? {
        "describe" => {
            let text = serde_json::to_string_pretty(descriptor());
            let out = text.map_err(|e| e.to_string())?;
            println!("{out}");
        }
        "init" => {
            let model = p.generate(&json!({"generator":"builtin"}))?;
            let raw = serde_json::to_vec_pretty(&model);
            let bytes = raw.map_err(|e| e.to_string())?;
            std::fs::write(get(2)?, bytes).map_err(|e| e.to_string())?;
        }
        "validate" => {
            let bytes = std::fs::read(get(2)?).map_err(|e| e.to_string())?;
            p.import(&bytes)?;
            println!("valid");
        }
        "compile" => {
            let compiled = p.compile(Path::new(get(2)?), Path::new(get(3)?));
            let package = compiled.map_err(|e| e.to_string())?;
            let raw = serde_json::to_vec_pretty(&package);
            let bytes = raw.map_err(|e| e.to_string())?;
            std::fs::write(get(4)?, bytes).map_err(|e| e.to_string())?;
        }
        "preview" => {
            let bytes = std::fs::read(get(2)?).map_err(|e| e.to_string())?;
            let model = p.import(&bytes)?;
            let seed = args
                .get(3)
                .map(|s| s.parse::<u64>())
                .transpose()
                .map_err(|e| e.to_string())?
                .unwrap_or(7);
            println!("{}", p.preview(&model, seed)?);
        }
        _ => {
            let usage = "Usage: cytoville-ums describe | init FILE | validate FILE | compile SOURCE GAME_ROOT OUTPUT | preview FILE";
            return Err(usage.into());
        }
    }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
