use std::{fs, path::Path};

fn asset(path: &str) -> String {
    println!("cargo:rerun-if-changed={path}");
    fs::read_to_string(path).expect("read frontend asset")
}

fn main() {
    // Generate local assets from the same strings as the daemon's optional
    // operator console. Never load or execute a web page supplied by a workspace.
    let output = Path::new("web");
    fs::create_dir_all(output).unwrap();
    let template = asset("../src/dashboard/index.html");
    let mut page = String::new();
    for line in template.lines() {
        if line.contains("Content-Security-Policy") || line.contains("/*COMPOSER*/") {
            continue;
        }
        let line = if line.contains("/*STYLE*/") {
            r#"<link rel="stylesheet" href="app.css">"#
        } else if line.contains("<!--APP-ENTRY-->") {
            r#"<script type="module" src="desktop.js"></script>"#
        } else {
            line
        };
        page.push_str(line);
        page.push('\n');
    }
    let page = page
        .replace("<!--ADE-ICON-->", &asset("../src/dashboard/ade-32.uri"))
        .replace("<!--ADE-MARK-->", &asset("../src/dashboard/ade.svg"))
        .replace("<!--COMPOSER-->", &asset("../src/dashboard/composer.html"))
        .replace("<!--STATE-->", r#"{"control":true,"desktop":true}"#)
        .replace("<header>", "<header data-tauri-drag-region>")
        .replace(
            r#"<div class="brand">"#,
            r#"<div class="brand" data-tauri-drag-region>"#,
        )
        .replace(
            r#"<div class="toolbar">"#,
            r#"<div class="toolbar" data-tauri-drag-region>"#,
        );
    fs::write(output.join("index.html"), page).unwrap();
    fs::write(
        output.join("app.css"),
        [
            asset("../src/dashboard/style.css"),
            asset("../src/dashboard/control.css"),
            asset("src/desktop.css"),
        ]
        .join("\n"),
    )
    .unwrap();
    // Use the same ES modules as the loopback operator. No JS bundler
    // or dependency install is required by either Rust build.
    for name in [
        "app",
        "control",
        "api",
        "options",
        "session",
        "settings",
        "state",
        "workspace",
    ] {
        fs::write(
            output.join(format!("{name}.js")),
            asset(&format!("../src/dashboard/{name}.js")),
        )
        .unwrap();
    }
    for name in ["approval", "desktop", "alerts"] {
        fs::write(
            output.join(format!("{name}.js")),
            asset(&format!("src/{name}.js")),
        )
        .unwrap();
    }
    tauri_build::build();
}
