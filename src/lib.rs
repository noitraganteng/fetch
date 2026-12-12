pub mod formats;
pub mod jobs;
pub mod paths;
pub mod portable_update;
pub mod settings;
pub mod sidecar;
pub mod updater;

mod app;
mod thumbs;

pub fn run() {
    let _ = paths::ensure_dirs();
    updater::startup_rollback();
    portable_update::startup_cleanup();

    let inner = jobs::Inner::new(settings::load(), jobs::load_jobs());
    std::thread::spawn(sidecar::ensure_sidecars);

    if let Err(error) = app::run(inner) {
        eprintln!("Fetch could not start its window: {error}");
        std::process::exit(1);
    }
}
