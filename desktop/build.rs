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
        if line.contains("Content-Security-Policy")
            || line.contains("/*COMPOSER*/")
            || line.contains("/*CONTROLS*/")
        {
            continue;
        }
        let line = if line.contains("/*STYLE*/") {
            r#"<link rel="stylesheet" href="app.css">"#
        } else if line.contains("/*APP*/") {
            r#"<script src="app.js"></script>"#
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
    fs::write(
        output.join("app.js"),
        [
            asset("../src/dashboard/app.js"),
            asset("../src/dashboard/options.js"),
            asset("../src/dashboard/session.js"),
            asset("../src/dashboard/control.js"),
            asset("../src/dashboard/settings.js"),
            asset("src/approval.js"),
            asset("src/desktop.js"),
            asset("src/alerts.js"),
        ]
        .join("\n"),
    )
    .unwrap();
    tauri_build::build();
}
