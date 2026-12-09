//! `lwk image PATH [--max-edge N] [--out FILE] [--json]`: read_image on the
//! command line. It writes the shrunk copy to FILE, or to a new file in the
//! temp folder, and prints its path and, on a second line, the sizes.
//!
//! - The picture is shrunk in this process (`engine/image.rs`); the Lanework
//!   app has no such tool to ask.
//! - PATH follows the other commands' rules: inside the working folder.
//! - The original is never written: `--out` naming it, by any path or link,
//!   is refused before anything is done.
//! - Exit code: 0 written, 2 an error.

use crate::{jsonjs, kit, out};
use base64::Engine as _;
use serde_json::{Map, Value};
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

struct Parsed {
    path: String,
    max_edge: Option<Value>,
    out: Option<String>,
    json: bool,
}

fn parse(args: &[String]) -> Result<Parsed, String> {
    let mut positional: Vec<String> = Vec::new();
    let (mut max_edge, mut out, mut json) = (None, None, false);
    let mut i = 0;
    while i < args.len() {
        let raw = &args[i];
        i += 1;
        if raw == "--" {
            positional.extend(args[i..].iter().cloned());
            break;
        }
        if !raw.starts_with('-') || raw == "-" {
            positional.push(raw.clone());
            continue;
        }
        let (name, mut value) = match raw.split_once('=') {
            Some((name, value)) if raw.starts_with("--") => (name, Some(value.to_owned())),
            _ => (raw.as_str(), None),
        };
        match name {
            "--json" if value.is_none() => json = true,
            "--max-edge" | "--out" | "-o" => {
                if value.is_none() {
                    value = args.get(i).cloned();
                    i += 1;
                }
                let Some(value) = value else {
                    return Err(format!("{name} needs a value."));
                };
                if name == "--max-edge" {
                    max_edge = Some(kit::limit_value(&value));
                } else {
                    out = Some(value);
                }
            }
            _ => return Err(format!("unknown option {name}. See lwk help.")),
        }
    }
    let [path] = <[String; 1]>::try_from(positional)
        .map_err(|_| "Usage: lwk image PATH [--max-edge N] [--out FILE]".to_owned())?;
    Ok(Parsed {
        path,
        max_edge,
        out,
        json,
    })
}

/// Whether `a` and `b` are one file: the same real path, or two links to it.
fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

/// Where the copy goes: `--out`, or a new file in the temp folder.
fn destination(parsed: &Parsed, extension: &str) -> PathBuf {
    if let Some(out) = &parsed.out {
        return PathBuf::from(out);
    }
    let stem = Path::new(&parsed.path).file_stem().map_or_else(
        || "image".to_owned(),
        |stem| stem.to_string_lossy().into_owned(),
    );
    let stem: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    std::env::temp_dir().join(format!(
        "lwk-image-{stem}-{}.{extension}",
        std::process::id()
    ))
}

/// Run `lwk image ARGS`. Returns the exit code.
pub fn run(args: &[OsString]) -> i32 {
    let text: Vec<String> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let parsed = match parse(&text) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("lwk image: {message}");
            return 2;
        }
    };
    // Before anything is done: the copy never goes over the original.
    if let Some(out) = &parsed.out {
        if same_file(Path::new(out), Path::new(&parsed.path)) {
            eprintln!("lwk image: --out is the original picture, which is never written. Name another file.");
            return 2;
        }
    }
    let mut params = Map::new();
    params.insert("path".into(), Value::String(parsed.path.clone()));
    if let Some(max_edge) = &parsed.max_edge {
        params.insert("max_edge".into(), max_edge.clone());
    }
    let answered = match kit::run_here("image", "read_image", params) {
        Ok((raw, _)) => raw,
        Err(code) => return code,
    };
    let Ok(mut answer) = serde_json::from_str::<Value>(answered.get()) else {
        eprintln!("lwk image: the answer was not understood.");
        return 2;
    };
    let mime = answer["mimeType"].as_str().unwrap_or("");
    let extension = if mime == "image/png" { "png" } else { "jpeg" };
    let data = answer["data"].as_str().unwrap_or("");
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
        eprintln!("lwk image: the answer was not understood.");
        return 2;
    };
    let target = destination(&parsed, extension);
    // Again, now that the copy is known: a link made meanwhile, or a folder.
    if same_file(&target, Path::new(&parsed.path)) {
        eprintln!(
            "lwk image: {} is the original picture, which is never written.",
            target.display()
        );
        return 2;
    }
    if let Err(error) = std::fs::write(&target, &bytes) {
        eprintln!("lwk image: cannot write {}: {error}", target.display());
        return 2;
    }
    let shown = target.to_string_lossy().into_owned();
    let summary = answer["summary"].as_str().unwrap_or("").to_owned();
    if parsed.json {
        if let Some(object) = answer.as_object_mut() {
            object.remove("data");
            object.insert("path".into(), Value::String(shown));
        }
        out(&format!("{}\n", jsonjs::stringify(&answer)));
    } else {
        out(&format!("{shown}\n{summary}\n"));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn flags_and_the_path() {
        let parsed = parse(&args(&["shot.png", "--max-edge", "800", "--out=small.jpg"])).unwrap();
        assert_eq!(parsed.path, "shot.png");
        assert_eq!(parsed.max_edge, Some(Value::from(800)));
        assert_eq!(parsed.out.as_deref(), Some("small.jpg"));
        assert!(parse(&args(&[])).is_err());
        assert!(parse(&args(&["a.png", "b.png"])).is_err());
        assert!(parse(&args(&["a.png", "--nope"])).is_err());
        assert!(parse(&args(&["a.png", "--out"])).is_err());
    }

    #[test]
    fn the_original_is_never_the_destination() {
        let base = std::env::temp_dir().join(format!("lwk-test-imagecmd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("a.png");
        std::fs::write(&file, "x").unwrap();
        let link = base.join("link.png");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(same_file(&file, &file));
        assert!(same_file(&link, &file));
        assert!(!same_file(&base.join("new.png"), &file));
        let _ = std::fs::remove_dir_all(&base);
    }
}
