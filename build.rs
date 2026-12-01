//! Bundles `web/*.ts` with esbuild and puts each panel's script into its page,
//! so a page reaches the browser in one piece. `npm run check` or
//! `nix flake check` checks the types; this only strips them.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

/// The pages with their script inside them.
const PANELS: [&str; 6] = ["air", "calendar", "index", "radio", "transit", "weather"];

/// Served on its own, because its page forbids inline scripts.
const RADIO_UI: &str = "wall-radio";

/// Chromium on the wall is the oldest browser these have to run in.
const TARGET: &str = "--target=es2022";

fn main() {
    for input in ["build.rs", "web", "pages", "package-lock.json"] {
        println!("cargo::rerun-if-changed={input}");
    }
    println!("cargo::rerun-if-env-changed=PATH");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());

    for panel in PANELS {
        let page = fs::read_to_string(format!("pages/{panel}.html")).unwrap();
        let tag = format!("<script src=\"{panel}.ts\"></script>");
        let (before, after) = page
            .split_once(&tag)
            .unwrap_or_else(|| panic!("pages/{panel}.html has no {tag}"));
        // The one thing that could end the script early.
        let script = bundle(panel).replace("</script", "<\\/script");
        fs::write(
            out.join(format!("{panel}.html")),
            format!("{before}<script>\n{script}</script>{after}"),
        )
        .unwrap();
    }
    fs::write(out.join(format!("{RADIO_UI}.js")), bundle(RADIO_UI)).unwrap();
}

/// npm's esbuild if it is installed, else the one on PATH (Nix).
fn esbuild() -> Command {
    let entry = Path::new("node_modules/esbuild/bin/esbuild");
    if entry.exists() {
        let mut node = Command::new("node");
        node.arg(entry);
        return node;
    }
    Command::new("esbuild")
}

fn bundle(name: &str) -> String {
    let output = esbuild()
        .arg(format!("web/{name}.ts"))
        .args(["--bundle", "--format=iife", "--charset=utf8", TARGET])
        .output()
        .expect("esbuild is missing: run `npm ci`, or put it on PATH");
    if !output.status.success() {
        panic!("{}", String::from_utf8_lossy(&output.stderr));
    }
    String::from_utf8(output.stdout).unwrap()
}
