// Headless harness: exercises the same argument builder, process runner and
// post-download validation as the GUI, without needing a window.
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--info") {
        let url = args.get(2).cloned().unwrap_or_default();
        let settings = fetch_lib::settings::Settings::default();
        match fetch_lib::jobs::fetch_info(&url, &settings) {
            Ok(info) => {
                println!(
                    "OK {} | {} | duration={:?} | site={:?} | formats={}",
                    info.id,
                    info.title,
                    info.duration,
                    info.site,
                    info.formats.as_array().map(|a| a.len()).unwrap_or(0)
                );
            }
            Err(error) => {
                eprintln!("FAIL {error}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.get(1).map(String::as_str) == Some("--engine-status") {
        let settings = fetch_lib::settings::Settings::default();
        let status = fetch_lib::updater::status(&settings);
        println!("{}", serde_json::to_string_pretty(&status).unwrap());
        return;
    }
    if args.get(1).map(String::as_str) == Some("--engine-check") {
        let settings = fetch_lib::settings::Settings::default();
        let status = fetch_lib::updater::check(&settings);
        println!("{}", serde_json::to_string_pretty(&status).unwrap());
        return;
    }
    if args.get(1).map(String::as_str) == Some("--jobs-load") {
        for job in fetch_lib::jobs::load_jobs() {
            println!("{} {} {}", job.id, job.status, job.title);
        }
        return;
    }
    if args.get(1).map(String::as_str) == Some("--engine-rollback") {
        fetch_lib::updater::startup_rollback();
        let settings = fetch_lib::settings::Settings::default();
        let status = fetch_lib::updater::status(&settings);
        println!("{}", serde_json::to_string_pretty(&status).unwrap());
        return;
    }
    if args.get(1).map(String::as_str) == Some("--engine-apply") {
        let settings = fetch_lib::settings::Settings::default();
        match fetch_lib::updater::apply(&settings) {
            Ok(status) => println!("{}", serde_json::to_string_pretty(&status).unwrap()),
            Err(error) => {
                eprintln!("FAIL {error}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.len() < 3 {
        eprintln!(
            "usage: fetch-smoke <url> <selector> [kind] [merge] [audio] [max-height] [dest]"
        );
        std::process::exit(2);
    }
    let url = &args[1];
    let selector = &args[2];
    let kind = args.get(3).map(String::as_str).unwrap_or("video");
    let clean = |value: Option<&String>| {
        value
            .filter(|v| !v.is_empty() && v.as_str() != "-")
            .cloned()
    };
    let merge = clean(args.get(4));
    let audio = clean(args.get(5));
    let max_height = args.get(6).and_then(|v| v.parse::<u32>().ok());
    let dest = PathBuf::from(
        args.get(7)
            .cloned()
            .unwrap_or_else(|| "/tmp/fetch-smoke-out".to_string()),
    );
    std::fs::create_dir_all(&dest).expect("create destination");

    match fetch_lib::jobs::smoke_download(
        url,
        kind,
        selector,
        merge,
        audio,
        max_height,
        &dest,
    ) {
        Ok((path, engine_args)) => {
            println!("OK {}", path.display());
            println!("ARGS {}", engine_args.join(" "));
        }
        Err(error) => {
            eprintln!("FAIL {error}");
            std::process::exit(1);
        }
    }
}
