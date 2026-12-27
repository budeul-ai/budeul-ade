//! Budeul ADE. The listener can be replaced while its independent turn supervisor runs.
mod application;
mod authorization;
mod channels;
mod checks;
mod command;
mod config;
mod desktop_approval;
mod error;
mod evidence;
mod execution;
mod integrations;
mod launcher;
mod lease;
#[cfg(feature = "query-metrics")]
mod metrics;
mod operation;
mod protocol;
mod review;
mod runner;
mod server;
mod store;

use std::{env, path::Path, process::ExitCode};

use error::Error;
type Result<T> = std::result::Result<T, Error>;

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
        [cmd, rest @ ..] if cmd == "access" => store::access::command(rest),
        [cmd, rest @ ..] if cmd == "lease" => lease::command(rest),
        [cmd, flag, path, extra @ ..] if cmd == "models" && flag == "--config" => {
            let approval = match extra {
                [] => None,
                [flag, hash] if flag == "--approved-profile" => {
                    Some(hash.to_str().ok_or(Error::ProfileChanged)?)
                }
                _ => return Err(Error::InvalidOptions),
            };
            let cfg =
                std::sync::Arc::new(config::Config::load_approved(Path::new(path), approval)?);
            let found = integrations::claude::catalog::Cache::default().current(&cfg, true)?;
            println!("{}", found.catalog());
            Ok(())
        }
        [cmd] if cmd == "__supervise" => runner::supervise(),
        [cmd] if cmd == "--version" => {
            println!("budeul-ade {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        [cmd] if cmd == "--help" => {
            print!("{}", include_str!("usage.txt"));
            Ok(())
        }
        [cmd, flag, path, out, dir, options @ ..]
            if cmd == "dashboard"
                && flag == "--config"
                && out == "--out"
                && options
                    .iter()
                    .all(|v| v == "--watch" || v == "--metadata-only") =>
        {
            let cfg = config::Config::inspect(Path::new(path))?;
            store::dashboard::write(
                &cfg,
                Path::new(dir),
                options.iter().any(|v| v == "--watch"),
                options.iter().any(|v| v == "--metadata-only"),
            )
        }
        [cmd, flag, path] if cmd == "snapshot" && flag == "--config" => {
            let cfg = config::Config::load(Path::new(path))?;
            println!("{}", evidence::inspect_snapshot(&cfg)?);
            Ok(())
        }
        [
            cmd,
            flag,
            path,
            from,
            first,
            through,
            last,
            base,
            digest,
            out,
            dir,
        ] if cmd == "export-range"
            && flag == "--config"
            && from == "--from"
            && through == "--through"
            && base == "--base-sha256"
            && out == "--out" =>
        {
            let cfg = config::Config::inspect(Path::new(path))?;
            store::export::range(
                &cfg,
                first.to_str().ok_or(crate::Error::InvalidTurn)?,
                last.to_str().ok_or(crate::Error::InvalidTurn)?,
                digest.to_str().ok_or(crate::Error::InvalidDigest)?,
                Path::new(dir),
            )
        }
        [cmd, flag, path, turn, id]
            if cmd == "receipt" && flag == "--config" && turn == "--turn" =>
        {
            let cfg = config::Config::inspect(Path::new(path))?;
            store::export::single(&cfg, id.to_str().ok_or(crate::Error::InvalidTurn)?, None)
        }
        [cmd, flag, path, turn, id, out, dir]
            if cmd == "export" && flag == "--config" && turn == "--turn" && out == "--out" =>
        {
            let cfg = config::Config::inspect(Path::new(path))?;
            store::export::single(
                &cfg,
                id.to_str().ok_or(crate::Error::InvalidTurn)?,
                Some(Path::new(dir)),
            )
        }
        [cmd, flag, path, extra @ ..]
            if (cmd == "serve" || cmd == "check") && flag == "--config" =>
        {
            let mut approval = None;
            let interface = match extra {
                [] => server::Interface::Headless(None),
                [flag, path] if cmd == "serve" && flag == "--settings-token-out" => {
                    server::Interface::Headless(Some(Path::new(path)))
                }
                [flag] if cmd == "serve" && flag == "--desktop-pipe" => server::Interface::Desktop,
                [pipe, flag, expected]
                    if cmd == "serve"
                        && pipe == "--desktop-pipe"
                        && flag == "--approved-profile" =>
                {
                    approval = Some(expected.to_str().ok_or(crate::Error::ProfileChanged)?);
                    server::Interface::Desktop
                }
                [option, dir] if cmd == "serve" && option == "--ui" => {
                    server::Interface::Browser(Path::new(dir))
                }
                _ => return Err(crate::Error::InvalidOptions),
            };
            let cfg = config::Config::load_approved(Path::new(path), approval)?;
            if cmd == "check" {
                cfg.owner_grant()?;
                store::check_start(&cfg)?;
                println!("Configuration and access policy are valid.");
                return Ok(());
            }
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .max_blocking_threads(8)
                .enable_all()
                .build()
                .map_err(|_| crate::Error::RuntimeInitFailed)?
                .block_on(server::serve(cfg, interface))
        }
        _ => Err(Error::Usage),
    }
}
