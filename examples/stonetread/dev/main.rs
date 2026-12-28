//! Development-only model adapters. Normal hosts never include these modules.
#[cfg(debug_assertions)]
mod claude_cli;
#[cfg(debug_assertions)]
mod desktop;
#[cfg(debug_assertions)]
mod repository;

#[cfg(not(debug_assertions))]
fn main() -> ade_stonetread::Result<()> {
    Err("The Claude CLI planner requires a development build".into())
}

#[cfg(debug_assertions)]
#[tokio::main]
async fn main() -> ade_stonetread::Result<()> {
    use ade_stonetread::{demo_tools, human, review};
    use std::env;
    let usage = "select one development trial with --repository, --claude-planner or --review-only";
    let args: Vec<_> = env::args().skip(1).collect();
    let [mode] = args.as_slice() else {
        return Err(usage.into());
    };
    let port = env::var("ADE_PORT")?.parse()?;
    let file = env::var("ADE_TOKEN_FILE")?;
    match mode.as_str() {
        "--repository" => repository::run(port, &file).await,
        "--claude-planner" => {
            let peer = env::var("ADE_TEST_PEER").ok();
            desktop::run(demo_tools(port, human::private_input(&file)?, true, peer)?).await
        }
        // The desktop switch trial starts a second process with a reviewer grant.
        "--review-only" => review::run(port, human::private_input(&file)?).await,
        _ => Err(usage.into()),
    }
}
