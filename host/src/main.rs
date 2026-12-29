mod capture;
mod desktop;
mod service;
mod spike;
mod util;

use std::path::Path;

use windows::Win32::UI::HiDpi::*;

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["service"] => service::run(),
        ["agent"] => spike::agent(),
        ["spike"] => spike::guide(),
        ["spike-install"] => spike::install(),
        ["spike-remove", out] => spike::remove(Path::new(out)),
        _ => {
            eprintln!("usage: reach-host spike");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        eprintln!("{e:#}");
        util::log("error.log", &format!("{}: {e:#}", args.join(" ")));
        std::process::exit(1);
    }
}
