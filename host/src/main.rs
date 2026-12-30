mod aac;
mod audio;
mod capture;
mod cast;
mod desktop;
mod encode;
mod far;
mod helper;
mod input;
mod local;
mod net;
mod power;
mod screen;
mod service;
mod setup;
mod store;
mod timer;
mod user;
mod util;

use windows::Win32::UI::HiDpi::*;

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["service"] => service::run(),
        ["agent"] => net::run(net::Mode::installed()),
        // Development: own folder, port and pipe; input and power are only logged.
        ["agent", "--dev", dir] => net::run(net::Mode::dev(dir)),
        // Started by the agent, as the signed-in person.
        ["user"] => user::run(None),
        ["user", "--dev", dir] => user::run(Some(dir)),
        ["install"] => setup::install(),
        // Keeps the paired phones, for an update or a later installation.
        ["uninstall"] => setup::uninstall(false),
        ["uninstall", "--all"] => setup::uninstall(true),
        ["stop"] => setup::stop(),
        ["auto", "on"] => setup::auto(true),
        ["auto", "off"] => setup::auto(false),
        ["pair"] => local::request(local::PIPE, r#"{"cmd":"pair"}"#).map(|r| println!("{r}")),
        ["far", "on"] => local::request(local::PIPE, r#"{"cmd":"far","on":true}"#).map(|r| println!("{r}")),
        ["far", "off"] => local::request(local::PIPE, r#"{"cmd":"far","on":false}"#).map(|r| println!("{r}")),
        ["status"] => local::request(local::PIPE, r#"{"cmd":"status"}"#).map(|r| println!("{r}")),
        ["dev-pair"] => {
            local::request(local::DEV_PIPE, r#"{"cmd":"pair"}"#).map(|r| println!("{r}"))
        }
        _ => {
            eprintln!("usage: reach-host install | uninstall [--all] | stop | auto on | auto off | pair | far on | far off | status");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        eprintln!("{e:#}");
        util::log("error.log", &format!("{}: {e:#}", args.join(" ")));
        std::process::exit(1);
    }
}
