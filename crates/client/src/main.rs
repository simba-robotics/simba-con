mod app;
mod desktop;
mod displays;
mod interface;
mod peers;
mod pins;
#[cfg(any(windows, target_os = "macos"))]
mod startup;
mod units;
mod video;
mod viewer;
fn main() -> anyhow::Result<()> {
    // FreeRDP consults these even for an explicitly configured loopback proxy.
    // Set the client's own environment before the Iced and Tokio threads start.
    for variable in ["no_proxy", "NO_PROXY"] {
        std::env::remove_var(variable);
    }
    app::run()
}
