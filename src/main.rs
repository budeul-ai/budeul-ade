//! Budeul ADE. The listener can be replaced while its independent turn supervisor runs.
mod config;
mod evidence;
mod launcher;
mod protocol;
mod runner;
mod server;
mod store;

use std::{env, path::Path, process::ExitCode};

type Result<T> = std::result::Result<T, &'static str>;

fn main() -> ExitCode {
    nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o077));
    // Never print request data, underlying CLI diagnostics, or configuration values.
    std::panic::set_hook(Box::new(|_| eprintln!("budeul-ade: internal error")));
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => {
            eprintln!("budeul-ade: {code}");
            ExitCode::FAILURE
        }
    }
}

fn start() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [cmd] if cmd == "__supervise" => runner::supervise(),
        [cmd] if cmd == "--version" => {
            println!("budeul-ade {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        [cmd] if cmd == "--help" => {
            println!(
                "budeul-ade serve --config FILE\nbudeul-ade check --config FILE\nbudeul-ade receipt --config FILE --turn UUID\nbudeul-ade export --config FILE --turn UUID --out NEW_DIRECTORY"
            );
            Ok(())
        }
        [cmd, flag, path, turn, id]
            if cmd == "receipt" && flag == "--config" && turn == "--turn" =>
        {
            let cfg = config::Config::inspect(Path::new(path))?;
            store::export(&cfg, id.to_str().ok_or("invalid_turn")?, None)
        }
        [cmd, flag, path, turn, id, out, dir]
            if cmd == "export" && flag == "--config" && turn == "--turn" && out == "--out" =>
        {
            let cfg = config::Config::inspect(Path::new(path))?;
            store::export(
                &cfg,
                id.to_str().ok_or("invalid_turn")?,
                Some(Path::new(dir)),
            )
        }
        [cmd, flag, path] if (cmd == "serve" || cmd == "check") && flag == "--config" => {
            let cfg = config::Config::load(Path::new(path))?;
            if cmd == "check" {
                cfg.lease()?;
                println!("Configuration and lease are valid.");
                return Ok(());
            }
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .max_blocking_threads(8)
                .enable_all()
                .build()
                .map_err(|_| "runtime_init_failed")?
                .block_on(server::serve(cfg))
        }
        _ => Err("use budeul-ade --help for commands"),
    }
}
